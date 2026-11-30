//! Gear: worn armor and equipment with upgrades and stat totals, weapons and other armor in
//! storage, wardrobe loadouts, and single items found by their `#ref`.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet},
};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{
    App,
    args::{GearArgs, limit},
    format::{finish, finish_up_to, matches, paged, paged_up_to, title, trim},
    inventory::{
        GEM_LINE, Item, backpack_label, decode_container, enchant_name, floor_name, floor_tier,
        without_stars,
    },
    profile::Profile,
    tools::{item::names, pets},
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
/// A filter matching at most this many items shows everything applied to them.
const DETAILED_MATCHES: usize = 3;
const DEFAULT_LIST_LIMIT: usize = 10;
const DEFAULT_WARDROBE_LIMIT: usize = 20;
const POTATO_BOOKS_MAX: u32 = 15;
const MAX_QUALITY: u32 = 50;
/// Size of the gear overview and wardrobe, larger than the other tools' answers.
const OVERVIEW_BYTES: usize = 10 * 1024;
/// Room kept in the overview for the list of other armor, after the worn gear and weapons.
const OTHER_ARMOR_BYTES: usize = 2048;

pub async fn run(app: &App, args: &GearArgs) -> Result<String> {
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let member = profile.member();
    let section = args.section();
    let filter = Filter::from_args(args)?;
    let lists = matches!(section.as_deref(), Some("weapons" | "wardrobe"))
        || (section.is_none() && filter.active());
    if !lists && (args.limit.is_some() || args.offset > 0) {
        let shown = section.as_deref().unwrap_or("the overview");
        bail!(
            "limit and offset work with section weapons or wardrobe, or with a query, quality or floor, not with {shown}"
        );
    }
    let overview = section.is_none() && !filter.active();
    let mut lines = vec![profile.header()];
    match section.as_deref() {
        None if overview => overview_lines(app, &profile, args.force, &mut lines).await?,
        None => listing(member, args, &filter, &mut lines)?,
        Some("armor") => {
            let armor = present_worn("worn armor", &member["inventory"]["inv_armor"], "armor")?;
            push_worn(&mut lines, &armor, &filter);
        }
        Some("equipment") => {
            let equipment = present_worn(
                "worn equipment",
                &member["inventory"]["equipment_contents"],
                "equipment",
            )?;
            push_worn(&mut lines, &equipment, &filter);
        }
        Some("weapons") => weapons(member, args, &filter, &mut lines)?,
        Some("wardrobe") => {
            if filter.quality.is_some() || filter.floor.is_some() {
                bail!("wardrobe does not take quality or floor, use them without section");
            }
            wardrobe(member, args, filter.query, &mut lines)?;
        }
        Some(other) => {
            bail!("unknown gear section '{other}', use one of: armor, equipment, weapons, wardrobe")
        }
    }
    Ok(if overview || section.as_deref() == Some("wardrobe") {
        finish_up_to(lines, OVERVIEW_BYTES)
    } else {
        finish(lines)
    })
}

/// The filters of a gear query: a name or `#ref`, a minimum quality and a dungeon floor.
struct Filter<'a> {
    query: Option<&'a str>,
    quality: Option<u32>,
    floor: Option<u32>,
}

impl<'a> Filter<'a> {
    fn from_args(args: &'a GearArgs) -> Result<Self> {
        let floor =
            match args
                .floor
                .as_deref()
                .map(str::trim)
                .filter(|f| !f.is_empty())
            {
                Some(text) => Some(floor_tier(text).with_context(|| {
                    format!("unknown floor '{text}', use F1 to F7, M1 to M7 or E")
                })?),
                None => None,
            };
        if args.quality.is_some_and(|q| q > MAX_QUALITY) {
            bail!("quality is 0 to {MAX_QUALITY}");
        }
        Ok(Self {
            query: args.query(),
            quality: args.quality,
            floor,
        })
    }

    fn active(&self) -> bool {
        self.query.is_some() || self.quality.is_some() || self.floor.is_some()
    }

    /// A `#ref` query names one item, which is shown in full.
    fn exact(&self) -> bool {
        self.query.is_some_and(|q| q.starts_with('#'))
    }

    fn accepts(&self, item: &Item) -> bool {
        self.query.is_none_or(|q| matches_item(item, q))
            && self
                .quality
                .is_none_or(|min| item.quality.is_some_and(|q| q >= min))
            && self.floor.is_none_or(|tier| item.floor_tier == Some(tier))
    }
}

