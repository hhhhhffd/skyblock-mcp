//! Stored items grouped by name across containers, and sack counts.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{
    App,
    args::{SectionArgs, limit},
    format::{finish, matches, num, paged, title},
    inventory::{
        Item, backpack_label, decode_container, decode_tool, enchant_name, game_term, starred,
    },
    profile::Profile,
    tools::item::names,
};

const GROUPS: [&str; 12] = [
    "inventory",
    "enderchest",
    "backpacks",
    "vault",
    "sacks",
    "potions",
    "fishing",
    "quiver",
    "worn",
    "wardrobe",
    "accessories",
    "other",
];
const DEFAULT_LIMIT: usize = 15;
const LOCATIONS_SHOWN: usize = 4;

pub async fn run(app: &App, args: &SectionArgs) -> Result<String> {
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let items = app.hypixel.items(args.force).await?;
    let storage =
        Storage::read(profile.member(), &names(&items)).with_context(|| profile.header())?;
    let query = args.query();
    let mut lines = vec![profile.header()];
    if profile.member()["inventory"]["inv_contents"].is_null() {
        lines.push(
            "note: inventory API is disabled, most items are hidden: missing here does not mean not owned"
                .into(),
        );
    }
    match args.section() {
        Some(section) => {
            let (scope, containers) = storage.section(&section)?;
            if containers.iter().all(|c| c.entries.is_none()) {
                lines.push(format!(
                    "{scope} is not available (inventory API disabled or never opened)"
                ));
            } else {
                let entries = entries_of(containers.into_iter());
                list(&mut lines, entries, &format!("in {scope}"), query, args);
            }
        }
        None if query.is_none() => {
            args.reject("the inventory summary", &["limit", "offset"])?;
            lines.extend(summary(&storage));
        }
        None => {
            // Before the list, so that the size limit cannot cut it.
            let unavailable: Vec<&str> = storage
                .containers
                .iter()
                .filter(|c| c.entries.is_none())
                .map(|c| c.label.as_str())
                .collect();
            if !unavailable.is_empty() {
                lines.push(format!(
                    "not searched (unavailable): {}",
                    unavailable.join(", ")
                ));
            }
            let entries = entries_of(storage.containers.iter());
            list(&mut lines, entries, "in all storage", query, args);
        }
    }
    Ok(finish(lines))
}

/// One storage location: a single container, or the sack counts.
struct Container {
    group: &'static str,
    label: String,
    /// `None` when the container is absent (never used, or the inventory API is disabled).
    entries: Option<Vec<Entry>>,
}

#[derive(Clone)]
struct Entry {
    location: String,
    id: String,
    name: String,
    count: u64,
    /// Short ref of a single item with a uuid, see `gear`.
    reference: Option<String>,
}

struct Storage {
    containers: Vec<Container>,
}

impl Storage {
    /// The containers of a section: a group, or one backpack such as `backpack 8`.
    fn section(&self, section: &str) -> Result<(String, Vec<&Container>)> {
        let wanted = match section {
            "storage" | "backpack" => "backpacks",
            "personal_vault" => "vault",
            "ender chest" | "ender_chest" => "enderchest",
            other => other,
        };
        if let Some(group) = GROUPS.iter().copied().find(|g| *g == wanted) {
            let containers = self.containers.iter().filter(|c| c.group == group);
            return Ok((group.to_string(), containers.collect()));
        }
        let one: Vec<&Container> = self
            .containers
            .iter()
            .filter(|c| c.group == "backpacks" && c.label == wanted)
            .collect();
        let numbered = wanted
            .strip_prefix("backpack ")
            .is_some_and(|number| number.parse::<u32>().is_ok());
        if one.is_empty() && numbered {
            let backpacks: Vec<&Container> = self
                .containers
                .iter()
                .filter(|c| c.group == "backpacks")
                .collect();
            // Without the inventory API there is no list of backpacks to check against.
            if backpacks.iter().all(|c| c.entries.is_none()) {
                return Ok((wanted.to_string(), backpacks));
            }
            let labels: Vec<&str> = backpacks.iter().map(|c| c.label.as_str()).collect();
            bail!("no {wanted} on this profile, it has: {}", labels.join(", "));
        }
        if one.is_empty() {
            bail!(
                "unknown inventory section '{section}', use one of: {}, or one backpack as 'backpack 3'",
                GROUPS.join(", ")
            );
        }
        Ok((wanted.to_string(), one))
    }

