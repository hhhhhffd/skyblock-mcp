//! Decoding of Hypixel item containers (base64 + gzip + NBT).

use std::{collections::HashMap, io::Read};

use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use fastnbt::Value as Nbt;
use serde_json::Value;

use crate::format::{strip_codes, title};

/// Cap on a decompressed container, far above any real one.
const MAX_DECODED_BYTES: u64 = 32 * 1024 * 1024;

const RARITIES: [&str; 11] = [
    "VERY SPECIAL",
    "UNCOMMON",
    "COMMON",
    "RARE",
    "EPIC",
    "LEGENDARY",
    "MYTHIC",
    "DIVINE",
    "SUPREME",
    "SPECIAL",
    "ADMIN",
];

#[derive(Debug, Clone, Default)]
pub struct Item {
    /// SkyBlock item id (`ExtraAttributes.id`); empty for vanilla items.
    pub id: String,
    /// Display name without color codes (includes reforge prefix and stars).
    pub name: String,
    pub count: u32,
    /// From the last lore line, e.g. `LEGENDARY`; empty when unknown.
    pub rarity: String,
    pub recombobulated: bool,
    pub reforge: Option<String>,
    /// Dungeon / upgrade stars.
    pub stars: u32,
    /// Sorted by level, highest first.
    pub enchantments: Vec<(String, i32)>,
    /// Applied upgrades besides stars, reforge and enchantments, e.g. `ether transmission`.
    pub upgrades: Vec<String>,
    /// Pet type (e.g. `GOLDEN_DRAGON`) when the item is a pet.
    pub pet_type: Option<String>,
    /// Item a pet holds, by id.
    pub held_item: Option<String>,
    /// Lore lines without color codes.
    pub lore: Vec<String>,
}

/// Backpack label with the slot number the game shows (the API counts from 0).
pub fn backpack_label(key: &str) -> String {
    match key.parse::<u32>() {
        Ok(index) => format!("backpack {}", index + 1),
        Err(_) => format!("backpack {key}"),
    }
}

/// Decodes a `{ "data": "<base64>" }` container into its slots; empty slots are skipped.
/// `Ok(None)` means the container is absent (never used, or the inventory API is disabled).
pub fn decode_container(container: &Value) -> Result<Option<Vec<Item>>> {
    container["data"].as_str().map(decode).transpose()
}

pub fn decode(data: &str) -> Result<Vec<Item>> {
    let root = nbt(data)?;
    let Some(Nbt::List(slots)) = child(&root, "i") else {
        anyhow::bail!("item data has no item list");
    };
    Ok(slots.iter().filter_map(item).collect())
}

/// Decodes a toolkit slot: the item's attributes alone, without name, lore or item list.
pub fn decode_tool(data: &str) -> Result<Item> {
    let attributes = nbt(data)?;
    let id = child(&attributes, "id")
        .and_then(text)
        .context("toolkit item has no id")?;
    Ok(Item {
        id,
        count: 1,
        upgrades: upgrades(Some(&attributes)),
        ..Default::default()
    })
}

fn nbt(data: &str) -> Result<Nbt> {
    let compressed = STANDARD.decode(data).context("item data is not base64")?;
    let mut bytes = Vec::new();
    flate2::read::GzDecoder::new(compressed.as_slice())
        .take(MAX_DECODED_BYTES)
        .read_to_end(&mut bytes)
        .context("item data is not gzip")?;
    fastnbt::from_bytes(&bytes).context("item data is not NBT")
}

fn item(slot: &Nbt) -> Option<Item> {
    let tag = child(slot, "tag")?;
    let display = child(tag, "display");
    let extra = child(tag, "ExtraAttributes");
    let attr = |name: &str| extra.and_then(|e| child(e, name));

    let lore: Vec<String> = match display.and_then(|d| child(d, "Lore")) {
        Some(Nbt::List(lines)) => lines
            .iter()
            .filter_map(text)
            .map(|l| strip_codes(&l))
            .collect(),
        _ => Vec::new(),
    };
    let mut enchantments: Vec<(String, i32)> = match attr("enchantments") {
        Some(Nbt::Compound(map)) => map
            .iter()
            .filter_map(|(name, level)| Some((name.clone(), int(level)? as i32)))
            .collect(),
        _ => Vec::new(),
    };
    enchantments.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let positive = |name: &str| attr(name).and_then(int).unwrap_or(0).max(0) as u32;
    let pet = attr("petInfo")
        .and_then(text)
        .and_then(|info| serde_json::from_str::<Value>(&info).ok());
    let pet_field = |name: &str| pet.as_ref()?[name].as_str().map(str::to_string);
    let id = attr("id").and_then(text).unwrap_or_default();
    let mut name = display
        .and_then(|d| child(d, "Name"))
        .and_then(text)
        .map(|n| strip_codes(&n))
        .unwrap_or_default();
    // Fragged dungeon items are marked by an icon alone, which the cleanup removes.
    if id.starts_with("STARRED_") && !name.contains('⚚') {
        name.push_str(" (fragged)");
    }
    Some(Item {
        id,
        name,
        count: child(slot, "Count").and_then(int).unwrap_or(1).max(0) as u32,
        rarity: lore.last().map(|l| rarity(l)).unwrap_or_default(),
        recombobulated: positive("rarity_upgrades") > 0,
        reforge: attr("modifier").and_then(text).map(|m| reforge_name(&m)),
        upgrades: upgrades(extra),
        pet_type: pet_field("type"),
        held_item: pet_field("heldItem"),
        stars: positive("upgrade_level").max(positive("dungeon_item_level")),
        enchantments,
        lore,
    })
}

