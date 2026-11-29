//! Accessory bag: active accessories, magical power, missing and inactive ones.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{
    App,
    args::{SectionArgs, limit},
    format::{finish, matches as matches_text, num, paged, strip_codes, title},
    inventory::{Item, backpack_label, decode_container},
    profile::Profile,
    tools::item::names,
};

const DEFAULT_LIMIT: usize = 20;

/// Rarities from lowest to highest, with the magical power of one accessory of that rarity.
/// Values follow SkyCrypt's constants.
const RARITY_POWER: [(&str, u64); 8] = [
    ("COMMON", 3),
    ("UNCOMMON", 5),
    ("RARE", 8),
    ("EPIC", 12),
    ("LEGENDARY", 16),
    ("MYTHIC", 22),
    ("SPECIAL", 0),
    ("VERY SPECIAL", 5),
];

/// Upgrades missing from NEU's `talisman_upgrades`: the weaker id, then the stronger one.
const EXTRA_UPGRADES: [(&str, &str); 1] = [("PESTHUNTER_ARTIFACT", "PESTHUNTER_RELIC")];

/// In the item list but not obtainable by players.
const UNOBTAINABLE: [&str; 1] = ["ARGOFAY_TRINKET"];

/// NEU's upgrade table with `EXTRA_UPGRADES` added.
fn upgrade_table(misc: &Value) -> Value {
    let mut table = misc["talisman_upgrades"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    for (weaker, stronger) in EXTRA_UPGRADES {
        let entry = table
            .entry(weaker)
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(list) = entry.as_array_mut()
            && !list.iter().any(|id| id == stronger)
        {
            list.push(stronger.into());
        }
    }
    Value::Object(table)
}

/// Tier variants that count as one accessory: the base id, then the other ids of its family.
/// Mirrors SkyCrypt's alias table; NEU has no equivalent.
const ALIASES: [(&str, &[&str]); 16] = [
    ("WEDDING_RING_0", &["WEDDING_RING_1"]),
    ("WEDDING_RING_2", &["WEDDING_RING_3"]),
    ("WEDDING_RING_4", &["WEDDING_RING_5", "WEDDING_RING_6"]),
    ("WEDDING_RING_7", &["WEDDING_RING_8"]),
    (
        "CAMPFIRE_TALISMAN_1",
        &["CAMPFIRE_TALISMAN_2", "CAMPFIRE_TALISMAN_3"],
    ),
    (
        "CAMPFIRE_TALISMAN_4",
        &[
            "CAMPFIRE_TALISMAN_5",
            "CAMPFIRE_TALISMAN_6",
            "CAMPFIRE_TALISMAN_7",
        ],
    ),
    (
        "CAMPFIRE_TALISMAN_8",
        &[
            "CAMPFIRE_TALISMAN_9",
            "CAMPFIRE_TALISMAN_10",
            "CAMPFIRE_TALISMAN_11",
            "CAMPFIRE_TALISMAN_12",
        ],
    ),
    (
        "CAMPFIRE_TALISMAN_13",
        &[
            "CAMPFIRE_TALISMAN_14",
            "CAMPFIRE_TALISMAN_15",
            "CAMPFIRE_TALISMAN_16",
            "CAMPFIRE_TALISMAN_17",
            "CAMPFIRE_TALISMAN_18",
            "CAMPFIRE_TALISMAN_19",
            "CAMPFIRE_TALISMAN_20",
        ],
    ),
    (
        "CAMPFIRE_TALISMAN_21",
        &[
            "CAMPFIRE_TALISMAN_22",
            "CAMPFIRE_TALISMAN_23",
            "CAMPFIRE_TALISMAN_24",
            "CAMPFIRE_TALISMAN_25",
            "CAMPFIRE_TALISMAN_26",
            "CAMPFIRE_TALISMAN_27",
            "CAMPFIRE_TALISMAN_28",
            "CAMPFIRE_TALISMAN_29",
        ],
    ),
    (
        "PARTY_HAT_CRAB",
        &[
            "PARTY_HAT_CRAB_ANIMATED",
            "PARTY_HAT_SLOTH",
            "BALLOON_HAT_2024",
            "BALLOON_HAT_2025",
            "CAKE_HAT_2026",
        ],
    ),
    ("DANTE_TALISMAN", &["DANTE_RING"]),
    (
        "SOUL_CAMPFIRE_TALISMAN_1",
        &["SOUL_CAMPFIRE_TALISMAN_2", "SOUL_CAMPFIRE_TALISMAN_3"],
    ),
    (
        "SOUL_CAMPFIRE_TALISMAN_4",
        &[
            "SOUL_CAMPFIRE_TALISMAN_5",
            "SOUL_CAMPFIRE_TALISMAN_6",
            "SOUL_CAMPFIRE_TALISMAN_7",
        ],
    ),
    (
        "SOUL_CAMPFIRE_TALISMAN_8",
        &[
            "SOUL_CAMPFIRE_TALISMAN_9",
            "SOUL_CAMPFIRE_TALISMAN_10",
            "SOUL_CAMPFIRE_TALISMAN_11",
            "SOUL_CAMPFIRE_TALISMAN_12",
        ],
    ),
    (
        "SOUL_CAMPFIRE_TALISMAN_13",
        &[
            "SOUL_CAMPFIRE_TALISMAN_14",
            "SOUL_CAMPFIRE_TALISMAN_15",
            "SOUL_CAMPFIRE_TALISMAN_16",
            "SOUL_CAMPFIRE_TALISMAN_17",
            "SOUL_CAMPFIRE_TALISMAN_18",
            "SOUL_CAMPFIRE_TALISMAN_19",
            "SOUL_CAMPFIRE_TALISMAN_20",
        ],
    ),
    (
        "SOUL_CAMPFIRE_TALISMAN_21",
        &[
            "SOUL_CAMPFIRE_TALISMAN_22",
            "SOUL_CAMPFIRE_TALISMAN_23",
            "SOUL_CAMPFIRE_TALISMAN_24",
            "SOUL_CAMPFIRE_TALISMAN_25",
            "SOUL_CAMPFIRE_TALISMAN_26",
            "SOUL_CAMPFIRE_TALISMAN_27",
            "SOUL_CAMPFIRE_TALISMAN_28",
            "SOUL_CAMPFIRE_TALISMAN_29",
        ],
    ),
];

pub async fn run(app: &App, args: &SectionArgs) -> Result<String> {
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let member = profile.member();
    let talisman_bag = decode_container(&member["inventory"]["bag_contents"]["talisman_bag"])?
        .with_context(|| {
            format!(
                "{}: accessory bag is not available (inventory API disabled or never opened)",
                profile.header()
            )
        })?;
    let items = app.hypixel.items(args.force).await?;
    let misc = app.neu.constants("misc.json").await?;
    let item_names = names(&items);
    let catalog = Catalog::new(&items, &misc);

    let bag = evaluate(&talisman_bag, &item_names, &upgrade_table(&misc));
    let stored = stored_accessories(member, &catalog)?;
    let mut lines = vec![profile.header()];
    match args.section().as_deref() {
        None => {
            args.reject("the accessories summary", &["query", "limit", "offset"])?;
            lines.extend(summary(member, &bag, talisman_bag.len(), &catalog));
        }
        Some("owned") => {
            let mut owned: Vec<&Accessory> = bag.active.iter().collect();
            owned.sort_by(|a, b| by_rarity_then_name(&a.rarity, &a.name, &b.rarity, &b.name));
            let rows = owned
                .into_iter()
                .map(|a| {
                    let power = power(a).map_or_else(|| "? MP".into(), |p| format!("{p} MP"));
                    let recomb = if a.recombobulated {
                        ", recombobulated"
                    } else {
                        ""
                    };
                    (
                        a.name.clone(),
                        format!("{} [{}] {} {power}{recomb}", a.name, a.id, a.rarity),
                    )
                })
                .collect();
            page(&mut lines, "owned", rows, args);
        }
        Some("missing") => {
            let held = held_ids(&talisman_bag);
            let mut missing: Vec<(&Listing, Status)> = catalog
                .families
                .iter()
                .map(|l| (l, l.status(&held)))
                .filter(|(_, status)| !matches!(status, Status::Complete))
                .collect();
            missing
                .sort_by(|(a, _), (b, _)| by_rarity_then_name(&a.tier, &a.name, &b.tier, &b.name));
            let rows = missing
                .into_iter()
                .map(|(l, status)| {
                    let have = match status {
                        Status::Upgradeable(lower) => {
                            format!(" (have lower tier: {})", display(lower, &item_names))
                        }
                        _ => String::new(),
                    };
                    (
                        l.name.clone(),
                        format!("{} [{}] {}{have}", l.name, l.id, l.tier),
                    )
                })
                .collect();
            page(&mut lines, "missing or upgradeable", rows, args);
        }
        Some("duplicates") => {
            let rows = bag
                .inactive
                .iter()
                .chain(stored.iter())
                .map(|(a, reason)| {
                    (
                        a.name.clone(),
                        format!("{} [{}] {}: {reason}", a.name, a.id, a.rarity),
                    )
                })
                .collect();
            page(&mut lines, "duplicates", rows, args);
        }
        Some(other) => {
            bail!("unknown accessories section '{other}', use one of: owned, missing, duplicates")
        }
    }
    Ok(finish(lines))
}

/// Header line with the count, then the rows matching `query`, paged.
fn page(lines: &mut Vec<String>, section: &str, rows: Vec<(String, String)>, args: &SectionArgs) {
    let rows: Vec<String> = rows
        .into_iter()
        .filter(|(name, _)| args.query().is_none_or(|q| matches_text(name, q)))
        .map(|(_, row)| format!("- {row}"))
        .collect();
    lines.push(format!("{} {section}", rows.len()));
    paged(lines, &rows, args.offset, limit(args.limit, DEFAULT_LIMIT));
}

fn held_ids(bag: &[Item]) -> HashSet<&str> {
    bag.iter().map(|i| i.id.as_str()).collect()
}

/// One accessory as the bag shows it.
struct Accessory {
    id: String,
    name: String,
    /// Empty when the item has no rarity line.
    rarity: String,
    recombobulated: bool,
}

impl Accessory {
    fn from_item(item: &Item) -> Self {
        let name = item.name.trim();
        Self {
            id: item.id.clone(),
            name: if name.is_empty() {
                item.id.clone()
            } else {
                name.to_string()
            },
            rarity: item.rarity.clone(),
            recombobulated: item.recombobulated,
        }
    }
}

/// An accessory from the Hypixel item list.
struct Listing {
    id: String,
    name: String,
    tier: String,
    /// Ids of the weaker items that upgrade into this one.
    lower: Vec<String>,
}

enum Status<'a> {
    Complete,
    /// Only a weaker item of the family is held.
    Upgradeable(&'a str),
    Missing,
}

impl Listing {
    fn status<'a>(&'a self, held: &HashSet<&str>) -> Status<'a> {
        // Alias variants (see `ALIASES`) are the same tier under another id.
        if held.iter().any(|id| base_of(id) == base_of(&self.id)) {
            return Status::Complete;
        }
        // The strongest held one: the item list order of `lower` goes from weak to strong.
        match self
            .lower
            .iter()
            .rev()
            .find(|id| held.contains(id.as_str()))
        {
            Some(id) => Status::Upgradeable(id),
            None => Status::Missing,
        }
    }
}