    fn read(member: &Value, names: &HashMap<&str, String>) -> Result<Self> {
        let inventory = &member["inventory"];
        let bags = &inventory["bag_contents"];
        let mut containers = Vec::new();
        let single = [
            ("inventory", "inventory", &inventory["inv_contents"]),
            (
                "enderchest",
                "ender chest",
                &inventory["ender_chest_contents"],
            ),
            ("vault", "vault", &inventory["personal_vault_contents"]),
            ("potions", "potion bag", &bags["potion_bag"]),
            ("quiver", "quiver", &bags["quiver"]),
            ("fishing", "fishing bag", &bags["fishing_bag"]),
        ];
        for (group, label, value) in single {
            containers.push(Container {
                group,
                label: label.to_string(),
                entries: decode_entries(label, value)?,
            });
        }
        match inventory["backpack_contents"].as_object() {
            Some(backpacks) => {
                let mut keys: Vec<&String> = backpacks.keys().collect();
                keys.sort_by_key(|k| k.parse::<u32>().unwrap_or(u32::MAX));
                for key in keys {
                    let label = backpack_label(key);
                    containers.push(Container {
                        group: "backpacks",
                        entries: decode_entries(&label, &backpacks[key])?,
                        label,
                    });
                }
            }
            None => containers.push(Container {
                group: "backpacks",
                label: "backpacks".into(),
                entries: None,
            }),
        }
        let extra = [
            ("worn", "worn armor", &inventory["inv_armor"]),
            ("worn", "worn equipment", &inventory["equipment_contents"]),
            ("accessories", "accessory bag", &bags["talisman_bag"]),
            ("other", "sack of sacks", &bags["sacks_bag"]),
        ];
        for (group, label, value) in extra {
            containers.push(Container {
                group,
                label: label.to_string(),
                entries: decode_entries(label, value)?,
            });
        }
        // Saved sets (`loadout`) and the less common storages: any nested `{data}` container.
        for (group, label, value) in [
            ("wardrobe", "wardrobe", &member["loadout"]),
            ("other", "rift", &member["rift"]["inventory"]),
            ("other", "shared", &member["shared_inventory"]),
        ] {
            containers.push(Container {
                group,
                label: label.to_string(),
                entries: nested_entries(label, value)?,
            });
        }
        for (label, value) in [
            ("hunting toolkit", &member["foraging"]["hunting_toolkit"]),
            (
                "farming toolkit",
                &member["garden_player_data"]["farming_toolkit"],
            ),
        ] {
            containers.push(Container {
                group: "other",
                label: label.to_string(),
                entries: toolkit_entries(label, value, names)?,
            });
        }
        containers.push(Container {
            group: "sacks",
            label: "sacks".into(),
            entries: sack_entries(&inventory["sacks_counts"], names),
        });
        if containers.iter().all(|c| c.entries.is_none()) {
            bail!("inventory API is disabled for this profile, stored items are unavailable");
        }
        Ok(Self { containers })
    }
}

/// Whether any stored container of the member holds an item with this SkyBlock id.
pub fn holds(member: &Value, names: &HashMap<&str, String>, id: &str) -> Result<bool> {
    let storage = Storage::read(member, names)?;
    Ok(storage
        .containers
        .iter()
        .flat_map(|container| container.entries.iter().flatten())
        .any(|entry| entry.id == id))
}

fn decode_entries(location: &str, container: &Value) -> Result<Option<Vec<Entry>>> {
    Ok(decode_container(container)?.map(|items| {
        items
            .into_iter()
            .map(|item| Entry {
                location: location.to_string(),
                name: display_name(&item),
                reference: item.short_ref().map(str::to_string),
                id: item.id,
                count: u64::from(item.count),
            })
            .collect()
    }))
}

/// Items of every `{ "data": ... }` container anywhere below `value`.
fn nested_entries(location: &str, value: &Value) -> Result<Option<Vec<Entry>>> {
    if value["data"].is_string() {
        return decode_entries(location, value);
    }
    let mut all: Option<Vec<Entry>> = None;
    for child in value.as_object().into_iter().flatten().map(|(_, v)| v) {
        if let Some(entries) = nested_entries(location, child)? {
            all.get_or_insert_default().extend(entries);
        }
    }
    Ok(all)
}

