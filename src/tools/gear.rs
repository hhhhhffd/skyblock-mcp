//! Equipped armor and equipment, weapons in storage and wardrobe loadouts.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{
    App,
    args::{SectionArgs, limit},
    format::{finish, matches, paged},
    inventory::{Item, backpack_label, decode_container, enchant_name, without_stars},
    profile::Profile,
};

const WEAPON_WORDS: [&str; 3] = ["SWORD", "BOW", "WAND"];
/// Ascending rarity; an unknown rarity ranks below every known one.
const RARITY_ORDER: [&str; 10] = [
    "COMMON",
    "UNCOMMON",
    "RARE",
    "EPIC",
    "LEGENDARY",
    "MYTHIC",
    "DIVINE",
    "SUPREME",
    "SPECIAL",
    "VERY SPECIAL",
];
const ARMOR_PIECES: [&str; 4] = ["HELMET", "CHESTPLATE", "LEGGINGS", "BOOTS"];
const EQUIPMENT_SLOTS: [&str; 4] = [
    "EQUIPMENT_SLOT_1",
    "EQUIPMENT_SLOT_2",
    "EQUIPMENT_SLOT_3",
    "EQUIPMENT_SLOT_4",
];
const ENCHANTMENTS_SHOWN: usize = 3;
/// A query matching at most this many items shows everything applied to them.
const DETAILED_MATCHES: usize = 3;

pub async fn run(app: &App, args: &SectionArgs) -> Result<String> {
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let member = profile.member();
    let query = args.query();
    let section = args.section();
    let lists = matches!(section.as_deref(), Some("weapons" | "wardrobe"))
        || (section.is_none() && query.is_some());
    if !lists && (args.limit.is_some() || args.offset > 0) {
        let shown = section.as_deref().unwrap_or("the summary");
        bail!(
            "limit and offset work with section weapons or wardrobe, or with a query, not with {shown}"
        );
    }
    let mut lines = vec![profile.header()];
    match section.as_deref() {
        None => {
            let armor = decode_container(&member["inventory"]["inv_armor"])?;
            let equipment = decode_container(&member["inventory"]["equipment_contents"])?;
            if armor.is_none() && equipment.is_none() {
                bail!("inventory API is disabled for this profile, gear is unavailable");
            }
            let armor: Vec<&Item> = armor
                .iter()
                .flatten()
                .filter(|i| matches_item(i, query))
                .collect();
            let equipment: Vec<&Item> = equipment
                .iter()
                .flatten()
                .filter(|i| matches_item(i, query))
                .collect();
            let detailed = query.is_some() && armor.len() + equipment.len() <= DETAILED_MATCHES;
            lines.push("Armor:".into());
            push_items(&mut lines, &armor, detailed);
            lines.push("Equipment:".into());
            push_items(&mut lines, &equipment, detailed);
            if let Some(query) = query {
                stored(member, args, query, &mut lines)?;
            }
        }
        Some("armor") => {
            let armor = present(
                decode_container(&member["inventory"]["inv_armor"])?,
                "armor",
            )?;
            push_filtered(&mut lines, &armor, query);
        }
        Some("equipment") => {
            let equipment = present(
                decode_container(&member["inventory"]["equipment_contents"])?,
                "equipment",
            )?;
            push_filtered(&mut lines, &equipment, query);
        }
        Some("weapons") => weapons(member, args, query, &mut lines)?,
        Some("wardrobe") => wardrobe(member, args, query, &mut lines)?,
        Some(other) => {
            bail!("unknown gear section '{other}', use one of: armor, equipment, weapons, wardrobe")
        }
    }
    Ok(finish(lines))
}

fn present(items: Option<Vec<Item>>, what: &str) -> Result<Vec<Item>> {
    items.with_context(|| {
        format!("{what} is not available (inventory API disabled or never opened)")
    })
}

fn matches_item(item: &Item, query: Option<&str>) -> bool {
    query.is_none_or(|q| matches(&item.name, q) || matches(&item.id, q))
}

