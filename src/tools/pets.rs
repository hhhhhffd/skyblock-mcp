//! Pets: rarity (with Tier Boost), level from NEU's pet XP tables, held item and candy.

use std::{cmp::Reverse, collections::HashMap};

use anyhow::Result;
use serde_json::Value;

use crate::{
    App,
    args::{ListArgs, limit},
    format::{finish, matches, paged, title, trim},
    profile::Profile,
    tools::{auctions::split_rarity, item::names},
};

/// Lowest first, as Hypixel orders pet rarities.
pub const RARITIES: [&str; 6] = ["COMMON", "UNCOMMON", "RARE", "EPIC", "LEGENDARY", "MYTHIC"];
const TIER_BOOST: &str = "PET_ITEM_TIER_BOOST";
const DEFAULT_MAX_LEVEL: usize = 100;
const LIST_LIMIT: usize = 20;

pub async fn run(app: &App, args: &ListArgs) -> Result<String> {
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let constants = app.neu.constants("pets.json").await?;
    let items = app.hypixel.items(args.force).await?;
    render(
        &profile.header(),
        profile.member(),
        &constants,
        &names(&items),
        args,
    )
}

struct PetRow {
    pet_type: String,
    name: String,
    /// Rarity shown in game, including a Tier Boost.
    rarity: String,
    /// Index in `RARITIES`; `None` for an unknown rarity.
    rank: Option<usize>,
    /// (level, max level); `None` when NEU has no XP table for the pet.
    level: Option<(usize, usize)>,
    active: bool,
    held: Option<String>,
    candy: u64,
}

fn render(
    header: &str,
    member: &Value,
    constants: &Value,
    item_names: &HashMap<&str, String>,
    args: &ListArgs,
) -> Result<String> {
    let Some(pets) = member["pets_data"]["pets"].as_array() else {
        return Ok(format!(
            "{header}\npet data is not available (API disabled?)"
        ));
    };
    let query = args.query();

    let mut rows: Vec<PetRow> = pets
        .iter()
        .map(|pet| row(pet, constants, item_names))
        .filter(|row| query.is_none_or(|q| wanted(row, q)))
        .collect();
    // Active pet first, then rarity, then level, then name.
    rows.sort_by_key(|row| {
        (
            Reverse(row.active),
            Reverse(row.rank),
            Reverse(row.level),
            row.name.clone(),
        )
    });

    let found = if query.is_some() { " match" } else { "" };
    let marked = if rows.iter().any(|row| row.active) {
        ", * = active pet"
    } else {
        ""
    };
    let mut lines = vec![
        header.to_string(),
        format!("{} pet(s){found}{marked}", rows.len()),
    ];
    let rows: Vec<String> = rows.iter().map(line).collect();
    paged(
        &mut lines,
        &rows,
        args.offset,
        limit(args.limit, LIST_LIMIT),
    );
    Ok(finish(lines))
}

/// Whether the pet is what `query` names; a rarity in front ("epic ender dragon") filters it.
fn wanted(row: &PetRow, query: &str) -> bool {
    query.split('|').any(|one| {
        matches(&row.name, one)
            || split_rarity(one).is_some_and(|(rarity, name)| {
                row.rarity.eq_ignore_ascii_case(rarity) && matches(&row.name, name)
            })
    })
}

fn row(pet: &Value, constants: &Value, item_names: &HashMap<&str, String>) -> PetRow {
    let pet_type = pet["type"].as_str().unwrap_or("UNKNOWN");
    let held = pet["heldItem"].as_str().filter(|h| !h.is_empty());
    let rarity = shown_rarity(pet["tier"].as_str().unwrap_or(""), held);
    let rank = RARITIES.iter().position(|r| *r == rarity);
    let level = pet["exp"]
        .as_f64()
        .and_then(|exp| level(pet_type, &rarity, exp, constants));
    let name = constants["id_to_display_name"][pet_type]
        .as_str()
        .map_or_else(|| title(pet_type), str::to_string);
    PetRow {
        pet_type: pet_type.to_string(),
        name,
        rarity,
        rank,
        level,
        active: pet["active"].as_bool().unwrap_or(false),
        // The item list has the game's name; the id is only a fallback.
        held: held.map(|id| match item_names.get(id) {
            Some(name) => name.clone(),
            None => title(id.strip_prefix("PET_ITEM_").unwrap_or(id)),
        }),
        candy: pet["candyUsed"].as_u64().unwrap_or(0),
    }
}

/// A Tier Boost raises the pet one rarity; the top rarity stays as it is.
fn shown_rarity(tier: &str, held: Option<&str>) -> String {
    let tier = tier.to_uppercase();
    let boosted = held == Some(TIER_BOOST);
    match RARITIES.iter().position(|r| *r == tier) {
        Some(index) if boosted => RARITIES
            .get(index + 1)
            .map_or(tier, |next| next.to_string()),
        _ => tier,
    }
}