/// `#ref` matches the item's short ref; any other query matches its name or id.
fn matches_item(item: &Item, query: &str) -> bool {
    match query.strip_prefix('#') {
        Some(reference) => item
            .short_ref()
            .is_some_and(|short| short.eq_ignore_ascii_case(reference.trim())),
        None => matches(&item.name, query) || matches(&item.id, query),
    }
}

/// An item with the place it was found in: a container and its slot, or a saved set.
struct Placed {
    place: String,
    /// Slot in the container, from 0.
    slot: Option<usize>,
    item: Item,
}

impl Placed {
    fn located(&self) -> String {
        match self.slot {
            Some(slot) => format!("{} slot {}", self.place, slot + 1),
            None => self.place.clone(),
        }
    }
}

fn in_container(place: &str, container: &Value) -> Result<Option<Vec<Placed>>> {
    Ok(decode_container(container)?.map(|items| {
        items
            .into_iter()
            .map(|item| Placed {
                place: place.to_string(),
                slot: Some(item.slot),
                item,
            })
            .collect()
    }))
}

fn present_worn(place: &str, container: &Value, what: &str) -> Result<Vec<Placed>> {
    in_container(place, container)?.with_context(|| {
        format!("{what} is not available (inventory API disabled or never opened)")
    })
}

/// Worn gear rows, each with its upgrades. Filtered rows are shown in full when few match.
fn push_worn(lines: &mut Vec<String>, items: &[Placed], filter: &Filter) {
    let found: Vec<&Placed> = items.iter().filter(|p| filter.accepts(&p.item)).collect();
    let detailed = filter.active() && found.len() <= DETAILED_MATCHES;
    let rows = placed_rows(&found, detailed, filter.exact(), true);
    if rows.is_empty() {
        lines.push("- none".into());
    } else {
        lines.extend(rows);
    }
}

/// Every worn piece in full, followed by the total of its stats.
fn worn_detail(lines: &mut Vec<String>, heading: &str, items: Option<&[Placed]>) {
    let Some(items) = items else {
        lines.push(format!(
            "{heading}: not available (inventory API disabled or never opened)"
        ));
        return;
    };
    lines.push(format!("{heading}:"));
    let found: Vec<&Placed> = items.iter().collect();
    let rows = placed_rows(&found, true, false, false);
    if rows.is_empty() {
        lines.push("- none".into());
    } else {
        lines.extend(rows);
    }
    let refs: Vec<&Item> = items.iter().map(|p| &p.item).collect();
    lines.push(format!("  {}", total_text(&refs)));
}

/// Every container of the storage, with its place: the inventory, the ender chest, the vault, the
/// bags and the backpacks.
fn containers(member: &Value) -> Vec<(String, &Value)> {
    let inventory = &member["inventory"];
    let bags = &inventory["bag_contents"];
    let mut sources = vec![
        ("inventory".to_string(), &inventory["inv_contents"]),
        (
            "ender chest".to_string(),
            &inventory["ender_chest_contents"],
        ),
        (
            "personal vault".to_string(),
            &inventory["personal_vault_contents"],
        ),
        ("accessory bag".to_string(), &bags["talisman_bag"]),
        ("potion bag".to_string(), &bags["potion_bag"]),
        ("quiver".to_string(), &bags["quiver"]),
        ("fishing bag".to_string(), &bags["fishing_bag"]),
    ];
    if let Some(backpacks) = inventory["backpack_contents"].as_object() {
        let mut keys: Vec<&String> = backpacks.keys().collect();
        keys.sort_by_key(|k| k.parse::<u32>().unwrap_or(u32::MAX));
        for key in keys {
            sources.push((backpack_label(key), &backpacks[key]));
        }
    }
    sources
}

/// Stored items: every container of the storage, bags included, so that their `#ref`s resolve.
/// Weapons are picked by their lore, so fishing items stay out of the weapon list.
fn storage(member: &Value) -> Result<Option<Vec<Placed>>> {
    let mut items: Option<Vec<Placed>> = None;
    for (place, container) in containers(member) {
        if let Some(found) = in_container(&place, container)? {
            items.get_or_insert_with(Vec::new).extend(found);
        }
    }
    Ok(items)
}