/// Items kept in a toolkit: `{ TOOL_TYPE: [ {data} per slot ], IN_USE: { TOOL_TYPE: {slot: bool} } }`.
/// A tool in use also lies in the inventory, so it is not counted here.
fn toolkit_entries(
    location: &str,
    toolkit: &Value,
    names: &HashMap<&str, String>,
) -> Result<Option<Vec<Entry>>> {
    let Some(types) = toolkit.as_object() else {
        return Ok(None);
    };
    let mut entries = Vec::new();
    for (kind, slots) in types {
        for (slot, container) in slots.as_array().into_iter().flatten().enumerate() {
            if toolkit["IN_USE"][kind][slot.to_string()] == true {
                continue;
            }
            let Some(data) = container["data"].as_str() else {
                continue;
            };
            // One odd slot must not hide the rest of the storage.
            let item = match decode_tool(data) {
                Ok(item) => item,
                Err(error) => {
                    tracing::warn!(
                        error = format!("{error:#}"),
                        location,
                        "toolkit slot skipped"
                    );
                    continue;
                }
            };
            entries.push(Entry {
                location: location.to_string(),
                name: names
                    .get(item.id.as_str())
                    .cloned()
                    .unwrap_or_else(|| title(&item.id)),
                reference: None,
                id: item.id,
                count: 1,
            });
        }
    }
    Ok(Some(entries))
}

/// Sack counts keyed by item id; sacks holding none are skipped.
fn sack_entries(counts: &Value, names: &HashMap<&str, String>) -> Option<Vec<Entry>> {
    let counts = counts.as_object()?;
    Some(
        counts
            .iter()
            .filter_map(|(id, count)| {
                let count = count.as_u64().filter(|&c| c > 0)?;
                Some(Entry {
                    location: "sacks".into(),
                    name: names.get(id.as_str()).cloned().unwrap_or_else(|| title(id)),
                    reference: None,
                    id: id.clone(),
                    count,
                })
            })
            .collect(),
    )
}

fn display_name(item: &Item) -> String {
    let name = item.name.trim();
    if item.id == "ENCHANTED_BOOK" && !item.enchantments.is_empty() {
        // All books share one name: the enchantments tell them apart.
        let enchantments: Vec<String> = item
            .enchantments
            .iter()
            .map(|(id, level)| format!("{} {level}", enchant_name(id)))
            .collect();
        format!("{name} ({})", enchantments.join(", "))
    } else if name.is_empty() {
        item.id.clone()
    } else {
        starred(name, item.stars)
    }
}

fn entries_of<'a>(containers: impl Iterator<Item = &'a Container>) -> Vec<Entry> {
    containers
        .flat_map(|c| c.entries.iter().flatten().cloned())
        .collect()
}

/// Per-container counts, used when no section and no query is given.
fn summary(storage: &Storage) -> Vec<String> {
    storage
        .containers
        .iter()
        .map(|c| match &c.entries {
            Some(entries) => {
                let items: u64 = entries.iter().map(|e| e.count).sum();
                let unit = if c.group == "sacks" {
                    "types"
                } else {
                    "stacks"
                };
                format!(
                    "{}: {} {unit}, {} items",
                    c.label,
                    entries.len(),
                    num(items as f64)
                )
            }
            None => format!("{}: not available", c.label),
        })
        .collect()
}

/// Identical items (same id and name) merged, with the total and where they are.
struct Stack {
    id: String,
    name: String,
    total: u64,
    /// Ref of the item when the stack is one item with a uuid.
    reference: Option<String>,
    /// Location label and count there, in first-seen order.
    locations: Vec<(String, u64)>,
}

fn aggregate(entries: Vec<Entry>) -> Vec<Stack> {
    let mut stacks: BTreeMap<(String, String), Stack> = BTreeMap::new();
    for entry in entries {
        let stack = stacks
            .entry((entry.id.clone(), entry.name.clone()))
            .or_insert_with(|| Stack {
                id: entry.id.clone(),
                name: entry.name.clone(),
                total: 0,
                reference: entry.reference.clone(),
                locations: Vec::new(),
            });
        stack.total += entry.count;
        match stack
            .locations
            .iter()
            .position(|(l, _)| *l == entry.location)
        {
            Some(i) => stack.locations[i].1 += entry.count,
            None => stack.locations.push((entry.location, entry.count)),
        }
    }
    let mut stacks: Vec<Stack> = stacks.into_values().collect();
    stacks.sort_by(|a, b| b.total.cmp(&a.total).then_with(|| a.name.cmp(&b.name)));
    stacks
}

