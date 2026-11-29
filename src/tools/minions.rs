//! Crafted minions: highest crafted tier of each, unique craft count and minion slots.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value};

use crate::{
    App,
    args::{SectionArgs, limit},
    format::{finish, title},
    profile::Profile,
};

/// (unique crafts needed, minion slots). Copied from SkyCrypt's constants: no Hypixel or NEU
/// resource lists the slot table.
const SLOTS: [(usize, usize); 26] = [
    (0, 5),
    (5, 6),
    (15, 7),
    (30, 8),
    (50, 9),
    (75, 10),
    (100, 11),
    (125, 12),
    (150, 13),
    (175, 14),
    (200, 15),
    (225, 16),
    (250, 17),
    (275, 18),
    (300, 19),
    (350, 20),
    (400, 21),
    (450, 22),
    (500, 23),
    (550, 24),
    (600, 25),
    (650, 26),
    (700, 27),
    (750, 28),
    (800, 29),
    (850, 30),
];

/// Each claimed `minion_slots` community upgrade state adds one slot.
const SLOT_UPGRADE: &str = "minion_slots";

pub async fn run(app: &App, args: &SectionArgs) -> Result<String> {
    if args
        .section
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        bail!("minions takes no section, use query to filter by name");
    }
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let items = app.hypixel.items(args.force).await?;
    let members = profile.data()["members"]
        .as_object()
        .context("profile has no members")?;
    render(
        &profile.header(),
        members,
        &profile.data()["community_upgrades"],
        &items,
        args,
    )
}

fn render(
    header: &str,
    members: &Map<String, Value>,
    community: &Value,
    items: &Value,
    args: &SectionArgs,
) -> Result<String> {
    if !members
        .values()
        .any(|m| m["player_data"]["crafted_generators"].is_array())
    {
        return Ok(format!(
            "{header}\nminion data is not available (player data hidden or API disabled?)"
        ));
    }

    // Union over all members: one crafted minion is shared by the whole coop.
    let mut crafted: BTreeMap<&str, BTreeSet<u32>> = BTreeMap::new();
    for craft in members
        .values()
        .filter_map(|m| m["player_data"]["crafted_generators"].as_array())
        .flatten()
        .filter_map(Value::as_str)
    {
        // Entries look like `COBBLESTONE_7`; malformed ones are skipped as SkyCrypt does.
        let Some((minion, tier)) = craft.rsplit_once('_') else {
            continue;
        };
        let Ok(tier) = tier.parse::<u32>() else {
            continue;
        };
        crafted.entry(minion).or_default().insert(tier);
    }

    let unique: usize = crafted.values().map(BTreeSet::len).sum();
    let max_tiers = generator_max_tiers(items);
    let query = args
        .query
        .as_deref()
        .map(|q| q.trim().to_lowercase())
        .filter(|q| !q.is_empty());

    let mut rows: Vec<(&str, u32, Option<u32>)> = crafted
        .iter()
        .filter(|(minion, _)| {
            query.as_ref().is_none_or(|q| {
                minion.to_lowercase().contains(q) || title(minion).to_lowercase().contains(q)
            })
        })
        .filter_map(|(minion, tiers)| {
            let highest = *tiers.last()?;
            Some((*minion, highest, max_tiers.get(minion).copied()))
        })
        .collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));

    let bonus = community["upgrade_states"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|state| state["upgrade"] == SLOT_UPGRADE)
        .count();
    let (base, next) = slots(unique);
    let slot_line = match next {
        Some(at) => format!(
            "minion slots {} ({base} from crafts + {bonus} community), next at {at} crafts ({} more)",
            base + bonus,
            at - unique
        ),
        None => format!("minion slots {} (maximum)", base + bonus),
    };

    let mut lines = vec![
        header.to_string(),
        format!(
            "{} minion(s) crafted, {unique} unique crafts",
            crafted.len()
        ),
        slot_line,
        format!("{} minion(s) match", rows.len()),
    ];
    lines.extend(
        rows.iter()
            .skip(args.offset)
            .take(limit(args.limit, 50))
            .map(|(minion, tier, max)| match max {
                Some(max) => format!("{}: tier {tier}/{max}", title(minion)),
                None => format!("{}: tier {tier}", title(minion)),
            }),
    );
    Ok(finish(lines))
}

/// Minion slots for `crafts` unique crafts, and the craft count for the next slot.
fn slots(crafts: usize) -> (usize, Option<usize>) {
    let base = SLOTS
        .iter()
        .rev()
        .find(|(need, _)| crafts >= *need)
        .map_or(0, |(_, slots)| *slots);
    let next = SLOTS
        .iter()
        .find(|(need, _)| crafts < *need)
        .map(|(need, _)| *need);
    (base, next)
}

/// Highest tier per minion id, from the items resource (`COBBLESTONE_GENERATOR_12`).
fn generator_max_tiers(items: &Value) -> HashMap<&str, u32> {
    let mut max = HashMap::new();
    for id in items["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["id"].as_str())
    {
        let Some((minion, tier)) = id.rsplit_once("_GENERATOR_") else {
            continue;
        };
        let Ok(tier) = tier.parse::<u32>() else {
            continue;
        };
        let highest = max.entry(minion).or_insert(0);
        *highest = (*highest).max(tier);
    }
    max
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(query: Option<&str>) -> SectionArgs {
        SectionArgs {
            player: None,
            profile: None,
            section: None,
            query: query.map(str::to_string),
            limit: None,
            offset: 0,
            force: false,
        }
    }

    #[test]
    fn lists_highest_tier_and_slots() {
        let items = json!({"items": [
            {"id": "COBBLESTONE_GENERATOR_1"},
            {"id": "COBBLESTONE_GENERATOR_12"},
            {"id": "ZOMBIE_GENERATOR_11"},
        ]});
        let members = json!({
            "a": {"player_data": {"crafted_generators": ["COBBLESTONE_1", "COBBLESTONE_7"]}},
            "b": {"player_data": {"crafted_generators": ["COBBLESTONE_7", "ZOMBIE_3", "BAD"]}},
            "c": {"player_data": {"crafted_generators": []}}
        });
        let community = json!({"upgrade_states": [
            {"upgrade": "minion_slots", "tier": 1},
            {"upgrade": "other", "tier": 1}
        ]});
        let out = render(
            "Peach",
            members.as_object().unwrap(),
            &community,
            &items,
            &args(None),
        )
        .unwrap();
        assert_eq!(
            out,
            "Peach\n2 minion(s) crafted, 3 unique crafts\n\
             minion slots 6 (5 from crafts + 1 community), next at 5 crafts (2 more)\n\
             2 minion(s) match\n\
             Cobblestone: tier 7/12\n\
             Zombie: tier 3/11"
        );
    }

    #[test]
    fn slot_table_boundaries() {
        assert_eq!(slots(0), (5, Some(5)));
        assert_eq!(slots(292), (18, Some(300)));
        assert_eq!(slots(10_000), (30, None));
    }
}
