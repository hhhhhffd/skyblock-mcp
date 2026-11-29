//! Decoding of Hypixel item containers (base64 + gzip + NBT).

use std::io::Read;

use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use fastnbt::Value as Nbt;
use serde_json::Value;

use crate::format::strip_codes;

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
    pub hot_potato_count: u32,
    /// Sorted by level, highest first.
    pub enchantments: Vec<(String, i32)>,
    /// Lore lines without color codes.
    pub lore: Vec<String>,
}

/// Decodes a `{ "data": "<base64>" }` container into its slots; empty slots are skipped.
/// `Ok(None)` means the container is absent (never used, or the inventory API is disabled).
pub fn decode_container(container: &Value) -> Result<Option<Vec<Item>>> {
    container["data"].as_str().map(decode).transpose()
}

pub fn decode(data: &str) -> Result<Vec<Item>> {
    let compressed = STANDARD.decode(data).context("item data is not base64")?;
    let mut bytes = Vec::new();
    flate2::read::GzDecoder::new(compressed.as_slice())
        .take(MAX_DECODED_BYTES)
        .read_to_end(&mut bytes)
        .context("item data is not gzip")?;
    let root: Nbt = fastnbt::from_bytes(&bytes).context("item data is not NBT")?;
    let Some(Nbt::List(slots)) = child(&root, "i") else {
        anyhow::bail!("item data has no item list");
    };
    Ok(slots.iter().filter_map(item).collect())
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
    Some(Item {
        id: attr("id").and_then(text).unwrap_or_default(),
        name: display
            .and_then(|d| child(d, "Name"))
            .and_then(text)
            .map(|n| strip_codes(&n))
            .unwrap_or_default(),
        count: child(slot, "Count").and_then(int).unwrap_or(1).max(0) as u32,
        rarity: lore.last().map(|l| rarity(l)).unwrap_or_default(),
        recombobulated: positive("rarity_upgrades") > 0,
        reforge: attr("modifier").and_then(text),
        stars: positive("upgrade_level").max(positive("dungeon_item_level")),
        hot_potato_count: positive("hot_potato_count"),
        enchantments,
        lore,
    })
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
    use std::{collections::HashMap, io::Write};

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
        assert_eq!(item.enchantments, [("sharpness".to_string(), 7)]);
    }
}