/// Accessory families and ids known to the Hypixel item list.
struct Catalog {
    accessory_ids: HashSet<String>,
    /// One entry per family: the highest tier of each upgrade chain, minus ignored items.
    families: Vec<Listing>,
}

impl Catalog {
    fn new(items: &Value, misc: &Value) -> Self {
        let upgrades = &upgrade_table(misc);
        let ignored: HashSet<&str> = misc["ignored_talisman"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let mut accessory_ids = HashSet::new();
        let mut families = Vec::new();
        for item in items["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|i| i["category"] == "ACCESSORY")
        {
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            accessory_ids.insert(id.to_string());
            // Lower tiers of an upgrade chain are listed in `talisman_upgrades` as keys.
            let lower_tier = upgrades[id].is_array();
            let rift_only = item["origin"] == "RIFT" && item["rift_transferrable"] != true;
            let unobtainable = rift_only || UNOBTAINABLE.contains(&id);
            if ignored.contains(id) || base_of(id) != id || lower_tier || unobtainable {
                continue;
            }
            // `talisman_upgrades` maps each item to every stronger one, so more entries
            // means a weaker item.
            let mut lower: Vec<(usize, String)> = upgrades
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(weaker, stronger)| {
                    let stronger = stronger.as_array()?;
                    stronger
                        .iter()
                        .any(|s| s == id)
                        .then(|| (stronger.len(), weaker.clone()))
                })
                .collect();
            lower.sort_by(|a, b| b.cmp(a));
            families.push(Listing {
                lower: lower.into_iter().map(|(_, id)| id).collect(),
                id: id.to_string(),
                name: strip_codes(item["name"].as_str().unwrap_or(id)),
                tier: item["tier"].as_str().unwrap_or("?").to_string(),
            });
        }
        Self {
            accessory_ids,
            families,
        }
    }
}

/// Base id of a tier-variant family, or the id itself.
fn base_of(id: &str) -> &str {
    ALIASES
        .iter()
        .find(|(_, members)| members.contains(&id))
        .map_or(id, |(base, _)| base)
}

fn rarity_rank(rarity: &str) -> usize {
    RARITY_POWER
        .iter()
        .position(|(r, _)| *r == rarity)
        .map_or(0, |i| i + 1)
}

fn by_rarity_then_name(
    rarity_a: &str,
    name_a: &str,
    rarity_b: &str,
    name_b: &str,
) -> std::cmp::Ordering {
    rarity_rank(rarity_b)
        .cmp(&rarity_rank(rarity_a))
        .then_with(|| name_a.cmp(name_b))
}

/// Magical power of one accessory, `None` when its rarity is unknown.
fn power(accessory: &Accessory) -> Option<u64> {
    let (_, base) = RARITY_POWER.iter().find(|(r, _)| *r == accessory.rarity)?;
    // Hegemony Artifact counts double.
    Some(if accessory.id == "HEGEMONY_ARTIFACT" {
        base * 2
    } else {
        *base
    })
}

struct Bag {
    active: Vec<Accessory>,
    /// Accessory and the reason it does not count.
    inactive: Vec<(Accessory, String)>,
}

/// Applies SkyCrypt's rules to the talisman bag: per tier family only the highest rarity is
/// active (the first one on a tie), and a lower tier is inactive once a higher one is owned.
fn evaluate(bag: &[Item], names: &HashMap<&str, String>, upgrades: &Value) -> Bag {
    let owned: HashSet<&str> = bag.iter().map(|i| i.id.as_str()).collect();
    let mut best: HashMap<&str, usize> = HashMap::new();
    for (index, item) in bag.iter().enumerate() {
        let current = best.entry(base_of(&item.id)).or_insert(index);
        if rarity_rank(&item.rarity) > rarity_rank(&bag[*current].rarity) {
            *current = index;
        }
    }

    let mut result = Bag {
        active: Vec::new(),
        inactive: Vec::new(),
    };
    for (index, item) in bag.iter().enumerate() {
        let accessory = Accessory::from_item(item);
        let higher = upgrades[item.id.as_str()]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|id| owned.contains(id));
        let reason = if let Some(higher) = higher {
            Some(format!("upgraded to {}", display(higher, names)))
        } else {
            let keep = best[&base_of(&item.id)];
            (keep != index).then(|| format!("duplicate of {}", display(&bag[keep].id, names)))
        };
        match reason {
            Some(reason) => result.inactive.push((accessory, reason)),
            None => result.active.push(accessory),
        }
    }
    result
}