/// Display name of a reforge; a few stone reforges are stored under the stone's id.
fn reforge_name(modifier: &str) -> String {
    match modifier {
        "aote_stone" => "Warped".to_string(),
        other => title(other),
    }
}

fn upgrades(extra: Option<&Nbt>) -> Vec<String> {
    let attr = |name: &str| extra.and_then(|e| child(e, name));
    let count = |name: &str| attr(name).and_then(int).unwrap_or(0);
    let mut found = Vec::new();
    if count("rarity_upgrades") > 0 {
        found.push("recomb".to_string());
    }
    if count("ethermerge") > 0 {
        found.push("ether transmission".to_string());
    }
    for (key, label) in [
        ("tuned_transmission", "transmission tuner"),
        ("hot_potato_count", "potato books"),
        ("art_of_war_count", "art of war"),
        ("wood_singularity_count", "wood singularity"),
    ] {
        let n = count(key);
        if n > 0 {
            found.push(format!("{label} {n}"));
        }
    }
    if let Some(Nbt::List(scrolls)) = attr("ability_scroll") {
        found.extend(scrolls.iter().filter_map(text).map(|s| title(&s)));
    }
    for key in [
        "power_ability_scroll",
        "drill_part_engine",
        "drill_part_fuel_tank",
        "drill_part_upgrade_module",
        "skin",
        "dye_item",
    ] {
        if let Some(value) = attr(key).and_then(text) {
            found.push(title(&value));
        }
    }
    if let Some(Nbt::Compound(gems)) = attr("gems") {
        found.extend(gemstones(gems));
    }
    found
}

/// `gem Fine Jasper`, one per filled slot. A slot is `JASPER_0`, or a universal one such as
/// `COMBAT_0` whose stone is named by `COMBAT_0_gem`.
fn gemstones(gems: &HashMap<String, Nbt>) -> Vec<String> {
    let mut slots: Vec<&String> = gems
        .keys()
        .filter(|k| *k != "unlocked_slots" && !k.ends_with("_gem"))
        .collect();
    slots.sort();
    slots
        .into_iter()
        .filter_map(|slot| {
            let value = &gems[slot];
            let quality = text(value).or_else(|| child(value, "quality").and_then(text))?;
            let stone = gems
                .get(&format!("{slot}_gem"))
                .and_then(text)
                .unwrap_or_else(|| {
                    slot.trim_end_matches(|c: char| c.is_ascii_digit())
                        .to_string()
                });
            Some(format!("gem {} {}", title(&quality), title(&stone)))
        })
        .collect()
}

fn rarity(line: &str) -> String {
    RARITIES
        .iter()
        .find(|r| line.contains(*r))
        .map(|r| r.to_string())
        .unwrap_or_default()
}

fn child<'a>(value: &'a Nbt, name: &str) -> Option<&'a Nbt> {
    match value {
        Nbt::Compound(map) => map.get(name),
        _ => None,
    }
}

fn text(value: &Nbt) -> Option<String> {
    match value {
        Nbt::String(s) => Some(s.clone()),
        _ => None,
    }
}

fn int(value: &Nbt) -> Option<i64> {
    match value {
        Nbt::Byte(v) => Some((*v).into()),
        Nbt::Short(v) => Some((*v).into()),
        Nbt::Int(v) => Some((*v).into()),
        Nbt::Long(v) => Some(*v),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    fn compound<const N: usize>(entries: [(&str, Nbt); N]) -> Nbt {
        Nbt::Compound(HashMap::from(entries.map(|(k, v)| (k.to_string(), v))))
    }

    #[test]
    fn decodes_items_and_skips_empty_slots() {
        let sword = compound([
            ("Count", Nbt::Byte(1)),
            (
                "tag",
                compound([
                    (
                        "display",
                        compound([
                            ("Name", Nbt::String("§6Heroic Hyperion §c✪".into())),
                            (
                                "Lore",
                                Nbt::List(vec![Nbt::String("§6§l§ka§r LEGENDARY SWORD".into())]),
                            ),
                        ]),
                    ),
                    (
                        "ExtraAttributes",
                        compound([
                            ("id", Nbt::String("HYPERION".into())),
                            ("modifier", Nbt::String("heroic".into())),
                            ("upgrade_level", Nbt::Int(5)),
                            ("enchantments", compound([("sharpness", Nbt::Int(7))])),
                        ]),
                    ),
                ]),
            ),
        ]);
        let root = compound([("i", Nbt::List(vec![compound([]), sword]))]);
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(&fastnbt::to_bytes(&root).unwrap()).unwrap();

        let items = decode(&STANDARD.encode(gz.finish().unwrap())).unwrap();

        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.id, "HYPERION");
        assert_eq!(item.name, "Heroic Hyperion ✪");
        assert_eq!(item.rarity, "LEGENDARY");
        assert_eq!(item.stars, 5);
        assert_eq!(item.reforge.as_deref(), Some("Heroic"));
        assert_eq!(item.enchantments, [("sharpness".to_string(), 7)]);
    }
}