/// Pieces of the saved armor and equipment sets that are not worn.
fn saved_pieces(member: &Value) -> Result<Vec<Placed>> {
    let mut found = Vec::new();
    for (kind, slots) in [
        ("armor", &ARMOR_PIECES[..]),
        ("equipment", &EQUIPMENT_SLOTS[..]),
    ] {
        let saved = &member["loadout"][kind];
        let Some(sets) = saved.as_object() else {
            continue;
        };
        // The worn set is stored empty: its pieces are in the worn containers.
        let equipped = saved["equipped_set"].as_u64();
        for id in sorted_ids(sets)
            .into_iter()
            .filter(|id| Some(*id) != equipped)
        {
            for slot in slots {
                if let Some(item) = first_item(&sets[&id.to_string()][*slot])? {
                    found.push(Placed {
                        place: format!("{kind} set {id}"),
                        slot: None,
                        item,
                    });
                }
            }
        }
    }
    Ok(found)
}

fn is_weapon(item: &Item) -> bool {
    item.lore
        .last()
        .is_some_and(|line| WEAPON_WORDS.iter().any(|word| line.contains(word)))
}

/// The base id of an armor piece, `SUPERIOR_DRAGON` for `SUPERIOR_DRAGON_HELMET`.
fn armor_base(id: &str) -> Option<&str> {
    ARMOR_PIECES
        .iter()
        .find_map(|piece| id.strip_suffix(piece)?.strip_suffix('_'))
}

/// Told by the rarity line: goggles and masks are helmets whose ids do not say so.
fn is_armor(item: &Item) -> bool {
    item.lore
        .last()
        .is_some_and(|line| ARMOR_PIECES.iter().any(|piece| line.contains(piece)))
}

/// Armor and weapons take potato books; other equipment does not.
fn takes_books(item: &Item) -> bool {
    is_armor(item) || is_weapon(item)
}

fn rarity_rank(rarity: &str) -> usize {
    RARITY_ORDER
        .iter()
        .position(|r| *r == rarity)
        .map_or(0, |i| i + 1)
}

fn weapons(
    member: &Value,
    args: &GearArgs,
    filter: &Filter,
    lines: &mut Vec<String>,
) -> Result<()> {
    let Some(stored) = storage(member)? else {
        bail!("inventory API is disabled for this profile, storage is unavailable");
    };
    let mut found: Vec<&Placed> = stored
        .iter()
        .filter(|p| is_weapon(&p.item) && filter.accepts(&p.item))
        .collect();
    found.sort_by_key(|p| Reverse(rarity_rank(&p.item.rarity)));
    push_rows(lines, &found, args, true, filter.exact(), |n| {
        format!("{n} weapon(s) in storage")
    });
    Ok(())
}

/// The gear overview: active pet, worn gear in full, weapons in storage, other armor.
async fn overview_lines(
    app: &App,
    profile: &Profile,
    force: bool,
    lines: &mut Vec<String>,
) -> Result<()> {
    let member = profile.member();
    let armor = in_container("worn armor", &member["inventory"]["inv_armor"])?;
    let equipment = in_container("worn equipment", &member["inventory"]["equipment_contents"])?;
    if armor.is_none() && equipment.is_none() {
        bail!("inventory API is disabled for this profile, gear is unavailable");
    }
    let items = app.hypixel.items(force).await?;
    let pet_levels = app.neu.constants("pets.json").await?;
    let pet_stats = app.neu.constants("petnums.json").await?;
    lines.extend(pets::active_pet(
        member,
        &pet_levels,
        &pet_stats,
        &names(&items),
    ));
    worn_detail(lines, "Armor (worn)", armor.as_deref());
    worn_detail(lines, "Equipment (worn)", equipment.as_deref());

    let stored = storage(member)?;
    weapons_overview(lines, stored.as_deref());
    let saved = saved_pieces(member)?;
    other_armor(lines, stored.as_deref().unwrap_or_default(), &saved);
    Ok(())
}