fn push_filtered(lines: &mut Vec<String>, items: &[Item], query: Option<&str>) {
    let found: Vec<&Item> = items.iter().filter(|i| matches_item(i, query)).collect();
    let detailed = query.is_some() && found.len() <= DETAILED_MATCHES;
    push_items(lines, &found, detailed);
}

fn push_items(lines: &mut Vec<String>, items: &[&Item], detailed: bool) {
    if detailed {
        lines.extend(items.iter().flat_map(|item| details(item)));
    } else {
        let rows = items
            .iter()
            .map(|item| (identity(item), format!("- {}", describe(item)), item.count));
        lines.extend(counted(rows));
    }
    if items.is_empty() {
        lines.push("- none".into());
    }
}

/// Everything that tells two items apart; the short row leaves much of it out.
fn identity(item: &Item) -> String {
    details(item).join("\n")
}

/// Joins rows of one identity, in first-seen order, adding the item count to rows holding several.
fn counted(rows: impl Iterator<Item = (String, String, u32)>) -> Vec<String> {
    let mut joined: Vec<(String, u32)> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (identity, row, count) in rows {
        match seen.get(&identity) {
            Some(&at) => joined[at].1 += count,
            None => {
                seen.insert(identity, joined.len());
                joined.push((row, count));
            }
        }
    }
    joined
        .into_iter()
        .map(|(row, count)| match count {
            0 | 1 => row,
            _ => format!("{row} x{count}"),
        })
        .collect()
}

/// Everything applied to an item, to compare it with market listings.
fn details(item: &Item) -> Vec<String> {
    let name = if item.stars > 0 {
        without_stars(name_of(item))
    } else {
        name_of(item).to_string()
    };
    let mut head = format!("- {name}");
    if !item.rarity.is_empty() {
        head.push_str(&format!(" [{}]", item.rarity));
    }
    head.push_str(&format!(" id {}", item.id));
    let mut lines = vec![head];
    let reforge = item.reforge.as_deref().unwrap_or("none");
    lines.push(format!("  stars {}, reforge {reforge}", item.stars));
    if !item.upgrades.is_empty() {
        lines.push(format!("  upgrades: {}", item.upgrades.join(", ")));
    }
    if !item.enchantments.is_empty() {
        let all: Vec<String> = item
            .enchantments
            .iter()
            .map(|(id, level)| format!("{} {level}", enchant_name(id)))
            .collect();
        lines.push(format!(
            "  enchantments ({}): {}",
            all.len(),
            all.join(", ")
        ));
    }
    lines
}

/// Item name without the leading spaces some names carry, or the id when unnamed.
fn name_of(item: &Item) -> &str {
    let name = item.name.trim();
    if name.is_empty() {
        item.id.as_str()
    } else {
        name
    }
}

/// `Name [RARITY]`, for lists where the stats would not fit.
fn short(item: &Item) -> String {
    if item.rarity.is_empty() {
        name_of(item).to_string()
    } else {
        format!("{} [{}]", name_of(item), item.rarity)
    }
}

/// `Name [RARITY] | stars N | reforge X | Enchant 7, Enchant 5 (+2)`.
fn describe(item: &Item) -> String {
    // The count says the same as the star glyphs, master stars included.
    let name = if item.stars > 0 {
        without_stars(name_of(item))
    } else {
        name_of(item).to_string()
    };
    let mut parts = vec![name];
    if !item.rarity.is_empty() {
        parts.push(format!("[{}]", item.rarity));
    }
    if item.stars > 0 {
        parts.push(format!("stars {}", item.stars));
    }
    if let Some(reforge) = &item.reforge {
        parts.push(format!("reforge {reforge}"));
    }
    if !item.enchantments.is_empty() {
        let shown: Vec<String> = item
            .enchantments
            .iter()
            .take(ENCHANTMENTS_SHOWN)
            .map(|(id, level)| format!("{} {level}", enchant_name(id)))
            .collect();
        let hidden = item.enchantments.len().saturating_sub(ENCHANTMENTS_SHOWN);
        let more = if hidden > 0 {
            format!(" (+{hidden})")
        } else {
            String::new()
        };
        parts.push(format!("{}{more}", shown.join(", ")));
    }
    parts.join(" | ")
}

