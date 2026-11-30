//! Decoding of Hypixel item containers (base64 + gzip + NBT).

use std::{collections::HashMap, io::Read};

use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use fastnbt::Value as Nbt;
use serde_json::Value;

use crate::format::{squash, strip_codes, title};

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
    /// Applied upgrades besides stars, reforge, enchantments and gems, e.g. `ether transmission`.
    pub upgrades: Vec<String>,
    /// Gemstones in the item's slots, e.g. `Fine Jasper`.
    pub gems: Vec<String>,
    /// Pet type (e.g. `GOLDEN_DRAGON`) when the item is a pet.
    pub pet_type: Option<String>,
    /// Item a pet holds, by id.
    pub held_item: Option<String>,
    /// Lore lines without color codes.
    pub lore: Vec<String>,
    /// Unique id of this exact item; most stackable items have none.
    pub uuid: Option<String>,
    /// Dungeon drop quality, 0 to 50 (`baseStatBoostPercentage`).
    pub quality: Option<u32>,
    /// Dungeon floor tier the item dropped from (`item_tier`), see `floor_name`.
    pub floor_tier: Option<u32>,
    /// Potato books applied: up to 10 hot and 5 fuming.
    pub potato_books: u32,
    /// Slot in its container, from 0, empty slots counted.
    pub slot: usize,
}

/// Enchantments the game calls something else than their id says, as item lore shows them.
const RENAMED_ENCHANTMENTS: [(&str, &str); 14] = [
    ("aiming", "Dragon Tracer"),
    ("arcane", "Woodsplitter"),
    ("dragon_hunter", "Gravity"),
    ("ferocious_mana", "Vivacious Vitality"),
    ("hardened_mana", "Hardened Vitality"),
    ("looting_new", "Looting"),
    ("magmarizer", "Pyroclasm"),
    ("mana_vampire", "Vampiric Vitality"),
    ("pristine", "Prismatic"),
    ("strong_mana", "Strong Vitality"),
    ("syphon", "Drain"),
    ("turbo_cactus", "Turbo-Cacti"),
    ("turbo_coco", "Turbo-Cocoa"),
    ("ultimate_reiterate", "Duplex"),
];

/// Ultimate enchantments that keep the word in their game name.
const NAMED_ULTIMATE: [&str; 2] = ["ultimate_jerry", "ultimate_wise"];

/// Glyphs of dungeon stars and the numbers of master stars.
const STAR_GLYPHS: [char; 6] = ['✪', '➊', '➋', '➌', '➍', '➎'];
/// Stars the name can show as glyphs; higher ones differ only by color, which is removed.
const GLYPH_STARS: u32 = 5;

/// The name the game shows for an enchantment id.
pub fn enchant_name(id: &str) -> String {
    let id = id.to_ascii_lowercase();
    if let Some((_, name)) = RENAMED_ENCHANTMENTS.iter().find(|(known, _)| *known == id) {
        return name.to_string();
    }
    if id == "ultimate_bobbin_time" {
        return "Bobbin' Time".to_string();
    }
    match id.strip_prefix("ultimate_") {
        Some(rest) if !NAMED_ULTIMATE.contains(&id.as_str()) => title(rest),
        _ => title(&id),
    }
}

/// A wanted upgrade written with an enchantment id ("ultimate reiterate 5", "dragon hunter"),
/// rewritten to the game name. Other text is returned unchanged.
pub fn game_term(term: &str) -> String {
    // Most ultimate enchantments drop the word in game.
    let term = match term.split_once([' ', '_']) {
        Some((first, rest))
            if first.eq_ignore_ascii_case("ultimate")
                && !NAMED_ULTIMATE
                    .iter()
                    .any(|id| squash(rest).starts_with(&squash(&id["ultimate".len()..]))) =>
        {
            rest
        }
        _ => term,
    };
    let name = term.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ');
    let level = term[name.len()..].trim();
    let wanted = squash(name);
    let renamed = RENAMED_ENCHANTMENTS
        .iter()
        .map(|(id, _)| *id)
        .chain(["ultimate_bobbin_time"])
        .find(|id| {
            squash(id) == wanted
                || id
                    .strip_prefix("ultimate_")
                    .is_some_and(|s| squash(s) == wanted)
        });
    match renamed {
        Some(id) => format!("{} {level}", enchant_name(id))
            .trim_end()
            .to_string(),
        None => term.replace('_', " "),
    }
}