/// Weapons in full, as many as fit the overview; the rest are on section weapons.
fn weapons_overview(lines: &mut Vec<String>, stored: Option<&[Placed]>) {
    let Some(stored) = stored else {
        lines.push("Weapons: not available (inventory API disabled)".into());
        return;
    };
    let mut weapons: Vec<&Placed> = stored.iter().filter(|p| is_weapon(&p.item)).collect();
    weapons.sort_by_key(|p| Reverse(rarity_rank(&p.item.rarity)));
    let rows = placed_rows(&weapons, true, false, true);
    lines.push(format!("Weapons in storage: {}", weapons.len()));
    if rows.is_empty() {
        lines.push("- none".into());
        return;
    }
    let used: usize = lines.iter().map(|l| l.len() + 1).sum();
    let shown = rows_that_fit(
        &rows,
        OVERVIEW_BYTES.saturating_sub(used + OTHER_ARMOR_BYTES),
    );
    lines.extend(rows.iter().take(shown).cloned());
    if shown < rows.len() {
        lines.push(format!(
            "…{} more row(s), section weapons with offset {shown} shows them",
            rows.len() - shown
        ));
    }
}

/// Armor that is not worn, stored or in a saved set, collapsed by set.
fn other_armor(lines: &mut Vec<String>, stored: &[Placed], saved: &[Placed]) {
    let others: Vec<&Item> = stored
        .iter()
        .chain(saved)
        .map(|p| &p.item)
        .filter(|item| is_armor(item))
        .collect();
    lines.push(format!("Other armor (not worn): {} piece(s)", others.len()));
    let rows = collapse(&others);
    if rows.is_empty() {
        lines.push("- none".into());
    }
    lines.extend(rows.into_iter().map(|row| format!("- {row}")));
}

/// Gear matching the filters, from the worn places and from every stored place.
fn listing(
    member: &Value,
    args: &GearArgs,
    filter: &Filter,
    lines: &mut Vec<String>,
) -> Result<()> {
    let armor = in_container("worn armor", &member["inventory"]["inv_armor"])?.unwrap_or_default();
    let equipment = in_container("worn equipment", &member["inventory"]["equipment_contents"])?
        .unwrap_or_default();
    for (heading, worn) in [("Armor (worn):", &armor), ("Equipment (worn):", &equipment)] {
        if worn.iter().any(|p| filter.accepts(&p.item)) {
            lines.push(heading.into());
            push_worn(lines, worn, filter);
        }
    }

    let stored = storage(member)?;
    if stored.is_none() {
        lines.push("note: inventory API is disabled, storage is not searched".into());
    }
    let mut all = stored.unwrap_or_default();
    all.extend(saved_pieces(member)?);
    let found: Vec<&Placed> = all.iter().filter(|p| filter.accepts(&p.item)).collect();
    let detailed = found.len() <= DETAILED_MATCHES;
    push_rows(lines, &found, args, detailed, filter.exact(), |n| {
        format!("Stored (not worn): {n} match(es)")
    });
    Ok(())
}

/// Appends a heading with the number of matches, then the requested page of rows.
fn push_rows(
    lines: &mut Vec<String>,
    found: &[&Placed],
    args: &GearArgs,
    detailed: bool,
    exact: bool,
    heading: impl Fn(usize) -> String,
) {
    let rows = placed_rows(found, detailed, exact, true);
    let mut head = heading(found.len());
    if rows.len() < found.len() {
        head.push_str(&format!(
            ", identical ones joined into {} row(s)",
            rows.len()
        ));
    }
    lines.push(head);
    if exact && !found.is_empty() {
        lines.push("slot counts the container's slots in order, empty ones included".into());
    }
    if !rows.is_empty() {
        paged(
            lines,
            &rows,
            args.offset,
            limit(args.limit, DEFAULT_LIST_LIMIT),
        );
    }
}

/// Rows for placed items. Full rows show the upgrades and the place; short rows show the state
/// and enchantments, with the place only when `show_place` is set.
fn placed_rows(found: &[&Placed], detailed: bool, exact: bool, show_place: bool) -> Vec<String> {
    counted(found.iter().map(|placed| {
        let row = if detailed {
            format!(
                "{}\n  in {}",
                detail_block(&placed.item, exact).join("\n"),
                placed.located()
            )
        } else {
            let place = show_place.then(|| placed.located());
            format!("- {}", describe(&placed.item, place.as_deref()))
        };
        (
            format!("{}\n{}", placed.located(), identity(&placed.item)),
            row,
            placed.item.count,
        )
    }))
}

