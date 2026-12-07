//! Permanent buffs of the selected member: consumables eaten for good, perks bought for essence,
//! coins or medals, and the attributes levelled by syphoning shards. Consumables the API does not
//! report are recorded by hand with `set`.

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{
    App,
    args::{BuffsArgs, limit},
    consumed::Counts,
    format::{check_length, finish, level_from_totals, matches, paged, squash, strip_codes, title},
    profile::Profile,
    tools::pets::RARITIES,
};

const SECTIONS: [&str; 3] = ["consumables", "perks", "shards"];
const SORTS: [&str; 5] = ["level", "rarity", "name", "id", "remaining"];
const LIST_LIMIT: usize = 50;

/// An item that grants a buff for good, at most `max` times.
struct Consumable {
    id: &'static str,
    name: &'static str,
    max: u32,
    /// What one of them grants.
    effect: &'static str,
    /// JSON pointer to the count (or the unlocked flag) in the member data. `None`: the API does
    /// not report it.
    api: Option<&'static str>,
}

const fn tracked(
    id: &'static str,
    name: &'static str,
    max: u32,
    effect: &'static str,
    api: &'static str,
) -> Consumable {
    Consumable {
        id,
        name,
        max,
        effect,
        api: Some(api),
    }
}

const fn untracked(
    id: &'static str,
    name: &'static str,
    max: u32,
    effect: &'static str,
) -> Consumable {
    Consumable {
        id,
        name,
        max,
        effect,
        api: None,
    }
}

/// From the wiki: the Consumables tab of SkyBlock Levels and the Permanent Consumable pages. The
/// API fields are the ones SkyCrypt reads, and the toolkits' unlocked flags.
const CONSUMABLES: [Consumable; 25] = [
    tracked(
        "METAPHYSICAL_SERUM",
        "Metaphysical Serum",
        3,
        "1 shorter chain in Superpairs add-ons",
        "/experimentation/serums_drank",
    ),
    tracked(
        "REAPER_PEPPER",
        "Reaper Pepper",
        5,
        "+1 Health, +1 Cold Resistance",
        "/player_data/reaper_peppers_eaten",
    ),
    tracked(
        "MCGRUBBER_BURGER",
        "McGrubber's Burger",
        5,
        "+12 Rift Time, +5% Motes sell price, +40 Motes per orb",
        "/rift/castle/grubber_stacks",
    ),
    tracked(
        "WRIGGLING_LARVA",
        "Wriggling Larva",
        5,
        "+2 Bonus Pest Chance",
        "/garden_player_data/larva_consumed",
    ),
    tracked(
        "REFINED_BOTTLE_OF_JYRRE",
        "Refined Bottle of Jyrre",
        5,
        "+1 Intelligence",
        "/winter_player_data/refined_jyrre_uses",
    ),
    tracked(
        "REFINED_DARK_CACAO_TRUFFLE",
        "Refined Dark Cacao Truffle",
        5,
        "+1 Cocoa Beans Fortune",
        "/events/easter/refined_dark_cacao_truffles",
    ),
    tracked(
        "TELEPORTER_PILL",
        "Teleporter Pill",
        1,
        "unlocks the Teleporter Pads menu",
        "/item_data/teleporter_pill_consumed",
    ),
    tracked(
        "FARMING_TOOLKIT",
        "Farming Toolkit",
        1,
        "unlocks the Farming Toolkit",
        "/garden_player_data/farming_toolkit/IS_UNLOCKED",
    ),
    tracked(
        "HUNTING_TOOLKIT",
        "Hunting Toolkit",
        1,
        "unlocks the Hunting Toolkit",
        "/foraging/hunting_toolkit/IS_UNLOCKED",
    ),
    untracked("VIAL_OF_VENOM", "Vial of Venom", 5, "+1 Crit Damage"),
    untracked("FESTERING_MAGGOT", "Festering Maggot", 5, "+1 Defense"),
    untracked("SPOTLITE", "Spotlite", 5, "+25 Rift Time, +5 Health"),
    untracked(
        "DWARVEN_OS_ORE_OATS",
        "Dwarven O's Ore Oats",
        5,
        "+2 Ore Fortune",
    ),
    untracked(
        "DWARVEN_OS_BLOCK_BRAN",
        "Dwarven O's Block Bran",
        5,
        "+2 Block Fortune",
    ),
    untracked(
        "DWARVEN_OS_GEMSTONE_GRAHAMS",
        "Dwarven O's Gemstone Grahams",
        5,
        "+2 Gemstone Fortune",
    ),
    untracked(
        "DWARVEN_OS_METALLIC_MINIS",
        "Dwarven O's Metallic Minis",
        5,
        "+2 Dwarven Metal Fortune",
    ),
    untracked(
        "MOBY_DUCK_COLLECTOR_EDITION",
        "Moby-Duck: Collector's Edition",
        1,
        "+1 Fishing Wisdom",
    ),
    untracked("BRAIN_FOOD", "Brain Food", 5, "+1 Tracking"),
    untracked(
        "FILLED_ROSEWATER_FLASK",
        "Filled Rosewater Flask",
        5,
        "+1 Farming Fortune",
    ),
    untracked(
        "MOUND_OF_SEAGRASS",
        "Mound of Seagrass",
        5,
        "+1 Pressure Resistance",
    ),
    untracked(
        "VERY_MOLDY_BREAD",
        "Very Moldy Bread",
        5,
        "+1 Farming Wisdom",
    ),
    untracked("ISOPOD_HUSK", "Isopod Husk", 5, "+1 Respiration"),
    untracked("BEE_SALIVA", "Bee Saliva", 5, "+1 Foraging Fortune"),
    untracked("DIVINE_GIFT", "Divine Gift", 5, "+1 Magic Find"),
    untracked(
        "FEAST_BURGER",
        "Feast Burger with a Side of Deepfries",
        5,
        "+1 Overbloom",
    ),
];