/// An item name without star glyphs and the star note, for answers that print the star count.
pub fn without_stars(name: &str) -> String {
    let name = match name.split_once(" (stars ") {
        Some((head, rest)) => format!("{head}{}", rest.split_once(')').map_or("", |r| r.1)),
        None => name.to_string(),
    };
    name.replace(STAR_GLYPHS, "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// How an item's stat block starts the line of its gemstone slots.
pub const GEM_LINE: &str = "Gemstones:";

/// Last characters of an item uuid, enough to tell one player's items apart.
const REF_LENGTH: usize = 8;

impl Item {
    /// `[Fine Jasper] [empty]`, one per gemstone slot; `None` for an item without slots. The lore
    /// counts the slots, but shows their stones only as icons, which the cleanup removes.
    pub fn gem_slots(&self) -> Option<String> {
        let shown = self
            .lore
            .iter()
            .find_map(|line| line.trim().strip_prefix(GEM_LINE))
            .map_or(0, |slots| slots.matches('[').count());
        let empty = shown.saturating_sub(self.gems.len());
        let slots: Vec<String> = self
            .gems
            .iter()
            .map(String::as_str)
            .chain(std::iter::repeat_n("empty", empty))
            .map(|gem| format!("[{gem}]"))
            .collect();
        (!slots.is_empty()).then(|| slots.join(" "))
    }

    /// Short handle of this exact item, written `#1a2b3c4d`.
    pub fn short_ref(&self) -> Option<&str> {
        let uuid = self.uuid.as_deref()?;
        uuid.get(uuid.len().checked_sub(REF_LENGTH)?..)
    }
}

/// The floors a dungeon `item_tier` stands for. Tiers 4 to 7 are shared by both modes.
pub fn floor_name(tier: u32) -> String {
    match tier {
        0 => "Entrance".to_string(),
        1..=3 => format!("F{tier}"),
        4..=7 => format!("F{tier}/M{}", tier - 3),
        8..=10 => format!("M{}", tier - 3),
        _ => format!("tier {tier}"),
    }
}

/// The `item_tier` of a floor written `F7`, `M7` or `E`.
pub fn floor_tier(floor: &str) -> Option<u32> {
    let floor = floor.trim().to_ascii_uppercase();
    if floor == "E" || floor == "ENTRANCE" {
        return Some(0);
    }
    let number: u32 = floor
        .get(1..)?
        .parse()
        .ok()
        .filter(|n| (1..=7).contains(n))?;
    match floor.get(..1)? {
        "F" => Some(number),
        "M" => Some(number + 3),
        _ => None,
    }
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
    Ok(slots
        .iter()
        .enumerate()
        .filter_map(|(slot, tag)| item(tag).map(|item| Item { slot, ..item }))
        .collect())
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
    let stars = positive("upgrade_level").max(positive("dungeon_item_level"));
    // Master stars have their own numbers; other stars past the fifth show as color alone.
    if stars > GLYPH_STARS && !name.contains(&STAR_GLYPHS[1..]) {
        name.push_str(&format!(" (stars {stars})"));
    }
    Some(Item {
        id,
        name,
        count: child(slot, "Count").and_then(int).unwrap_or(1).max(0) as u32,
        rarity: lore.last().map(|l| rarity(l)).unwrap_or_default(),
        recombobulated: positive("rarity_upgrades") > 0,
        reforge: attr("modifier").and_then(text).map(|m| reforge_name(&m)),
        upgrades: upgrades(extra),
        gems: match attr("gems") {
            Some(Nbt::Compound(gems)) => gemstones(gems),
            _ => Vec::new(),
        },
        pet_type: pet_field("type"),
        held_item: pet_field("heldItem"),
        stars,
        enchantments,
        lore,
        uuid: attr("uuid").and_then(text),
        quality: attr("baseStatBoostPercentage").map(|_| positive("baseStatBoostPercentage")),
        floor_tier: attr("item_tier").map(|_| positive("item_tier")),
        potato_books: positive("hot_potato_count"),
        slot: 0,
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
    found
}

/// `Fine Jasper`, one per filled slot. A slot is `JASPER_0`, or a universal one such as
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
            Some(format!("{} {}", title(&quality), title(&stone)))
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
    fn names_enchantments_as_the_game_does() {
        assert_eq!(enchant_name("ultimate_reiterate"), "Duplex");
        assert_eq!(enchant_name("ultimate_combo"), "Combo");
        assert_eq!(enchant_name("ultimate_wise"), "Ultimate Wise");
        assert_eq!(enchant_name("looting_new"), "Looting");
        assert_eq!(enchant_name("sharpness"), "Sharpness");
        assert_eq!(game_term("ultimate reiterate 5"), "Duplex 5");
        assert_eq!(game_term("reiterate"), "Duplex");
        assert_eq!(game_term("looting new 6"), "Looting 6");
        assert_eq!(game_term("protection 5"), "protection 5");
        assert_eq!(game_term("ultimate combo 5"), "combo 5");
        assert_eq!(game_term("Ultimate_Soul_Eater"), "Soul Eater");
        assert_eq!(game_term("ultimate wise 5"), "ultimate wise 5");
    }

    #[test]
    fn strips_star_marks_but_keeps_other_notes() {
        assert_eq!(
            without_stars("Hellfire Rod ✪✪✪✪✪ (stars 8)"),
            "Hellfire Rod"
        );
        assert_eq!(
            without_stars("Hyperion ✪✪✪✪✪➌ (fragged)"),
            "Hyperion (fragged)"
        );
    }

    #[test]
    fn lists_gemstone_slots_with_their_stones() {
        let gems = HashMap::from([
            ("JASPER_0".to_string(), Nbt::String("FINE".into())),
            (
                "COMBAT_0".to_string(),
                compound([("quality", Nbt::String("PERFECT".into()))]),
            ),
            ("COMBAT_0_gem".to_string(), Nbt::String("RUBY".into())),
        ]);
        let item = Item {
            gems: gemstones(&gems),
            lore: vec!["Gemstones: [] [] []".into()],
            ..Default::default()
        };
        assert_eq!(
            item.gem_slots().as_deref(),
            Some("[Perfect Ruby] [Fine Jasper] [empty]")
        );
        assert_eq!(Item::default().gem_slots(), None);
    }

    #[test]
    fn maps_dungeon_floors_to_item_tiers() {
        assert_eq!(floor_tier("m7"), Some(10));
        assert_eq!(floor_tier("F7"), Some(7));
        assert_eq!(floor_tier("M1"), Some(4));
        assert_eq!(floor_tier("E"), Some(0));
        assert_eq!(floor_tier("M8"), None);
        assert_eq!(floor_tier("é"), None);
        assert_eq!(floor_name(10), "M7");
        assert_eq!(floor_name(7), "F7/M4");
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
        assert_eq!(item.slot, 1);
    }
}