fn rarity_rank(rarity: &str) -> usize {
    RARITY_ORDER
        .iter()
        .position(|r| *r == rarity)
        .map_or(0, |i| i + 1)
}

/// Items of the inventory, ender chest and backpacks with their location; `None` when the
/// inventory API hides all of them.
fn storage(member: &Value) -> Result<Option<Vec<(String, Item)>>> {
    let inventory = &member["inventory"];
    let mut sources = vec![
        ("inventory".to_string(), &inventory["inv_contents"]),
        (
            "ender chest".to_string(),
            &inventory["ender_chest_contents"],
        ),
    ];
    if let Some(backpacks) = inventory["backpack_contents"].as_object() {
        let mut keys: Vec<&String> = backpacks.keys().collect();
        keys.sort_by_key(|k| k.parse::<u32>().unwrap_or(u32::MAX));
        for key in keys {
            sources.push((backpack_label(key), &backpacks[key]));
        }
    }
    let mut items = None;
    for (location, container) in sources {
        if let Some(found) = decode_container(container)? {
            items
                .get_or_insert_with(Vec::new)
                .extend(found.into_iter().map(|item| (location.clone(), item)));
        }
    }
    Ok(items)
}

/// One row per distinct item and place, identical stacks joined.
fn stored_rows(found: &[(String, Item)], detailed: bool) -> Vec<String> {
    counted(found.iter().map(|(location, item)| {
        let row = if detailed {
            format!("{}\n  in {location}", details(item).join("\n"))
        } else {
            format!("- {} ({location})", describe(item))
        };
        (format!("{location}\n{}", identity(item)), row, item.count)
    }))
}

/// Appends `heading` with the number of rows, then the requested page of them.
fn push_stored(
    lines: &mut Vec<String>,
    found: &[(String, Item)],
    args: &SectionArgs,
    heading: impl Fn(usize) -> String,
) {
    let detailed = args.query().is_some() && found.len() <= DETAILED_MATCHES;
    let rows = stored_rows(found, detailed);
    let mut head = heading(found.len());
    if rows.len() < found.len() {
        head.push_str(&format!(
            ", identical ones joined into {} row(s)",
            rows.len()
        ));
    }
    lines.push(head);
    // Nothing stored needs no note about the offset, which may still apply to nothing else.
    if !rows.is_empty() {
        paged(lines, &rows, args.offset, limit(args.limit, 10));
    }
}

/// Stored items matching `query`, so that an item the player owns but does not wear is found.
fn stored(member: &Value, args: &SectionArgs, query: &str, lines: &mut Vec<String>) -> Result<()> {
    let Some(items) = storage(member)? else {
        lines.push("Stored: not available (inventory API disabled)".into());
        return Ok(());
    };
    let found: Vec<(String, Item)> = items
        .into_iter()
        .filter(|(_, item)| matches_item(item, Some(query)))
        .collect();
    push_stored(lines, &found, args, |n| {
        format!("Stored (not worn): {n} match(es)")
    });
    Ok(())
}

/// Weapons from inventory, ender chest and backpacks, best rarity first.
fn weapons(
    member: &Value,
    args: &SectionArgs,
    query: Option<&str>,
    lines: &mut Vec<String>,
) -> Result<()> {
    let Some(items) = storage(member)? else {
        bail!("inventory API is disabled for this profile, storage is unavailable");
    };
    let mut found: Vec<(String, Item)> = items
        .into_iter()
        .filter(|(_, item)| {
            let is_weapon = item
                .lore
                .last()
                .is_some_and(|line| WEAPON_WORDS.iter().any(|word| line.contains(word)));
            is_weapon && matches_item(item, query)
        })
        .collect();
    found.sort_by_key(|(_, item)| std::cmp::Reverse(rarity_rank(&item.rarity)));

    push_stored(lines, &found, args, |n| format!("{n} weapon(s) in storage"));
    Ok(())
}