/// Everything that tells two items apart; the short row leaves much of it out.
fn identity(item: &Item) -> String {
    detail_block(item, false).join("\n")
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

/// How many leading rows fit in `budget` bytes.
fn rows_that_fit(rows: &[String], budget: usize) -> usize {
    let mut used = 0;
    rows.iter()
        .take_while(|row| {
            used += row.len() + 1;
            used <= budget
        })
        .count()
}

/// `Name [RARITY]`, without the star glyphs, which the upgrade state shows as a count.
fn label(item: &Item) -> String {
    let name = if item.stars > 0 {
        without_stars(name_of(item))
    } else {
        name_of(item).to_string()
    };
    if item.rarity.is_empty() {
        name
    } else {
        format!("{name} [{}]", item.rarity)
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

/// `★5 | books 15/15 | recomb | q 50/50 M7`. Zeros are shown, so bare and upgraded items differ.
/// Books count for armor and weapons; quality only when the item has one.
fn state(item: &Item) -> String {
    let mut parts = vec![format!("★{}", item.stars)];
    if takes_books(item) {
        parts.push(format!("books {}/{POTATO_BOOKS_MAX}", item.potato_books));
    }
    parts.push(
        if item.recombobulated {
            "recomb"
        } else {
            "no recomb"
        }
        .to_string(),
    );
    if let Some(quality) = item.quality {
        let mut text = format!("q {quality}/{MAX_QUALITY}");
        if let Some(tier) = item.floor_tier {
            text.push(' ');
            text.push_str(&floor_name(tier));
        }
        parts.push(text);
    }
    parts.join(" | ")
}

/// `Name [RARITY] | state | #ref`, the head of a full row.
fn row_head(item: &Item) -> String {
    let mut parts = vec![label(item), state(item)];
    if let Some(reference) = item.short_ref() {
        parts.push(format!("#{reference}"));
    }
    parts.join(" | ")
}

/// `Name [RARITY] | state | top enchantments | place | #ref`, one line per item.
fn describe(item: &Item, place: Option<&str>) -> String {
    let mut parts = vec![label(item), state(item)];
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
    if let Some(place) = place {
        parts.push(place.to_string());
    }
    if let Some(reference) = item.short_ref() {
        parts.push(format!("#{reference}"));
    }
    parts.join(" | ")
}

/// The head of an item, then its enchantments and upgrades. `exact` adds the id, reforge and the
/// lore stat block.
fn detail_block(item: &Item, exact: bool) -> Vec<String> {
    let mut lines = vec![format!("- {}", row_head(item))];
    if exact {
        lines.push(format!(
            "  id {}, reforge {}",
            item.id,
            item.reforge.as_deref().unwrap_or("none")
        ));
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
    let upgrades: Vec<&str> = item
        .upgrades
        .iter()
        .map(String::as_str)
        .filter(|u| !is_state_upgrade(u))
        .collect();
    if !upgrades.is_empty() {
        lines.push(format!("  upgrades: {}", upgrades.join(", ")));
    }
    if let Some(slots) = item.gem_slots() {
        lines.push(format!("  gemstones: {slots}"));
    }
    if exact {
        // The gemstone line of the lore has lost its stones; the slots above name them.
        let stats = stat_lines(item).filter(|line| !line.trim().starts_with(GEM_LINE));
        lines.extend(stats.map(|line| format!("  {line}")));
    }
    lines
}

/// Upgrades already shown in the state: the recombobulator and potato books.
fn is_state_upgrade(upgrade: &str) -> bool {
    upgrade == "recomb" || upgrade.starts_with("potato books")
}

/// The lore lines before the first empty line: the stat block.
fn stat_lines(item: &Item) -> impl Iterator<Item = &str> {
    item.lore
        .iter()
        .take_while(|line| !line.is_empty())
        .map(String::as_str)
}

/// One stat line of an item's lore.
struct Stat {
    name: String,
    percent: bool,
    value: f64,
}

/// `Name: +N` or `Name: -N`, with an optional `%` and thousands commas. Only the first number
/// counts; a bracketed breakdown after it is skipped. Other lines, such as Gear Score, are None.
fn parse_stat(line: &str) -> Option<Stat> {
    let (name, value) = line.split_once(": ")?;
    let name = name.trim();
    if name.is_empty() || !name.chars().all(|c| c.is_alphabetic() || c == ' ') {
        return None;
    }
    let sign = match value.chars().next()? {
        '+' => 1.0,
        '-' => -1.0,
        _ => return None,
    };
    let digits: String = value[1..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ',' || *c == '.')
        .collect();
    let number: f64 = digits.replace(',', "").trim_end_matches('.').parse().ok()?;
    Some(Stat {
        name: name.to_string(),
        percent: value[1 + digits.len()..].starts_with('%'),
        value: sign * number,
    })
}

/// `total: Health +150, Defense +20`, the stats of the items summed.
fn total_text(items: &[&Item]) -> String {
    let mut totals: Vec<(String, bool, f64)> = Vec::new();
    let stats = items
        .iter()
        .flat_map(|item| stat_lines(item).filter_map(parse_stat).collect::<Vec<_>>());
    for stat in stats {
        match totals
            .iter_mut()
            .find(|(name, percent, _)| *name == stat.name && *percent == stat.percent)
        {
            Some(total) => total.2 += stat.value,
            None => totals.push((stat.name, stat.percent, stat.value)),
        }
    }
    if totals.is_empty() {
        return "total: none".into();
    }
    let parts: Vec<String> = totals
        .iter()
        .map(|(name, percent, value)| {
            let sign = if *value < 0.0 { "-" } else { "+" };
            let unit = if *percent { "%" } else { "" };
            format!("{name} {sign}{}{unit}", trim(value.abs(), 2))
        })
        .collect();
    format!("total: {}", parts.join(", "))
}

/// Pieces that differ only by their armor piece collapse into one row, but only when their stars,
/// potato books, recombobulator and quality agree; any other piece keeps its own row.
fn collapse(items: &[&Item]) -> Vec<String> {
    // Name, first item of the row, count, fewest and most enchantments.
    let mut rows: Vec<(String, &Item, u32, usize, usize)> = Vec::new();
    for &item in items {
        let name = match armor_base(&item.id) {
            Some(base) => title(base),
            None => label(item),
        };
        let enchants = item.enchantments.len();
        let count = item.count.max(1);
        match rows
            .iter_mut()
            .find(|(row_name, first, ..)| *row_name == name && same_state(first, item))
        {
            Some((_, _, total, fewest, most)) => {
                *total += count;
                *fewest = (*fewest).min(enchants);
                *most = (*most).max(enchants);
            }
            None => rows.push((name, item, count, enchants, enchants)),
        }
    }
    rows.into_iter()
        .map(|(name, first, count, fewest, most)| {
            let enchants = if fewest == most {
                format!("ench {fewest}")
            } else {
                format!("ench {fewest}-{most}")
            };
            let mut row = format!("{name} x{count} | {} | {enchants}", state(first));
            if let (1, Some(reference)) = (count, first.short_ref()) {
                row.push_str(&format!(" | #{reference}"));
            }
            row
        })
        .collect()
}

fn same_state(a: &Item, b: &Item) -> bool {
    a.stars == b.stars
        && a.potato_books == b.potato_books
        && a.recombobulated == b.recombobulated
        && a.quality == b.quality
        && a.floor_tier == b.floor_tier
}

/// `Name ★5 recomb #ref`, with only the upgrades the piece has.
fn tag(item: &Item) -> String {
    let mut text = if item.stars > 0 {
        format!("{} ★{}", without_stars(name_of(item)), item.stars)
    } else {
        name_of(item).to_string()
    };
    if item.recombobulated {
        text.push_str(" recomb");
    }
    if let Some(reference) = item.short_ref() {
        text.push_str(&format!(" #{reference}"));
    }
    text
}

/// One saved set's pieces, then their total. Armor is collapsed by set; equipment pieces, which
/// have few upgrades, share one line.
fn set_lines(kind: &str, items: &[&Item]) -> Vec<String> {
    if items.is_empty() {
        return vec![format!("  {kind}: none")];
    }
    let rows = if items.iter().any(|item| is_armor(item)) {
        collapse(items)
    } else {
        vec![
            items
                .iter()
                .map(|item| tag(item))
                .collect::<Vec<_>>()
                .join(", "),
        ]
    };
    let mut lines = Vec::new();
    for (i, row) in rows.into_iter().enumerate() {
        let lead = if i == 0 {
            format!("  {kind}: ")
        } else {
            "    ".to_string()
        };
        lines.push(format!("{lead}{row}"));
    }
    lines.push(format!("  {kind} {}", total_text(items)));
    lines
}

/// Loadouts with their armor and equipment sets, followed by saved sets no loadout uses.
/// The worn set is stored empty under `loadout`: its items are in the equipped containers.
fn wardrobe(
    member: &Value,
    args: &GearArgs,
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

    // Each entry's text, and its items for the query.
    let mut entries: Vec<(String, Vec<&Item>)> = Vec::new();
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
            if armor_id.is_none() && equipment_id.is_none() {
                entries.push((format!("- {name}: empty"), Vec::new()));
                continue;
            }
            let armor_pieces = armor.pieces(armor_id);
            let equipment_pieces = equipment.pieces(equipment_id);
            let mut body = vec![format!("- {name}{marker}")];
            body.extend(set_lines("armor", &armor_pieces));
            body.extend(set_lines("equipment", &equipment_pieces));
            let items = armor_pieces
                .iter()
                .chain(equipment_pieces.iter())
                .copied()
                .collect();
            entries.push((body.join("\n"), items));
        }
    }
    for (kind, sets, used) in [
        ("armor", &armor, &used_armor),
        ("equipment", &equipment, &used_equipment),
    ] {
        for id in sets.items.keys().filter(|id| !used.contains(*id)) {
            let pieces = sets.pieces(Some(*id));
            if pieces.is_empty() {
                continue;
            }
            let marker = if sets.equipped == Some(*id) {
                " (equipped)"
            } else {
                ""
            };
            let mut body = vec![format!("- {kind} set {id}{marker}, in no loadout")];
            body.extend(set_lines(kind, &pieces));
            entries.push((body.join("\n"), pieces));
        }
    }
    entries.retain(|(body, items)| {
        query.is_none_or(|q| {
            items.iter().any(|item| matches_item(item, q))
                || (!q.starts_with('#') && matches(body, q))
        })
    });
    lines.push(format!("{} wardrobe entries", entries.len()));
    let rows: Vec<String> = entries.into_iter().map(|(body, _)| body).collect();
    paged_up_to(
        lines,
        &rows,
        args.offset,
        limit(args.limit, DEFAULT_WARDROBE_LIMIT),
        OVERVIEW_BYTES,
    );
    Ok(())
}

/// Saved armor or equipment sets by id.
struct Sets {
    items: BTreeMap<u64, Vec<Item>>,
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
                        pieces.push(item);
                    }
                }
                items.insert(id, pieces);
            }
        }
        if let Some(id) = equipped {
            items.insert(id, decode_container(worn)?.unwrap_or_default());
        }
        Ok(Self { items, equipped })
    }

    fn pieces(&self, id: Option<u64>) -> Vec<&Item> {
        id.and_then(|id| self.items.get(&id))
            .into_iter()
            .flatten()
            .collect()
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

    fn args() -> GearArgs {
        GearArgs {
            player: None,
            profile: None,
            section: None,
            query: None,
            quality: None,
            floor: None,
            limit: None,
            offset: 0,
            force: false,
        }
    }

    fn placed(place: &str, item: Item) -> Placed {
        Placed {
            place: place.into(),
            slot: None,
            item,
        }
    }

    #[test]
    fn describes_state_rarity_and_top_enchantments() {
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
            describe(&item, Some("inventory slot 3")),
            "Heroic Hyperion [LEGENDARY] | ★2 | no recomb | Sharpness 7, Ultimate Wise 5, Growth 4 (+1) | inventory slot 3"
        );
    }

    #[test]
    fn shows_books_for_armor_and_quality_with_floor() {
        let helmet = Item {
            lore: vec!["LEGENDARY HELMET".into()],
            id: "SUPERIOR_DRAGON_HELMET".into(),
            name: "Superior Dragon Helmet".into(),
            quality: Some(50),
            floor_tier: Some(10),
            uuid: Some("0123456789abcdef".into()),
            ..Default::default()
        };
        assert_eq!(state(&helmet), "★0 | books 0/15 | no recomb | q 50/50 M7");
        assert_eq!(
            row_head(&helmet),
            "Superior Dragon Helmet | ★0 | books 0/15 | no recomb | q 50/50 M7 | #89abcdef"
        );
        let bow_less = Item {
            id: "FISHING_ROD".into(),
            ..Default::default()
        };
        assert_eq!(state(&bow_less), "★0 | no recomb");
    }

    #[test]
    fn collapses_pieces_only_when_their_state_agrees() {
        let piece = |id: &str, stars: u32, enchants: usize| Item {
            id: id.into(),
            name: id.into(),
            lore: vec![format!(
                "LEGENDARY {}",
                id.rsplit('_').next().unwrap_or_default()
            )],
            stars,
            recombobulated: true,
            enchantments: vec![("growth".into(), 1); enchants],
            ..Default::default()
        };
        let helmet = piece("SUPERIOR_DRAGON_HELMET", 5, 2);
        let chestplate = piece("SUPERIOR_DRAGON_CHESTPLATE", 5, 3);
        let bare = piece("SUPERIOR_DRAGON_BOOTS", 0, 0);
        assert_eq!(
            collapse(&[&helmet, &chestplate, &bare]),
            [
                "Superior Dragon x2 | ★5 | books 0/15 | recomb | ench 2-3",
                "Superior Dragon x1 | ★0 | books 0/15 | recomb | ench 0"
            ]
        );
    }

    #[test]
    fn tells_armor_by_the_rarity_line_and_refs_single_pieces() {
        let goggles = Item {
            id: "WITHER_GOGGLES".into(),
            name: "Wither Goggles".into(),
            lore: vec!["EPIC DUNGEON HELMET".into()],
            uuid: Some("0123456789abcdef".into()),
            ..Default::default()
        };
        assert!(is_armor(&goggles) && takes_books(&goggles));
        assert_eq!(
            collapse(&[&goggles]),
            ["Wither Goggles x1 | ★0 | books 0/15 | no recomb | ench 0 | #89abcdef"]
        );
    }

    #[test]
    fn parses_stat_lines_and_sums_them() {
        let armor = Item {
            lore: vec![
                "Health: +1,000 ❤".into(),
                "Crit Damage: +5%".into(),
                "Strength: +20 (+5)".into(),
                "Gear Score: 1,234".into(),
                "".into(),
                "Strength: +99".into(),
            ],
            ..Default::default()
        };
        let other = Item {
            lore: vec!["Strength: +2.5".into(), "Health: -100".into()],
            ..Default::default()
        };
        assert_eq!(
            total_text(&[&armor, &other]),
            "total: Health +900, Crit Damage +5%, Strength +22.5"
        );
        assert_eq!(total_text(&[]), "total: none");
    }

    #[test]
    fn joins_only_identical_items() {
        let sword = |recombobulated: bool| Item {
            name: "Hyperion".into(),
            count: 1,
            recombobulated,
            upgrades: recombobulated
                .then(|| "recomb".to_string())
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let stored = [
            placed("inventory", sword(false)),
            placed("inventory", sword(true)),
            placed("inventory", sword(false)),
        ];
        let found: Vec<&Placed> = stored.iter().collect();
        let rows = placed_rows(&found, false, false, true);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].ends_with(" x2"), "{rows:?}");
        assert!(rows[1].contains("recomb"), "{rows:?}");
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
    fn bags_are_storage_but_their_fishing_items_are_no_weapons() {
        let member = json!({"inventory": {"bag_contents": {"fishing_bag": {}}}});
        let places: Vec<String> = containers(&member).into_iter().map(|(p, _)| p).collect();
        for bag in ["potion bag", "quiver", "fishing bag"] {
            assert!(places.iter().any(|place| place == bag), "{places:?}");
        }
        let bait = Item {
            uuid: Some("aa-baba24cd".into()),
            lore: vec!["Bait".into(), "FISHING BAIT".into()],
            ..Default::default()
        };
        assert!(matches_item(&bait, "#baba24cd"));
        assert!(!is_weapon(&bait));
    }

    #[test]
    fn matches_refs_and_validates_filters() {
        let item = Item {
            name: "Hyperion".into(),
            uuid: Some("aa-baba24cd".into()),
            ..Default::default()
        };
        assert!(matches_item(&item, "#BABA24CD"));
        assert!(!matches_item(&item, "#baba24c"));
        assert!(matches_item(&item, "hyper"));
        let mut gear = args();
        gear.floor = Some("m7".into());
        assert!(Filter::from_args(&gear).is_ok());
        gear.floor = Some("M8".into());
        assert!(Filter::from_args(&gear).is_err());
        gear.floor = None;
        gear.quality = Some(51);
        assert!(Filter::from_args(&gear).is_err());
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
        let mut gear = args();
        let mut lines = Vec::new();
        wardrobe(&member, &gear, None, &mut lines).unwrap();
        assert_eq!(
            lines,
            [
                "2 wardrobe entries",
                "- Loadout 1: empty",
                "- Loadout 2 (equipped)\n  armor: none\n  equipment: none"
            ]
        );
        gear.offset = 1;
        let mut paged = Vec::new();
        wardrobe(&member, &gear, None, &mut paged).unwrap();
        assert_eq!(paged.len(), 2);
    }
}