fn list(
    lines: &mut Vec<String>,
    entries: Vec<Entry>,
    scope: &str,
    query: Option<&str>,
    args: &SectionArgs,
) {
    let stacks: Vec<Stack> = aggregate(entries)
        .into_iter()
        .filter(|s| {
            query.is_none_or(|q| {
                // Books are named by their enchantments, which the query may give by id.
                matches(&s.name, q) || matches(&s.id, q) || matches(&s.name, &game_term(q))
            })
        })
        .collect();
    let filter = query.map_or_else(String::new, |q| format!(" matching '{q}'"));
    lines.push(format!("{} item type(s) {scope}{filter}", stacks.len()));
    // Someone searching for an item wants every place it is in.
    let shown = if query.is_some() {
        usize::MAX
    } else {
        LOCATIONS_SHOWN
    };
    let rows: Vec<String> = stacks
        .iter()
        .map(|stack| {
            let mut row = format!("- {}", stack_line(stack, shown));
            // Only a single item has a ref that `gear` can use.
            if let Some(reference) = stack
                .reference
                .as_deref()
                .filter(|_| stack.total == 1 && query.is_some())
            {
                row.push_str(&format!(" #{reference}"));
            }
            row
        })
        .collect();
    paged(lines, &rows, args.offset, limit(args.limit, DEFAULT_LIMIT));
}

fn stack_line(stack: &Stack, shown: usize) -> String {
    let mut locations: Vec<String> = stack
        .locations
        .iter()
        .take(shown)
        .map(|(label, count)| format!("{label} ({})", num(*count as f64)))
        .collect();
    let hidden = stack.locations.len().saturating_sub(shown);
    if hidden > 0 {
        locations.push(format!("+{hidden} more"));
    }
    format!(
        "{} [{}] x{}: {}",
        stack.name,
        stack.id,
        num(stack.total as f64),
        locations.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(location: &str, id: &str, name: &str, count: u64) -> Entry {
        Entry {
            location: location.into(),
            id: id.into(),
            name: name.into(),
            count,
            reference: None,
        }
    }

    #[test]
    fn merges_identical_items_across_locations() {
        let bottle = "GRAND_EXP_BOTTLE";
        let stacks = aggregate(vec![
            entry("backpack 10", bottle, "Grand Exp Bottle", 64),
            entry("backpack 10", bottle, "Grand Exp Bottle", 64),
            entry("ender chest", bottle, "Grand Exp Bottle", 1),
            entry("inventory", "OTHER", "Other", 2),
            entry("ender chest", bottle, "Grand Exp Bottle (2)", 1),
        ]);

        assert_eq!(stacks.len(), 3);
        assert_eq!(
            stack_line(&stacks[0], LOCATIONS_SHOWN),
            "Grand Exp Bottle [GRAND_EXP_BOTTLE] x129: backpack 10 (128), ender chest (1)"
        );
        assert_eq!(stacks[1].name, "Other");
    }

    #[test]
    fn tells_a_missing_backpack_from_an_unknown_section() {
        let storage = |entries| Storage {
            containers: vec![Container {
                group: "backpacks",
                label: "backpack 3".into(),
                entries,
            }],
        };
        let error =
            |storage: &Storage, section| storage.section(section).err().unwrap().to_string();
        let owned = storage(Some(Vec::new()));
        assert!(owned.section("backpack 3").is_ok());
        assert_eq!(
            error(&owned, "backpack 99"),
            "no backpack 99 on this profile, it has: backpack 3"
        );
        assert!(error(&owned, "pocket").starts_with("unknown inventory section"));
        assert!(storage(None).section("backpack 99").is_ok());
    }

    #[test]
    fn skips_empty_sacks() {
        let names = HashMap::from([("ENCHANTED_MELON", "Enchanted Melon Slice".to_string())]);
        let entries = sack_entries(&json!({"ENCHANTED_MELON": 5, "BONE": 0}), &names).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "Enchanted Melon Slice");
        assert_eq!(entries[0].count, 5);
    }
}
