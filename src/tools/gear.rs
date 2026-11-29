//! Equipped armor and equipment, weapons in storage and wardrobe loadouts.

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{
    App,
    args::{SectionArgs, limit},
    format::{finish, title},
    inventory::{Item, decode_container},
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
const ENCHANTMENTS_SHOWN: usize = 3;

pub async fn run(app: &App, args: &SectionArgs) -> Result<String> {
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let member = profile.member();
    let query = args
        .query
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let mut lines = vec![profile.header()];
    match args.section.as_deref().map(str::to_lowercase).as_deref() {
        None => {
            let armor = decode_container(&member["inventory"]["inv_armor"])?;
            let equipment = decode_container(&member["inventory"]["equipment_contents"])?;
            if armor.is_none() && equipment.is_none() {
                bail!("inventory API is disabled for this profile, gear is unavailable");
            }
            lines.push("Armor:".into());
            push_items(&mut lines, armor.unwrap_or_default().iter());
            lines.push("Equipment:".into());
            push_items(&mut lines, equipment.unwrap_or_default().iter());
        }
        Some("armor") => {
            let armor = present(
                decode_container(&member["inventory"]["inv_armor"])?,
                "armor",
            )?;
            push_items(&mut lines, armor.iter().filter(|i| matches(i, &query)));
        }
        Some("equipment") => {
            let equipment = present(
                decode_container(&member["inventory"]["equipment_contents"])?,
                "equipment",
            )?;
            push_items(&mut lines, equipment.iter().filter(|i| matches(i, &query)));
        }
        Some("weapons") => weapons(member, args, &query, &mut lines)?,
        Some("wardrobe") => wardrobe(member, &query, &mut lines)?,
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

fn matches(item: &Item, query: &str) -> bool {
    query.is_empty() || item.name.to_lowercase().contains(query)
}

fn push_items<'a>(lines: &mut Vec<String>, items: impl Iterator<Item = &'a Item>) {
    let mut any = false;
    for item in items {
        any = true;
        lines.push(format!("- {}", describe(item)));
    }
    if !any {
        lines.push("- none".into());
    }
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
    let mut parts = vec![name_of(item).to_string()];
    if !item.rarity.is_empty() {
        parts.push(format!("[{}]", item.rarity));
    }
    if item.stars > 0 {
        parts.push(format!("stars {}", item.stars));
    }
    if let Some(reforge) = &item.reforge {
        parts.push(format!("reforge {}", title(reforge)));
    }
    if !item.enchantments.is_empty() {
        let shown: Vec<String> = item
            .enchantments
            .iter()
            .take(ENCHANTMENTS_SHOWN)
            .map(|(id, level)| format!("{} {level}", title(id)))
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

/// Weapons from inventory, ender chest and backpacks, best rarity first.
fn weapons(member: &Value, args: &SectionArgs, query: &str, lines: &mut Vec<String>) -> Result<()> {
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
        let mut keys: Vec<&String> = backpacks.keys().collect();
        keys.sort_by_key(|k| k.parse::<u32>().unwrap_or(u32::MAX));
        for key in keys {
            sources.push((
                format!("backpack {key}"),
                decode_container(&backpacks[key])?,
            ));
        }
    }
    if sources.iter().all(|(_, items)| items.is_none()) {
        bail!("inventory API is disabled for this profile, storage is unavailable");
    }

    let mut found: Vec<(&str, &Item)> = Vec::new();
    for (location, items) in &sources {
        for item in items.iter().flatten() {
            let is_weapon = item
                .lore
                .last()
                .is_some_and(|line| WEAPON_WORDS.iter().any(|word| line.contains(word)));
            if is_weapon && matches(item, query) {
                found.push((location.as_str(), item));
            }
        }
    }
    found.sort_by_key(|(_, item)| std::cmp::Reverse(rarity_rank(&item.rarity)));

    lines.push(format!("{} weapon(s) in storage", found.len()));
    for (location, item) in found.iter().skip(args.offset).take(limit(args.limit, 10)) {
        lines.push(format!("- {} ({location})", describe(item)));
    }
    Ok(())
}

/// One line per wardrobe slot (loadout), with its armor set and equipment set.
fn wardrobe(member: &Value, query: &str, lines: &mut Vec<String>) -> Result<()> {
    let loadout = &member["loadout"];
    let Some(slots) = loadout["loadouts"].as_object() else {
        bail!("wardrobe data is not available for this profile");
    };
    let equipped = member["inventory"]["wardrobe_equipped_slot"].as_u64();
    let mut keys: Vec<&String> = slots.keys().collect();
    keys.sort_by_key(|k| k.parse::<u64>().unwrap_or(u64::MAX));

    let mut shown = Vec::new();
    for key in keys {
        let slot = &slots[key];
        let marker = if key.parse::<u64>().ok() == equipped {
            " (equipped)"
        } else {
            ""
        };
        let name = slot["name"].as_str().unwrap_or(key);
        let mut armor = Vec::new();
        if let Some(set) = slot["armor_set_id"].as_u64() {
            for piece in ARMOR_PIECES {
                let item = first_item(&loadout["armor"][set.to_string()][piece])?;
                let shown = item.map_or_else(|| "-".to_string(), |i| short(&i));
                armor.push(format!("{} {shown}", piece.to_lowercase()));
            }
        }
        let mut equipment = Vec::new();
        if let Some(set) = slot["equipment_set_id"].as_u64() {
            if let Some(pieces) = loadout["equipment"][set.to_string()].as_object() {
                for (slot_name, value) in pieces {
                    if slot_name.starts_with("EQUIPMENT_SLOT_") {
                        if let Some(item) = first_item(value)? {
                            equipment.push(short(&item));
                        }
                    }
                }
            }
        }
        let line = if armor.is_empty() && equipment.is_empty() {
            format!("{name}{marker}: empty")
        } else {
            let list = |parts: Vec<String>| {
                if parts.is_empty() {
                    "none".to_string()
                } else {
                    parts.join(", ")
                }
            };
            format!(
                "{name}{marker}: armor {}; equipment {}",
                list(armor),
                list(equipment)
            )
        };
        if query.is_empty() || line.to_lowercase().contains(query) {
            shown.push(line);
        }
    }
    lines.push(format!("{} wardrobe slot(s)", shown.len()));
    lines.extend(shown.into_iter().map(|line| format!("- {line}")));
    Ok(())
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
            reforge: Some("heroic".into()),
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
            "Heroic Hyperion ✪✪ | [LEGENDARY] | stars 2 | reforge Heroic | Sharpness 7, Ultimate Wise 5, Growth 4 (+1)"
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
    fn wardrobe_lists_each_slot_on_one_line() {
        let member = json!({
            "inventory": {"wardrobe_equipped_slot": 2},
            "loadout": {
                "loadouts": {
                    "1": {"name": "Loadout 1"},
                    "2": {"name": "Loadout 2", "armor_set_id": 1}
                },
                "armor": {"1": {"HELMET": {"type": 0}}}
            }
        });
        let mut lines = Vec::new();
        wardrobe(&member, "", &mut lines).unwrap();
        assert_eq!(lines[0], "2 wardrobe slot(s)");
        assert_eq!(lines[1], "- Loadout 1: empty");
        assert_eq!(
            lines[2],
            "- Loadout 2 (equipped): armor helmet -, chestplate -, leggings -, boots -; equipment none"
        );
    }
}