fn display(id: &str, names: &HashMap<&str, String>) -> String {
    names.get(id).cloned().unwrap_or_else(|| title(id))
}

/// Accessories carried in the inventory, ender chest or backpacks. They never count.
fn stored_accessories(member: &Value, catalog: &Catalog) -> Result<Vec<(Accessory, String)>> {
    let inventory = &member["inventory"];
    let mut sources = vec![
        (
            "inventory".to_string(),
            decode_container(&inventory["inv_contents"])?,
        ),
        (
            "ender chest".to_string(),
            decode_container(&inventory["ender_chest_contents"])?,
        ),
    ];
    if let Some(backpacks) = inventory["backpack_contents"].as_object() {
        for (key, value) in backpacks {
            sources.push((backpack_label(key), decode_container(value)?));
        }
    }
    Ok(sources
        .into_iter()
        .flat_map(|(label, items)| {
            items
                .unwrap_or_default()
                .into_iter()
                .filter(|item| catalog.accessory_ids.contains(&item.id))
                .map(move |item| (Accessory::from_item(&item), format!("found in {label}")))
        })
        .collect())
}

fn summary(member: &Value, bag: &Bag, talisman_count: usize, catalog: &Catalog) -> Vec<String> {
    let storage = &member["accessory_bag_storage"];
    let held: HashSet<&str> = bag.active.iter().map(|a| a.id.as_str()).collect();
    let (mut complete, mut upgradeable, mut missing) = (0, 0, 0);
    for family in &catalog.families {
        match family.status(&held) {
            Status::Complete => complete += 1,
            Status::Upgradeable(_) => upgradeable += 1,
            Status::Missing => missing += 1,
        }
    }
    let mut lines = vec![
        format!(
            "{} active accessories, {talisman_count} in talisman bag ({} inactive)",
            bag.active.len(),
            bag.inactive.len(),
        ),
        format!(
            "Families (of {}): {complete} at top tier, {upgradeable} upgradeable (lower tier held), {missing} not owned",
            catalog.families.len(),
        ),
    ];

    let abicase = bag.active.iter().any(|a| a.id == "ABICASE");
    let accessory_power: u64 = bag.active.iter().filter_map(power).sum();
    let unknown_rarity = bag.active.iter().filter(|a| power(a).is_none()).count();
    // Abiphone: one magical power per two active contacts, only with an active Abicase.
    let contacts = member["nether_island_player_data"]["abiphone"]["active_contacts"]
        .as_array()
        .map(Vec::len);
    let (abiphone_power, abiphone) = match (abicase, contacts) {
        (false, _) => (0, "no Abicase".to_string()),
        (true, Some(count)) => (count as u64 / 2, format!("abiphone {}", count / 2)),
        (true, None) => (0, "abiphone contacts unknown".to_string()),
    };
    let computed = accessory_power + abiphone_power;
    let game = storage["highest_magical_power"].as_u64();
    let game_text = match game {
        Some(game) => format!(
            "game highest_magical_power {game}, difference {:+}",
            computed as i64 - game as i64
        ),
        None => "game highest_magical_power unknown".into(),
    };
    let unknown = if unknown_rarity > 0 {
        format!(", {unknown_rarity} with unknown rarity counted as 0")
    } else {
        String::new()
    };
    lines.push(format!(
        "Magical power: {computed} (accessories {accessory_power}, {abiphone}){unknown}; {game_text}"
    ));

    let selected = storage["selected_power"]
        .as_str()
        .map_or_else(|| "none".into(), title);
    let unlocked = storage["unlocked_powers"].as_array().map_or(0, Vec::len);
    let recombobulated = bag.active.iter().filter(|a| a.recombobulated).count();
    lines.push(format!(
        "Selected power: {selected} ({unlocked} unlocked); tuning: {}; recombobulated: {recombobulated}",
        tuning(storage)
    ));

    let breakdown: Vec<String> = RARITY_POWER
        .iter()
        .filter_map(|(rarity, _)| {
            let of_rarity: Vec<&Accessory> =
                bag.active.iter().filter(|a| a.rarity == *rarity).collect();
            (!of_rarity.is_empty()).then(|| {
                let mp: u64 = of_rarity.iter().filter_map(|a| power(a)).sum();
                format!("{} {} ({mp} MP)", title(rarity), of_rarity.len())
            })
        })
        .collect();
    lines.push(format!(
        "Rarities: {}",
        if breakdown.is_empty() {
            "none".into()
        } else {
            breakdown.join(", ")
        }
    ));
    lines
}