const DEFAULT_WARDROBE_LIMIT: usize = 20;

/// Loadouts with their armor and equipment sets, followed by saved sets no loadout uses.
/// The worn set is stored empty under `loadout`: its items are in the equipped containers.
fn wardrobe(
    member: &Value,
    args: &SectionArgs,
    query: Option<&str>,
    lines: &mut Vec<String>,
) -> Result<()> {
    let loadout = &member["loadout"];
    if !loadout.is_object() {
        bail!("wardrobe data is not available for this profile");
    }
    let armor = Sets::read(
        &loadout["armor"],
        &member["inventory"]["inv_armor"],
        &ARMOR_PIECES,
    )?;
    let equipment = Sets::read(
        &loadout["equipment"],
        &member["inventory"]["equipment_contents"],
        &EQUIPMENT_SLOTS,
    )?;

    let mut entries = Vec::new();
    let (mut used_armor, mut used_equipment) = (HashSet::new(), HashSet::new());
    if let Some(slots) = loadout["loadouts"].as_object() {
        for key in sorted_ids(slots) {
            let slot = &slots[&key.to_string()];
            let armor_id = slot["armor_set_id"].as_u64();
            let equipment_id = slot["equipment_set_id"].as_u64();
            used_armor.extend(armor_id);
            used_equipment.extend(equipment_id);
            let worn = (armor_id.is_some() || equipment_id.is_some())
                && armor_id.is_none_or(|id| armor.equipped == Some(id))
                && equipment_id.is_none_or(|id| equipment.equipped == Some(id));
            let marker = if worn { " (equipped)" } else { "" };
            let name = slot["name"]
                .as_str()
                .map_or_else(|| format!("Loadout {key}"), str::to_string);
            let pieces = |sets: &Sets, id: Option<u64>| {
                id.and_then(|id| sets.pieces(id))
                    .unwrap_or_else(|| "none".to_string())
            };
            entries.push(if armor_id.is_none() && equipment_id.is_none() {
                format!("{name}: empty")
            } else {
                format!(
                    "{name}{marker}: armor {}; equipment {}",
                    pieces(&armor, armor_id),
                    pieces(&equipment, equipment_id)
                )
            });
        }
    }
    for (kind, sets, used) in [
        ("Armor", &armor, &used_armor),
        ("Equipment", &equipment, &used_equipment),
    ] {
        for id in sets.items.keys().filter(|id| !used.contains(*id)) {
            let marker = if sets.equipped == Some(*id) {
                " (equipped)"
            } else {
                ""
            };
            if let Some(pieces) = sets.pieces(*id) {
                entries.push(format!("{kind} set {id}{marker}, in no loadout: {pieces}"));
            }
        }
    }
    entries.retain(|line| query.is_none_or(|q| matches(line, q)));
    lines.push(format!("{} wardrobe entries", entries.len()));
    let rows: Vec<String> = entries.iter().map(|line| format!("- {line}")).collect();
    paged(
        lines,
        &rows,
        args.offset,
        limit(args.limit, DEFAULT_WARDROBE_LIMIT),
    );
    Ok(())
}

/// Saved armor or equipment sets by id.
struct Sets {
    items: BTreeMap<u64, Vec<String>>,
    equipped: Option<u64>,
}

impl Sets {
    fn read(saved: &Value, worn: &Value, slots: &[&str]) -> Result<Self> {
        let equipped = saved["equipped_set"].as_u64();
        let mut items = BTreeMap::new();
        if let Some(sets) = saved.as_object() {
            for id in sorted_ids(sets) {
                let mut pieces = Vec::new();
                for slot in slots {
                    if let Some(item) = first_item(&sets[&id.to_string()][*slot])? {
                        pieces.push(short(&item));
                    }
                }
                items.insert(id, pieces);
            }
        }
        if let Some(id) = equipped {
            let pieces = decode_container(worn)?.unwrap_or_default();
            items.insert(id, pieces.iter().map(short).collect());
        }
        Ok(Self { items, equipped })
    }