pub async fn run(app: &App, args: &BuffsArgs) -> Result<String> {
    let section = args.section();
    let section = section.as_deref();
    check(args, section)?;
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let member = profile.member();
    let key = format!("{}/{}", profile.player.uuid, profile.id());
    let query = args.query();
    let mut lines = vec![profile.header()];

    if let Some(set) = &args.set {
        let changes = changes(set)?;
        app.consumed.record(&key, changes.clone())?;
        let recorded = app.consumed.counts(&key);
        lines.push("recorded:".to_string());
        lines.extend(
            CONSUMABLES
                .iter()
                .filter(|item| changes.contains_key(item.id))
                .map(|item| row(item, member, &recorded)),
        );
        return Ok(finish(lines));
    }

    match section {
        None => {
            let shop = app.neu.constants("essenceshops.json").await?;
            let constants = app.neu.constants("attribute_shards.json").await?;
            lines.extend(consumable_summary(member, &app.consumed.counts(&key)));
            lines.push(perk_summary(member, &shop)?);
            lines.push(shard_summary(&attributes(member, &constants)?));
        }
        Some("consumables") => lines.extend(consumables(member, &app.consumed.counts(&key), query)),
        Some("perks") => {
            let shop = app.neu.constants("essenceshops.json").await?;
            lines.extend(perks(profile.data(), member, &shop, query)?);
        }
        Some(_) => {
            let constants = app.neu.constants("attribute_shards.json").await?;
            lines.extend(shards(
                attributes(member, &constants)?,
                args.sort().as_deref().unwrap_or("level"),
                query,
                args.offset,
                limit(args.limit, LIST_LIMIT),
            ));
        }
    }
    Ok(finish(lines))
}

/// Rejects the arguments the request cannot honor, instead of silently ignoring them.
fn check(args: &BuffsArgs, section: Option<&str>) -> Result<()> {
    if section.is_some_and(|section| !SECTIONS.contains(&section)) {
        bail!("section must be one of: {}", SECTIONS.join(", "));
    }
    let list = args.sort().is_some() || args.limit.is_some() || args.offset > 0;
    if args.set.is_some() {
        if args.query().is_some() || list || section.is_some_and(|s| s != "consumables") {
            bail!("set takes only player, profile and force");
        }
        return Ok(());
    }
    if section.is_none() && args.query().is_some() {
        bail!("query needs a section: {}", SECTIONS.join(", "));
    }
    if section != Some("shards") && list {
        bail!("sort, limit and offset apply to section shards only");
    }
    if args
        .sort()
        .is_some_and(|sort| !SORTS.contains(&sort.as_str()))
    {
        bail!("sort must be one of: {}", SORTS.join(", "));
    }
    Ok(())
}