/// Level reached with `exp` total XP, as SkyCrypt computes it: the XP table from the pet's rarity
/// offset, extended by the pet's custom levels (level 200 pets).
fn level(pet_type: &str, rarity: &str, exp: f64, constants: &Value) -> Option<(usize, usize)> {
    let custom = &constants["custom_pet_leveling"][pet_type];
    let offset = custom["rarity_offset"][rarity]
        .as_u64()
        .or_else(|| constants["pet_rarity_offset"][rarity].as_u64())? as usize;
    let max_level = custom["max_level"]
        .as_u64()
        .map_or(DEFAULT_MAX_LEVEL, |m| m as usize)
        .max(1);

    let base = constants["pet_levels"]
        .as_array()?
        .iter()
        .skip(offset)
        .take(max_level - 1)
        .filter_map(Value::as_f64);
    let extra = custom["pet_levels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_f64);
    let mut level = 1;
    let mut needed = 0.0;
    for xp in base.chain(extra).take(max_level - 1) {
        needed += xp;
        if exp >= needed {
            level += 1;
        }
    }
    Some((level, max_level))
}

fn line(row: &PetRow) -> String {
    let marker = if row.active { "* " } else { "" };
    format!("{marker}{}", body(row))
}

fn body(row: &PetRow) -> String {
    let level = match row.level {
        Some((level, max)) if level == max => format!("lv {level} (max)"),
        Some((level, _)) => format!("lv {level}"),
        None => "lv ?".to_string(),
    };
    let held = row.held.as_deref().unwrap_or("-");
    format!(
        "{} {} {level}, held {held}, candy {}",
        row.name, row.rarity, row.candy
    )
}

/// The active pet for the gear overview: its line, then the stats it gives at its level from
/// NEU's `petnums.json`. Held item bonuses are not included.
pub fn active_pet(
    member: &Value,
    constants: &Value,
    nums: &Value,
    item_names: &HashMap<&str, String>,
) -> Vec<String> {
    let active = member["pets_data"]["pets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|pet| pet["active"].as_bool() == Some(true));
    let Some(pet) = active else {
        return vec!["Active pet: none".into()];
    };
    let row = row(pet, constants, item_names);
    let mut lines = vec![format!("Active pet: {}", body(&row))];
    match row.level {
        Some((level, _)) => {
            let stats = stats_at(nums, &row.pet_type, &row.rarity, level);
            if stats.is_empty() {
                lines.push("  stats: not in NEU's pet data".into());
            } else {
                let shown: Vec<String> = stats
                    .iter()
                    .map(|(stat, value)| format!("{} {}", title(stat), trim(*value, 2)))
                    .collect();
                lines.push(format!(
                    "  stats at lv {level}, held item bonuses not included: {}",
                    shown.join(", ")
                ));
            }
        }
        None => lines.push("  stats: level unknown".into()),
    }
    lines
}

/// Stats a pet gives at `level`: NEU's values at level 1 and 100, interpolated linearly, as NEU's
/// `getPetLoreReplacements` does. A pet with `stats_levelling_curve` (`min:max:kind`, the Golden,
/// Jade and Rose Dragons with `101:200:1`) gives no stats below `min` (kind 1), then counts its
/// stats level from 1 at `min`, reaching 100 at `max`. Other pets stay at level 100 at most.
pub fn stats_at(nums: &Value, pet_type: &str, rarity: &str, level: usize) -> Vec<(String, f64)> {
    let entry = &nums[pet_type][rarity];
    let Some(top) = entry["100"]["statNums"].as_object() else {
        return Vec::new();
    };
    let bottom = &entry["1"]["statNums"];
    let (stats_level, below_curve) = match levelling_curve(entry) {
        Some((min, _, kind)) if level < min => (1, kind == 1),
        Some((min, max, _)) => ((level - min + 1).min(max - min + 1), false),
        None => (level, false),
    };
    let fraction = (stats_level.clamp(1, 100) - 1) as f64 / 99.0;
    top.iter()
        .filter_map(|(stat, high)| {
            let high = high.as_f64()?;
            // A stat NEU lists only at level 100 starts from nothing.
            let low = bottom[stat.as_str()].as_f64().unwrap_or(0.0);
            let value = if below_curve {
                0.0
            } else {
                low + (high - low) * fraction
            };
            Some((stat.clone(), value))
        })
        .collect()
}

/// `(min, max, kind)` of a pet's `stats_levelling_curve`, e.g. `101:200:1`.
fn levelling_curve(entry: &Value) -> Option<(usize, usize, usize)> {
    let parts = entry["stats_levelling_curve"]
        .as_str()?
        .split(':')
        .map(|part| part.parse::<usize>().ok())
        .collect::<Option<Vec<_>>>()?;
    match parts[..] {
        [min, max, kind] if max >= min => Some((min, max, kind)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args() -> ListArgs {
        ListArgs {
            player: None,
            profile: None,
            query: None,
            limit: None,
            offset: 0,
            force: false,
        }
    }

    fn constants() -> Value {
        json!({
            "pet_rarity_offset": {"COMMON": 0, "UNCOMMON": 1},
            "pet_levels": [10, 20, 30, 40],
            "custom_pet_leveling": {"GOLDEN_DRAGON": {"max_level": 6, "pet_levels": [5, 5]}},
            "id_to_display_name": {"TYRANNOSAURUS": "T-Rex"}
        })
    }

    #[test]
    fn computes_levels_and_tier_boost() {
        let c = constants();
        assert_eq!(level("GUARDIAN", "COMMON", 35.0, &c), Some((3, 100)));
        // Tier Boost shows UNCOMMON, which starts the table one entry later.
        assert_eq!(shown_rarity("common", Some(TIER_BOOST)), "UNCOMMON");
        assert_eq!(level("GUARDIAN", "UNCOMMON", 35.0, &c), Some((2, 100)));
        // Custom levels extend the table once it runs out, and the level caps at max_level.
        assert_eq!(level("GOLDEN_DRAGON", "COMMON", 100.0, &c), Some((5, 6)));
        assert_eq!(level("GOLDEN_DRAGON", "COMMON", 1000.0, &c), Some((6, 6)));
        assert_eq!(level("GUARDIAN", "NOPE", 1.0, &c), None);
    }

    #[test]
    fn filters_by_rarity_and_name() {
        let member = json!({"pets_data": {"pets": [
            {"type": "ENDER_DRAGON", "tier": "EPIC", "exp": 0.0},
            {"type": "ENDER_DRAGON", "tier": "LEGENDARY", "exp": 0.0}
        ]}});
        let mut args = args();
        args.query = Some("epic edrag|epic Ender Dragon".into());
        let out = render("Peach", &member, &constants(), &HashMap::new(), &args).unwrap();
        assert!(out.contains("1 pet(s) match\nEnder Dragon EPIC"), "{out}");
    }

    #[test]
    fn interpolates_stats_and_keeps_level_100_above_it() {
        let nums = json!({"GUARDIAN": {"COMMON": {
            "1": {"statNums": {"STRENGTH": 10.0}},
            "100": {"statNums": {"STRENGTH": 20.0, "CRIT_DAMAGE": 4.0}}
        }}});
        let at = |level| stats_at(&nums, "GUARDIAN", "COMMON", level);
        assert_eq!(
            at(1),
            [
                ("CRIT_DAMAGE".to_string(), 0.0),
                ("STRENGTH".to_string(), 10.0)
            ]
        );
        assert_eq!(at(100)[1].1, 20.0);
        assert_eq!(at(150)[1].1, 20.0);
        assert!(stats_at(&nums, "GUARDIAN", "EPIC", 5).is_empty());
    }

    #[test]
    fn dragons_gain_stats_from_level_101_on() {
        let nums = json!({"GOLDEN_DRAGON": {"LEGENDARY": {
            "1": {"statNums": {"STRENGTH": 25.0}},
            "100": {"statNums": {"STRENGTH": 50.0}},
            "stats_levelling_curve": "101:200:1"
        }}});
        let at = |level| stats_at(&nums, "GOLDEN_DRAGON", "LEGENDARY", level)[0].1;
        assert_eq!(at(100), 0.0);
        assert_eq!(at(1), 0.0);
        assert_eq!(at(101), 25.0);
        assert_eq!(at(150), 25.0 + 25.0 * 49.0 / 99.0);
        assert_eq!(at(200), 50.0);
    }

    #[test]
    fn shows_the_active_pet_with_its_stats() {
        let member = json!({"pets_data": {"pets": [
            {"type": "GUARDIAN", "tier": "COMMON", "exp": 35.0, "active": true, "candyUsed": 0}
        ]}});
        let nums = json!({"GUARDIAN": {"COMMON": {
            "1": {"statNums": {"STRENGTH": 10.0}},
            "100": {"statNums": {"STRENGTH": 20.0}}
        }}});
        let lines = active_pet(&member, &constants(), &nums, &HashMap::new());
        assert_eq!(
            lines,
            [
                "Active pet: Guardian COMMON lv 3, held -, candy 0",
                "  stats at lv 3, held item bonuses not included: Strength 10.2"
            ]
        );
    }

    #[test]
    fn lists_active_pet_first() {
        let member = json!({"pets_data": {"pets": [
            {"type": "TYRANNOSAURUS", "tier": "COMMON", "exp": 0.0, "active": false, "candyUsed": 0},
            {"type": "GUARDIAN", "tier": "COMMON", "exp": 35.0, "active": true,
             "heldItem": "PET_ITEM_TIER_BOOST", "candyUsed": 2}
        ]}});
        let out = render("Peach", &member, &constants(), &HashMap::new(), &args()).unwrap();
        assert_eq!(
            out,
            "Peach\n2 pet(s), * = active pet\n\
             * Guardian UNCOMMON lv 2, held Tier Boost, candy 2\n\
             T-Rex COMMON lv 1, held -, candy 0"
        );
    }
}