    /// `None` for a set holding nothing.
    fn pieces(&self, id: u64) -> Option<String> {
        let pieces = self.items.get(&id)?;
        (!pieces.is_empty()).then(|| pieces.join(", "))
    }
}

/// The numeric keys of a map, ascending.
fn sorted_ids(map: &serde_json::Map<String, Value>) -> Vec<u64> {
    let mut ids: Vec<u64> = map.keys().filter_map(|k| k.parse().ok()).collect();
    ids.sort_unstable();
    ids
}

fn first_item(container: &Value) -> Result<Option<Item>> {
    Ok(decode_container(container)?.and_then(|items| items.into_iter().next()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn describes_rarity_stars_reforge_and_top_enchantments() {
        let item = Item {
            name: "Heroic Hyperion ✪✪".into(),
            rarity: "LEGENDARY".into(),
            stars: 2,
            reforge: Some("Heroic".into()),
            enchantments: vec![
                ("sharpness".into(), 7),
                ("ultimate_wise".into(), 5),
                ("growth".into(), 4),
                ("looting".into(), 1),
            ],
            ..Default::default()
        };
        assert_eq!(
            describe(&item),
            "Heroic Hyperion | [LEGENDARY] | stars 2 | reforge Heroic | Sharpness 7, Ultimate Wise 5, Growth 4 (+1)"
        );
    }

    #[test]
    fn joins_only_identical_items() {
        let sword = |upgrades: &[&str]| {
            let item = Item {
                name: "Hyperion".into(),
                count: 1,
                upgrades: upgrades.iter().map(|u| u.to_string()).collect(),
                ..Default::default()
            };
            ("inventory".to_string(), item)
        };
        let found = [sword(&[]), sword(&["recomb"]), sword(&[])];
        assert_eq!(
            stored_rows(&found, false),
            ["- Hyperion (inventory) x2", "- Hyperion (inventory)"]
        );
    }

    #[test]
    fn ranks_weapons_by_rarity_from_the_rarity_line() {
        let weapon = |rarity: &str, line: &str| Item {
            rarity: rarity.into(),
            lore: vec![line.into()],
            ..Default::default()
        };
        let mut found = [
            weapon("EPIC", "EPIC BOW"),
            weapon("MYTHIC", "MYTHIC SWORD"),
            weapon("LEGENDARY", "LEGENDARY WAND"),
        ];
        found.sort_by_key(|item| std::cmp::Reverse(rarity_rank(&item.rarity)));
        let rarities: Vec<&str> = found.iter().map(|i| i.rarity.as_str()).collect();
        assert_eq!(rarities, ["MYTHIC", "LEGENDARY", "EPIC"]);
    }

    #[test]
    fn marks_the_loadout_whose_sets_are_worn_and_pages_entries() {
        let member = json!({
            "inventory": {},
            "loadout": {
                "loadouts": {
                    "1": {"name": "Loadout 1"},
                    "2": {"name": "Loadout 2", "armor_set_id": 8}
                },
                "armor": {"equipped_set": 8}
            }
        });
        let mut args = SectionArgs {
            player: None,
            profile: None,
            section: None,
            query: None,
            limit: None,
            offset: 0,
            force: false,
        };
        let mut lines = Vec::new();
        wardrobe(&member, &args, None, &mut lines).unwrap();
        assert_eq!(
            lines,
            [
                "2 wardrobe entries",
                "- Loadout 1: empty",
                "- Loadout 2 (equipped): armor none; equipment none"
            ]
        );
        args.offset = 1;
        let mut paged = Vec::new();
        wardrobe(&member, &args, None, &mut paged).unwrap();
        assert_eq!(paged.len(), 2);
    }
}