/// The consumable a player's words name: its id or name, or the only one whose name contains them.
fn find(words: &str) -> Result<&'static Consumable> {
    let wanted = squash(words);
    if let Some(item) = CONSUMABLES
        .iter()
        .find(|item| squash(item.id) == wanted || squash(item.name) == wanted)
    {
        return Ok(item);
    }
    let found: Vec<&Consumable> = CONSUMABLES
        .iter()
        .filter(|item| matches(item.name, words))
        .collect();
    match found[..] {
        [item] => Ok(item),
        [] => bail!("'{words}' is not a permanent consumable, see section consumables"),
        _ => {
            let names: Vec<&str> = found.iter().map(|item| item.name).collect();
            bail!("'{words}' could be any of: {}", names.join(", "))
        }
    }
}

/// The counts `set` asks to record. All are checked before any is saved.
fn changes(set: &Counts) -> Result<Counts> {
    if set.is_empty() {
        bail!(r#"set needs at least one item, e.g. {{"festering maggot": 5}}"#);
    }
    let mut changes = Counts::new();
    for (words, &count) in set {
        check_length("set item", words)?;
        let item = find(words)?;
        if item.api.is_some() {
            bail!(
                "{} is reported by the API, it cannot be set by hand",
                item.name
            );
        }
        if count > item.max {
            bail!(
                "{} can be consumed {} times, not {count}",
                item.name,
                item.max
            );
        }
        if changes.insert(item.id.to_string(), count).is_some() {
            bail!("{} is given twice", item.name);
        }
    }
    Ok(changes)
}

/// How many were consumed: from the API, else as recorded by hand; `None` when neither tells.
fn consumed(item: &Consumable, member: &Value, recorded: &Counts) -> Option<u32> {
    match item.api {
        // The API leaves the field out until the first one is consumed.
        Some(pointer) => Some(match member.pointer(pointer) {
            Some(Value::Bool(unlocked)) => u32::from(*unlocked),
            value => value.and_then(Value::as_u64).unwrap_or(0) as u32,
        }),
        None => recorded.get(item.id).copied(),
    }
}

fn row(item: &Consumable, member: &Value, recorded: &Counts) -> String {
    let count = consumed(item, member, recorded);
    let source = match (item.api, count) {
        (Some(_), _) => "API",
        (None, Some(_)) => "by hand",
        (None, None) => "unknown",
    };
    format!(
        "{} {}/{} [{source}] {}{}",
        item.name,
        count.map_or_else(|| "?".to_string(), |n| n.to_string()),
        item.max,
        item.effect,
        if item.max > 1 { " each" } else { "" }
    )
}

/// What to tell the model about items nothing is known of.
const HOW_TO_RECORD: &str = "Unknown ones are not in the API: ask the player (in game: SkyBlock Menu > SkyBlock Leveling > tasks > Consumables) and save with set, e.g. {\"set\": {\"festering maggot\": 5}}.";

fn consumables(member: &Value, recorded: &Counts, query: Option<&str>) -> Vec<String> {
    let mut lines: Vec<String> = CONSUMABLES
        .iter()
        .filter(|item| query.is_none_or(|q| matches(item.name, q) || matches(item.effect, q)))
        .map(|item| row(item, member, recorded))
        .collect();
    if let Some(query) = query.filter(|_| lines.is_empty()) {
        lines.push(format!("no permanent consumable matches '{query}'"));
    }
    if lines.iter().any(|line| line.contains("[unknown]")) {
        lines.push(HOW_TO_RECORD.to_string());
    }
    lines
}

fn consumable_summary(member: &Value, recorded: &Counts) -> Vec<String> {
    let mut maxed = 0;
    let mut partial = Vec::new();
    let mut unknown = Vec::new();
    for item in &CONSUMABLES {
        match consumed(item, member, recorded) {
            Some(count) if count >= item.max => maxed += 1,
            Some(count) => partial.push(format!("{} {count}/{}", item.name, item.max)),
            None => unknown.push(item.name),
        }
    }
    let mut lines = vec![format!(
        "Consumables: {maxed} of {} maxed",
        CONSUMABLES.len()
    )];
    if !partial.is_empty() {
        lines.push(format!("Not maxed: {}", partial.join(", ")));
    }
    if !unknown.is_empty() {
        lines.push(format!("Unknown: {}", unknown.join(", ")));
        lines.push(HOW_TO_RECORD.to_string());
    }
    lines
}

struct Perk {
    name: String,
    level: u64,
    max: u64,
}

/// Perks sold in one place, under its name.
struct Group {
    name: String,
    perks: Vec<Perk>,
}

/// The essence shops of NEU with the member's level of each perk.
fn essence_shops(member: &Value, shop: &Value) -> Result<Vec<Group>> {
    let owned = &member["player_data"]["perks"];
    Ok(shop
        .as_object()
        .context("NEU essence shops are not an object")?
        .iter()
        .map(|(essence, perks)| Group {
            name: format!("{} essence", title(essence.trim_start_matches("ESSENCE_"))),
            perks: perks
                .as_object()
                .into_iter()
                .flatten()
                .map(|(id, perk)| Perk {
                    name: perk["name"].as_str().map_or_else(|| title(id), strip_codes),
                    level: owned[id.as_str()].as_u64().unwrap_or(0),
                    max: perk["costs"].as_array().map_or(0, |c| c.len() as u64),
                })
                .collect(),
        })
        .collect())
}

fn perk_summary(member: &Value, shop: &Value) -> Result<String> {
    let (mut levels, mut max) = (0, 0);
    for perk in essence_shops(member, shop)?.iter().flat_map(|g| &g.perks) {
        levels += perk.level.min(perk.max);
        max += perk.max;
    }
    Ok(format!("Essence shop perks: {levels}/{max} levels"))
}

/// Community upgrades and their maximum tiers.
const COMMUNITY: [(&str, u64); 5] = [
    ("island_size", 10),
    ("minion_slots", 5),
    ("guests_count", 5),
    ("coop_slots", 3),
    ("coins_allowance", 5),
];
/// Anita's perks and their maximum levels.
const JACOB: [(&str, &str, u64); 2] = [
    ("double_drops", "Extra Farming Fortune", 15),
    ("farming_level_cap", "Farming level cap", 10),
];

/// A line per essence shop, then Anita's perks and the community upgrades.
fn perks(
    profile: &Value,
    member: &Value,
    shop: &Value,
    query: Option<&str>,
) -> Result<Vec<String>> {
    let mut groups = essence_shops(member, shop)?;
    groups.push(Group {
        name: "Jacob's perks".to_string(),
        perks: JACOB
            .iter()
            .map(|&(id, name, max)| Perk {
                name: name.to_string(),
                level: member["jacobs_contest"]["perks"][id].as_u64().unwrap_or(0),
                max,
            })
            .collect(),
    });
    let states = profile["community_upgrades"]["upgrade_states"].as_array();
    groups.push(Group {
        name: "Community upgrades".to_string(),
        perks: COMMUNITY
            .iter()
            .map(|&(id, max)| Perk {
                name: title(id),
                level: states
                    .into_iter()
                    .flatten()
                    .filter(|state| state["upgrade"] == id)
                    .filter_map(|state| state["tier"].as_u64())
                    .max()
                    .unwrap_or(0),
                max,
            })
            .collect(),
    });

    let mut lines = Vec::new();
    for group in groups {
        let (owned, missing): (Vec<Perk>, Vec<Perk>) = group
            .perks
            .into_iter()
            .filter(|perk| query.is_none_or(|q| matches(&group.name, q) || matches(&perk.name, q)))
            .partition(|perk| perk.level > 0);
        let mut parts = Vec::new();
        if !owned.is_empty() {
            let owned: Vec<String> = owned
                .iter()
                .map(|perk| format!("{} {}/{}", perk.name, perk.level, perk.max))
                .collect();
            parts.push(owned.join(", "));
        }
        if !missing.is_empty() {
            let missing: Vec<String> = missing.into_iter().map(|perk| perk.name).collect();
            parts.push(format!("not bought: {}", missing.join(", ")));
        }
        if !parts.is_empty() {
            lines.push(format!("{}: {}", group.name, parts.join("; ")));
        }
    }
    if let Some(query) = query.filter(|_| lines.is_empty()) {
        lines.push(format!("no perk matches '{query}'"));
    }
    Ok(lines)
}

fn shard_summary(attributes: &[Attribute]) -> String {
    let maxed = attributes.iter().filter(|a| a.level == a.max_level).count();
    let used: u64 = attributes.iter().map(|a| a.used).sum();
    format!(
        "Attributes: {} levelled, {maxed} maxed, {used} shards syphoned",
        attributes.len()
    )
}

/// An attribute the member has syphoned shards into.
struct Attribute {
    name: String,
    /// Shard name and its number in the Attribute Menu, e.g. `Grove C1`.
    shard: String,
    /// Position in `RARITIES`, and the shard number: the order of the Attribute Menu.
    rarity: usize,
    number: u32,
    level: usize,
    max_level: usize,
    used: u64,
    needed: u64,
}

impl Attribute {
    fn row(&self) -> String {
        format!(
            "{} {}/{} ({}/{} shards) {}, {}",
            self.name,
            self.level,
            self.max_level,
            self.used,
            self.needed,
            title(RARITIES[self.rarity]),
            self.shard
        )
    }
}

/// `attributes.stacks` is the number of shards syphoned per attribute; NEU names the attributes and
/// gives the shards each level costs by rarity.
fn attributes(member: &Value, constants: &Value) -> Result<Vec<Attribute>> {
    let Some(stacks) = member["attributes"]["stacks"].as_object() else {
        return Ok(Vec::new());
    };
    let known = constants["attributes"]
        .as_array()
        .context("NEU attribute shards have no attributes")?;
    stacks
        .iter()
        .map(|(key, used)| {
            let internal = format!("ATTRIBUTE_SHARD_{};1", key.to_uppercase());
            let entry = known
                .iter()
                .find(|entry| entry["internalName"] == internal.as_str())
                .with_context(|| format!("NEU does not know the attribute {key}"))?;
            let rarity = entry["rarity"]
                .as_str()
                .and_then(|rarity| RARITIES.iter().position(|known| *known == rarity))
                .with_context(|| format!("NEU gives no rarity for the attribute {key}"))?;
            let totals: Vec<f64> = constants["attribute_levelling"][RARITIES[rarity]]
                .as_array()
                .with_context(|| format!("NEU has no levels for {}", RARITIES[rarity]))?
                .iter()
                .scan(0.0, |total, step| {
                    *total += step.as_f64().unwrap_or(0.0);
                    Some(*total)
                })
                .collect();
            let used = used.as_u64().unwrap_or(0);
            let shard_id = entry["shardId"].as_str().unwrap_or_default();
            Ok(Attribute {
                name: entry["abilityName"]
                    .as_str()
                    .map_or_else(|| title(key), str::to_string),
                shard: format!(
                    "{} {shard_id}",
                    entry["displayName"].as_str().unwrap_or("?")
                ),
                rarity,
                number: shard_id
                    .trim_start_matches(char::is_alphabetic)
                    .parse()
                    .unwrap_or(0),
                level: level_from_totals(used as f64, &totals).0,
                max_level: totals.len(),
                used,
                needed: totals.last().copied().unwrap_or(0.0) as u64,
            })
        })
        .collect()
}

fn sort_attributes(attributes: &mut [Attribute], sort: &str) {
    attributes.sort_by(|a, b| a.name.cmp(&b.name));
    match sort {
        "level" => attributes.sort_by_key(|a| std::cmp::Reverse((a.level, a.rarity))),
        "rarity" => attributes.sort_by_key(|a| std::cmp::Reverse((a.rarity, a.level))),
        "id" => attributes.sort_by_key(|a| (a.rarity, a.number)),
        // Closest to the maximum first, the maxed ones at the end.
        "remaining" => attributes.sort_by_key(|a| {
            let left = a.needed.saturating_sub(a.used);
            (left == 0, left)
        }),
        _ => {}
    }
}

fn shards(
    mut attributes: Vec<Attribute>,
    sort: &str,
    query: Option<&str>,
    offset: usize,
    count: usize,
) -> Vec<String> {
    if attributes.is_empty() {
        return vec!["Attributes: no syphoned shards in the API data".to_string()];
    }
    let mut lines = vec![format!("{}, sorted by {sort}", shard_summary(&attributes))];
    sort_attributes(&mut attributes, sort);
    let rows: Vec<String> = attributes
        .iter()
        .filter(|a| query.is_none_or(|q| matches(&a.name, q) || matches(&a.shard, q)))
        .map(Attribute::row)
        .collect();
    if let Some(query) = query.filter(|_| rows.is_empty()) {
        lines.push(format!("no syphoned attribute or shard matches '{query}'"));
    }
    paged(&mut lines, &rows, offset, count);
    lines
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn constants() -> Value {
        let entry = |key: &str, name: &str, rarity: &str, id: &str| {
            json!({
                "internalName": format!("ATTRIBUTE_SHARD_{key};1"),
                "abilityName": name,
                "displayName": "Shard",
                "rarity": rarity,
                "shardId": id,
            })
        };
        json!({
            "attribute_levelling": {"COMMON": [1, 3], "LEGENDARY": [1, 1]},
            "attributes": [
                entry("SPEED", "Speed", "COMMON", "C2"),
                entry("VEIL", "Veil", "LEGENDARY", "L1"),
                entry("ELITE", "Elite", "COMMON", "C10"),
            ],
        })
    }

    fn order(sort: &str) -> Vec<String> {
        let member = json!({"attributes": {"stacks": {"speed": 4, "veil": 1, "elite": 2}}});
        let mut attributes = attributes(&member, &constants()).unwrap();
        sort_attributes(&mut attributes, sort);
        attributes.into_iter().map(|a| a.name).collect()
    }

    #[test]
    fn attributes_are_levelled_by_the_shards_of_their_rarity() {
        let member = json!({"attributes": {"stacks": {"speed": 3}}});
        assert_eq!(
            attributes(&member, &constants()).unwrap()[0].row(),
            "Speed 1/2 (3/4 shards) Common, Shard C2"
        );
        assert!(attributes(&json!({}), &constants()).unwrap().is_empty());
    }

    #[test]
    fn attributes_sort_every_way() {
        assert_eq!(order("level"), ["Speed", "Veil", "Elite"]);
        assert_eq!(order("rarity"), ["Veil", "Speed", "Elite"]);
        assert_eq!(order("name"), ["Elite", "Speed", "Veil"]);
        assert_eq!(order("id"), ["Speed", "Elite", "Veil"]);
        assert_eq!(order("remaining"), ["Veil", "Elite", "Speed"]);
    }

    fn counts(pairs: &[(&str, u32)]) -> Counts {
        pairs.iter().map(|(id, n)| (id.to_string(), *n)).collect()
    }

    #[test]
    fn consumables_come_from_the_api_or_the_record() {
        let member = json!({
            "experimentation": {"serums_drank": 3},
            "garden_player_data": {"farming_toolkit": {"IS_UNLOCKED": true}},
        });
        let recorded = counts(&[("BEE_SALIVA", 2), ("REAPER_PEPPER", 5)]);
        let of = |words| consumed(find(words).unwrap(), &member, &recorded);
        assert_eq!(of("metaphysical serum"), Some(3));
        assert_eq!(of("farming toolkit"), Some(1));
        // A tracked item ignores the record, and an absent field means none.
        assert_eq!(of("reaper pepper"), Some(0));
        assert_eq!(of("bee saliva"), Some(2));
        assert_eq!(of("festering maggot"), None);
        assert_eq!(
            row(find("maggot").unwrap(), &member, &recorded),
            "Festering Maggot ?/5 [unknown] +1 Defense each"
        );
    }

    #[test]
    fn set_accepts_only_untracked_items_within_their_maximum() {
        assert_eq!(
            changes(&counts(&[("maggot", 5), ("moby duck", 1)])).unwrap(),
            counts(&[("FESTERING_MAGGOT", 5), ("MOBY_DUCK_COLLECTOR_EDITION", 1)])
        );
        for bad in [
            counts(&[]),
            counts(&[("maggot", 6)]),
            counts(&[("reaper pepper", 1)]),
            counts(&[("dwarven", 1)]),
            counts(&[("terminator", 1)]),
            counts(&[("maggot", 1), ("FESTERING_MAGGOT", 2)]),
        ] {
            assert!(changes(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn perks_show_levels_and_what_is_not_bought() {
        let shop = json!({"ESSENCE_ICE": {
            "frozen_skin": {"name": "Frozen Skin", "costs": [1, 2]},
            "season_of_joy": {"name": "Season of Joy", "costs": [1]},
        }});
        let member = json!({"player_data": {"perks": {"frozen_skin": 2}}});
        let profile = json!({"community_upgrades": {"upgrade_states": [
            {"upgrade": "minion_slots", "tier": 1},
            {"upgrade": "minion_slots", "tier": 2},
        ]}});
        let lines = perks(&profile, &member, &shop, None).unwrap();
        assert_eq!(
            lines[0],
            "Ice essence: Frozen Skin 2/2; not bought: Season of Joy"
        );
        assert!(lines[2].starts_with("Community upgrades: Minion Slots 2/5; not bought:"));
        assert_eq!(
            perks(&profile, &member, &shop, Some("frozen")).unwrap(),
            ["Ice essence: Frozen Skin 2/2"]
        );
        assert_eq!(
            perk_summary(&member, &shop).unwrap(),
            "Essence shop perks: 2/3 levels"
        );
    }
}