/// Tuning stats of the selected set, e.g. `Critical Damage 84, Walk Speed 12 (total 96)`.
fn tuning(storage: &Value) -> String {
    let Some(slot) = storage["tuning"]["slot_0"].as_object() else {
        return "unknown".into();
    };
    let stats: Vec<(&String, u64)> = slot
        .iter()
        .filter_map(|(stat, value)| Some((stat, value.as_u64().filter(|&v| v > 0)?)))
        .collect();
    if stats.is_empty() {
        return "none".into();
    }
    let total: u64 = stats.iter().map(|(_, v)| v).sum();
    let text: Vec<String> = stats
        .iter()
        .map(|(stat, value)| format!("{} {value}", title(stat)))
        .collect();
    format!("{} (total {})", text.join(", "), num(total as f64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(id: &str, rarity: &str) -> Item {
        Item {
            id: id.into(),
            name: title(id),
            rarity: rarity.into(),
            count: 1,
            ..Default::default()
        }
    }

    #[test]
    fn keeps_highest_rarity_and_highest_upgrade_active() {
        let bag = [
            item("WOLF_TALISMAN", "UNCOMMON"),
            item("WOLF_RING", "RARE"),
            item("HEGEMONY_ARTIFACT", "LEGENDARY"),
            item("WOLF_RING", "RARE"),
            item("CAMPFIRE_TALISMAN_22", "EPIC"),
            item("CAMPFIRE_TALISMAN_21", "MYTHIC"),
        ];
        let upgrades = json!({"WOLF_TALISMAN": ["WOLF_RING"]});
        let result = evaluate(&bag, &HashMap::new(), &upgrades);

        let active: Vec<&str> = result.active.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(
            active,
            ["WOLF_RING", "HEGEMONY_ARTIFACT", "CAMPFIRE_TALISMAN_21"]
        );
        let inactive: Vec<(&str, &str)> = result
            .inactive
            .iter()
            .map(|(a, reason)| (a.id.as_str(), reason.as_str()))
            .collect();
        assert_eq!(
            inactive,
            [
                ("WOLF_TALISMAN", "upgraded to Wolf Ring"),
                ("WOLF_RING", "duplicate of Wolf Ring"),
                ("CAMPFIRE_TALISMAN_22", "duplicate of Campfire Talisman 21"),
            ]
        );
        let hegemony = result.active.iter().find(|a| a.id == "HEGEMONY_ARTIFACT");
        assert_eq!(hegemony.and_then(power), Some(32));
    }

    #[test]
    fn tells_upgradeable_families_from_missing_ones() {
        let items = json!({"items": [
            {"id": "ZOMBIE_TALISMAN", "category": "ACCESSORY"},
            {"id": "ZOMBIE_RING", "category": "ACCESSORY"},
            {"id": "ZOMBIE_ARTIFACT", "category": "ACCESSORY"}
        ]});
        let misc = json!({"talisman_upgrades": {
            "ZOMBIE_TALISMAN": ["ZOMBIE_RING", "ZOMBIE_ARTIFACT"],
            "ZOMBIE_RING": ["ZOMBIE_ARTIFACT"]
        }});
        let catalog = Catalog::new(&items, &misc);
        let [family] = &catalog.families[..] else {
            panic!("expected one family");
        };
        let held = |ids: &[&'static str]| ids.iter().copied().collect::<HashSet<_>>();
        assert!(matches!(family.status(&held(&[])), Status::Missing));
        assert!(matches!(
            family.status(&held(&["ZOMBIE_TALISMAN", "ZOMBIE_RING"])),
            Status::Upgradeable("ZOMBIE_RING")
        ));
        assert!(matches!(
            family.status(&held(&["ZOMBIE_ARTIFACT"])),
            Status::Complete
        ));
    }
}
