//! Search over active BIN auctions, including the upgrades on each listed item.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use serde_json::Value;
use tokio::task::JoinSet;

use crate::{
    App,
    args::{AuctionArgs, check_text, latin, limit},
    cache::Cache,
    format::{check_length, finish, matches, num, paged, squash, title},
    inventory::{
        self, Item, enchant_name, floor_name, floor_tier, game_term, starred, without_stars,
    },
    tools::slang::{self, Market},
};

const TTL: Duration = Duration::from_secs(60);
const PARALLEL_PAGES: usize = 8;
const MAX_PAGES: u64 = 500;
/// Marks the gems among a listing's upgrades, so that `with` can ask for "gem ruby".
const GEM_PREFIX: &str = "gem ";
/// Upgrades printed per listing besides the ones asked for.
const UPGRADES_SHOWN: usize = 6;
/// Upgrades listed when a wanted one is on no listing.
const UPGRADES_SEEN: usize = 15;
const RARITIES: [&str; 9] = [
    "common",
    "uncommon",
    "rare",
    "epic",
    "legendary",
    "mythic",
    "divine",
    "special",
    "very special",
];

#[derive(Debug, Default)]
pub struct Listing {
    /// Without star glyphs when the item data gives the stars.
    name: String,
    tier: String,
    pub price: f64,
    /// Unix milliseconds.
    end: u64,
    /// SkyBlock id, the pet type for pets; empty when the item data cannot be read.
    id: String,
    stars: u32,
    /// Enchantments, gems (`gem Fine Ruby`) and other upgrades, most notable first.
    upgrades: Vec<String>,
    /// Auction uuid as 128-bit number, shown as `/viewauction`. Compact: the index holds many
    /// listings.
    uuid: Option<u128>,
    /// Dungeon quality, 0 to 50.
    quality: Option<u32>,
    /// Dungeon floor, see `inventory::floor_name`.
    floor_tier: Option<u32>,
}

/// The BIN listings of the auction house, as downloaded.
pub struct Bin {
    pub listings: Vec<Listing>,
    /// False when pages vanished during the download, so some listings may be missing.
    pub complete: bool,
}

pub struct Index {
    cache: Cache<Bin>,
}

impl Index {
    pub fn new() -> Self {
        Self {
            cache: Cache::large(TTL),
        }
    }
}

/// The BIN listings of the whole auction house, from the index shared by every caller.
pub async fn listings(app: &Arc<App>, force: bool) -> Result<Arc<Bin>> {
    app.auctions
        .cache
        .get("bin", force, || fetch(app.clone()))
        .await
}

pub async fn run(app: &Arc<App>, args: &AuctionArgs) -> Result<String> {
    check_text("query", &args.query, r#"{"query": "aspect of the void"}"#)?;
    if squash(&args.query).is_empty() {
        bail!("query must not be empty");
    }
    check_filters(args)?;
    let listings = listings(app, args.force).await?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .context("system clock is before 1970")?
        .as_millis() as u64;
    check_length("with", args.with.as_deref().unwrap_or_default())?;
    latin("with", args.with.as_deref().unwrap_or_default())?;
    slang::search(app, Market::Auctions, &args.query, |query| {
        render(&listings.listings, args, query, now)
    })
    .await
}

/// Rejects filter values no listing can match, naming the ones accepted.
pub fn check_filters(args: &AuctionArgs) -> Result<()> {
    if let Some(rarity) = &args.rarity
        && !RARITIES.iter().any(|r| squash(r) == squash(rarity))
    {
        bail!("unknown rarity, use one of: {}", RARITIES.join(", "));
    }
    if let Some(floor) = &args.floor
        && floor_tier(floor).is_none()
    {
        bail!("unknown floor {floor}, use F1 to F7, M1 to M7 or E");
    }
    if args.quality.is_some_and(|quality| quality > 50) {
        bail!("quality is from 0 to 50");
    }
    Ok(())
}

/// Downloads every page and keeps the BIN listings, sorted by price.
async fn fetch(app: Arc<App>) -> Result<Bin> {
    let first = app.hypixel.auction_page(0).await?;
    let pages = first["totalPages"]
        .as_u64()
        .context("auction response has no totalPages")?
        .min(MAX_PAGES);
    let mut listings = parse(&first);
    let mut complete = true;
    let mut tasks = JoinSet::new();
    let mut next = 1;
    loop {
        while next < pages && tasks.len() < PARALLEL_PAGES {
            let (app, page) = (app.clone(), next);
            // Item data is decoded here, off the main task, as each page arrives.
            tasks.spawn(async move { app.hypixel.auction_page(page).await.map(|p| parse(&p)) });
            next += 1;
        }
        let Some(done) = tasks.join_next().await else {
            break;
        };
        match done.context("auction download task failed")? {
            Ok(page) => listings.extend(page),
            // Pages disappear when auctions end while we are downloading.
            Err(error) if error.to_string().contains("Page not found") => complete = false,
            Err(error) => return Err(error),
        }
    }
    // An empty index means the download failed in a way that did not raise an error.
    if listings.is_empty() {
        bail!("the auction index has no BIN listings");
    }
    listings.sort_by(|a, b| a.price.total_cmp(&b.price));
    release_free_memory();
    Ok(Bin { listings, complete })
}

/// Returns the memory of the downloaded pages to the system instead of keeping it for reuse.
fn release_free_memory() {
    #[cfg(target_env = "gnu")]
    // SAFETY: malloc_trim is thread safe and only releases unused allocator memory.
    unsafe {
        libc::malloc_trim(0);
    }
}

fn parse(page: &Value) -> Vec<Listing> {
    page["auctions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["bin"] == true)
        .filter_map(|a| {
            // An unreadable item still counts for name search.
            let item = a["item_bytes"]
                .as_str()
                .and_then(|data| inventory::decode(data).ok())
                .and_then(|items| items.into_iter().next());
            let mut listing = Listing {
                name: a["item_name"].as_str()?.to_string(),
                tier: a["tier"].as_str().unwrap_or("?").to_string(),
                price: a["starting_bid"].as_f64()?,
                end: a["end"].as_u64()?,
                ..Default::default()
            };
            if let Some(item) = item {
                if item.id.starts_with("STARRED_") && !listing.name.contains('⚚') {
                    listing.name.push_str(" (fragged)");
                }
                listing.stars = item.stars;
                if item.stars > 0 {
                    listing.name = without_stars(&listing.name);
                }
                listing.upgrades = upgrades(&item);
                listing.quality = item.quality;
                listing.floor_tier = item.floor_tier;
                listing.id = item.pet_type.unwrap_or(item.id);
            }
            // The API writes the uuid as 32 hex digits, the form `/viewauction` takes.
            listing.uuid = a["uuid"]
                .as_str()
                .and_then(|uuid| u128::from_str_radix(uuid, 16).ok());
            Some(listing)
        })
        .collect()
}

/// Named upgrades, reforge and held pet item first, then ultimate enchantments, then the rest by
/// level.
fn upgrades(item: &Item) -> Vec<String> {
    let mut all = item.upgrades.clone();
    all.extend(item.gems.iter().map(|gem| format!("{GEM_PREFIX}{gem}")));
    all.extend(item.reforge.iter().map(|r| format!("{r} reforge")));
    all.extend(held_item(item));
    let (ultimate, normal): (Vec<_>, Vec<_>) = item
        .enchantments
        .iter()
        .partition(|(id, _)| id.starts_with("ultimate_"));
    all.extend(
        ultimate
            .into_iter()
            .chain(normal)
            .map(|(id, level)| format!("{} {level}", enchant_name(id))),
    );
    all
}

/// `holds Epic Combat Exp Boost`. The lore names the held item but shows its rarity only by
/// color, which the id spells out for items that come in several rarities.
fn held_item(item: &Item) -> Option<String> {
    let name = item
        .lore
        .iter()
        .find_map(|line| line.trim().strip_prefix("Held Item: "))?;
    let rarity = item.held_item.as_deref().and_then(|id| {
        let (_, last) = id.rsplit_once('_')?;
        RARITIES.iter().find(|r| r.eq_ignore_ascii_case(last))
    });
    Some(match rarity {
        Some(rarity) if !matches(name, rarity) => format!("holds {} {name}", title(rarity)),
        _ => format!("holds {name}"),
    })
}

/// Whether the upgrade satisfies a wanted term. A term ending in a level names the upgrade
/// exactly, so "protection 5" accepts neither "Projectile Protection 5" nor "Protection 50".
fn satisfies(upgrade: &str, wanted: &str) -> bool {
    if !wanted.ends_with(|c: char| c.is_ascii_digit()) {
        return matches(upgrade, wanted);
    }
    let (upgrade, wanted) = (squash(upgrade), squash(wanted));
    upgrade == wanted || upgrade.strip_prefix("ultimate") == Some(wanted.as_str())
}

/// The SkyBlock id or pet type that `query` names, from the item list and the listings. A query
/// that is the exact id or name of one item wins over items that only contain it, as in
/// `watch create`: "hyperion" is HYPERION, not "Hyperion Skin". Also returns the rarity written in
/// front of the name, if any, and the rarity asked for must agree with it.
pub fn exact_item(
    listings: &[Listing],
    items: &HashMap<&str, String>,
    query: &str,
    rarity: Option<&str>,
    now: u64,
) -> Result<(String, Option<String>)> {
    let mut text = query;
    let mut rarity = rarity.map(str::to_string);
    let mut found = candidates(listings, items, text, now);
    if found.is_empty()
        && let Some((prefix, name)) = split_rarity(query)
    {
        if let Some(asked) = &rarity
            && squash(asked) != squash(prefix)
        {
            bail!("the query says {prefix} but rarity is {asked}: pass only one of them");
        }
        rarity = Some(prefix.to_string());
        text = name;
        found = candidates(listings, items, text, now);
    }
    let wanted = squash(text);
    let exact: Vec<(&String, &String)> = found
        .iter()
        .filter(|(id, name)| squash(id) == wanted || squash(name) == wanted)
        .collect();
    let chosen = match (exact.as_slice(), found.len()) {
        ([(id, _)], _) => id.to_string(),
        ([], 1) => found.keys().next().context("one candidate")?.to_string(),
        ([], 0) => bail!("no item called '{query}'"),
        _ => {
            let choices = if exact.is_empty() {
                found.iter().collect::<Vec<_>>()
            } else {
                exact
            };
            bail!(
                "'{query}' names {} items, name one exactly: {}",
                choices.len(),
                choices
                    .iter()
                    .map(|(id, name)| format!("{name} [{id}]"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    };
    Ok((chosen, rarity))
}

/// Item id -> name for the items and the listings that `text` names.
fn candidates(
    listings: &[Listing],
    items: &HashMap<&str, String>,
    text: &str,
    now: u64,
) -> BTreeMap<String, String> {
    let mut found: BTreeMap<String, String> = items
        .iter()
        .filter(|(id, name)| matches(name, text) || matches(id, text))
        .map(|(id, name)| (id.to_string(), name.clone()))
        .collect();
    for listing in named(listings, text, now) {
        if !listing.id.is_empty() {
            found
                .entry(listing.id.clone())
                .or_insert_with(|| listing.name.clone());
        }
    }
    found
}

/// Errors when no active listing of the item `id` has an upgrade asked for in `with`, naming the
/// upgrades seen on it. An item with no active listing has nothing to check against.
pub fn check_with(listings: &[Listing], id: &str, with: Option<&str>, now: u64) -> Result<()> {
    let items: Vec<&Listing> = listings
        .iter()
        .filter(|l| l.end > now && l.id == id)
        .collect();
    if items.is_empty() {
        return Ok(());
    }
    let asked = asked_upgrades(with);
    let terms: Vec<String> = asked.iter().map(|w| game_term(w)).collect();
    let unknown = unknown_upgrades(&items, &asked, &terms);
    if unknown.is_empty() {
        return Ok(());
    }
    bail!(
        "no listing of '{id}' has: {}. Upgrades seen on it: {}",
        unknown.join(", "),
        common_upgrades(&items)
    )
}

/// The asked upgrades that no listing has. `terms` are `asked` as the listings write them.
fn unknown_upgrades<'a>(items: &[&Listing], asked: &[&'a str], terms: &[String]) -> Vec<&'a str> {
    asked
        .iter()
        .zip(terms)
        .filter(|(_, term)| {
            !items
                .iter()
                .any(|l| l.upgrades.iter().any(|u| satisfies(u, term)))
        })
        .map(|(asked, _)| *asked)
        .collect()
}

/// Listings of items called `query` (name or id, pets by pet type).
fn named<'a>(listings: &'a [Listing], query: &str, now: u64) -> Vec<&'a Listing> {
    let mut found: Vec<&Listing> = listings
        .iter()
        .filter(|l| l.end > now && (matches(&l.name, query) || matches(&l.id, query)))
        .collect();
    // "golden_dragon" means the pet, not the skins and fragments that contain those words.
    let wanted = squash(query);
    if found.iter().any(|l| squash(&l.id) == wanted) {
        found.retain(|l| squash(&l.id) == wanted);
    }
    found
}

/// `epic ender dragon` -> `("epic", "ender dragon")`.
pub fn split_rarity(query: &str) -> Option<(&'static str, &str)> {
    let query = query.trim();
    // Longest first, so that "very special" is not read as an item called "very ...".
    RARITIES.iter().rev().find_map(|rarity| {
        let head = query.get(..rarity.len())?;
        let rest = query.get(rarity.len()..)?;
        (head.eq_ignore_ascii_case(rarity) && rest.starts_with(' ') && !squash(rest).is_empty())
            .then(|| (*rarity, rest.trim()))
    })
}

/// The listings called `query` and the rarity in force: `rarity`, or the one written in front of
/// the name. Empty when no item is called `query`.
fn named_items<'a>(
    listings: &'a [Listing],
    query: &str,
    rarity: Option<&str>,
    now: u64,
) -> Result<(Option<String>, Vec<&'a Listing>)> {
    let mut rarity = rarity.map(str::to_string);
    let mut items = named(listings, query, now);
    // A rarity in front of the name ("epic ender dragon") is a filter, not part of the name.
    if items.is_empty() {
        let Some((found, name)) = split_rarity(query) else {
            return Ok((rarity, items));
        };
        items = named(listings, name, now);
        if let Some(asked) = &rarity
            && squash(asked) != squash(found)
            && !items.is_empty()
        {
            bail!("the query says {found} but rarity is {asked}: pass only one of them");
        }
        rarity = Some(found.to_string());
    }
    Ok((rarity, items))
}

/// The upgrade terms of `with`, as written.
fn asked_upgrades(with: Option<&str>) -> Vec<&str> {
    with.unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .collect()
}

/// The listings of `items` that have the rarity, stars, quality, floor and upgrades asked for,
/// in the order of `items`. `check_filters` has rejected unknown floors before this runs.
fn passing<'a>(
    items: &[&'a Listing],
    rarity: Option<&str>,
    args: &AuctionArgs,
    terms: &[String],
) -> Vec<&'a Listing> {
    let floor = args.floor.as_deref().and_then(floor_tier);
    items
        .iter()
        .copied()
        .filter(|l| {
            rarity.is_none_or(|r| squash(&l.tier) == squash(r))
                && args.min_stars.is_none_or(|min| l.stars >= min)
                && args
                    .quality
                    .is_none_or(|min| l.quality.is_some_and(|q| q >= min))
                && floor.is_none_or(|tier| l.floor_tier == Some(tier))
                && terms
                    .iter()
                    .all(|w| l.upgrades.iter().any(|u| satisfies(u, w)))
        })
        .collect()
}

/// Whether an item is called `query` on these listings, with the rarity in force. The same name
/// rules as `cheapest`.
pub fn is_named(listings: &[Listing], rarity: Option<&str>, query: &str, now: u64) -> bool {
    named_items(listings, query, rarity, now).is_ok_and(|(_, items)| !items.is_empty())
}

/// The lowest BIN listing that `args` asks for, for the price watcher. `args.query` is the SkyBlock
/// id or pet type from `exact_item`, so only listings of that exact item count. Uses the same
/// filters as the search output.
pub fn cheapest<'a>(
    listings: &'a [Listing],
    args: &AuctionArgs,
    now: u64,
) -> Result<Option<&'a Listing>> {
    check_filters(args)?;
    let items: Vec<&Listing> = listings
        .iter()
        .filter(|l| l.end > now && l.id == args.query)
        .collect();
    let terms: Vec<String> = asked_upgrades(args.with.as_deref())
        .into_iter()
        .map(game_term)
        .collect();
    Ok(passing(&items, args.rarity.as_deref(), args, &terms)
        .first()
        .copied())
}

/// A listing as a watch reports it: name, price and the command that opens it in game.
pub fn announce(listing: &Listing) -> String {
    let price = num(listing.price);
    let name = starred(&listing.name, listing.stars);
    match listing.uuid {
        Some(uuid) => format!("{name} for {price} coins, /viewauction {uuid:032x}"),
        None => format!("{name} for {price} coins"),
    }
}

/// `None` when no item is called `query`.
fn render(listings: &[Listing], args: &AuctionArgs, query: &str, now: u64) -> Option<String> {
    let (rarity, items) = match named_items(listings, query, args.rarity.as_deref(), now) {
        Ok(named) => named,
        Err(error) => return Some(error.to_string()),
    };
    if items.is_empty() {
        return None;
    }
    let asked = asked_upgrades(args.with.as_deref());
    let terms: Vec<String> = asked.iter().map(|w| game_term(w)).collect();
    let wanted: Vec<&str> = terms.iter().map(String::as_str).collect();
    let unknown = unknown_upgrades(&items, &asked, &terms);
    if !unknown.is_empty() {
        return Some(format!(
            "no listing of '{query}' has: {}. Upgrades seen on it: {}",
            unknown.join(", "),
            common_upgrades(&items)
        ));
    }
    let found = passing(&items, rarity.as_deref(), args, &terms);
    let Some(lowest) = found.first() else {
        return Some(format!(
            "no active BIN auction of '{query}' passes these filters"
        ));
    };
    let rarity = rarity.map_or_else(String::new, |r| format!(" of rarity {r}"));
    let mut lines = vec![format!(
        "{} BIN match(es){rarity}, lowest {} ({})",
        found.len(),
        num(lowest.price),
        starred(&lowest.name, lowest.stars)
    )];
    let rows: Vec<String> = found.iter().map(|l| row(l, &wanted, now)).collect();
    paged(&mut lines, &rows, args.offset, limit(args.limit, 10));
    Some(finish(lines))
}

/// The upgrades found on the most listings.
fn common_upgrades(listings: &[&Listing]) -> String {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for upgrade in listings.iter().flat_map(|l| &l.upgrades) {
        *counts.entry(upgrade).or_default() += 1;
    }
    let mut counts: Vec<(&str, usize)> = counts.into_iter().collect();
    counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let names: Vec<&str> = counts
        .into_iter()
        .take(UPGRADES_SEEN)
        .map(|(name, _)| name)
        .collect();
    if names.is_empty() {
        "none".to_string()
    } else {
        names.join(", ")
    }
}

fn row(listing: &Listing, wanted: &[&str], now: u64) -> String {
    let name = starred(&listing.name, listing.stars);
    let mut line = format!("{} | {name} {}", num(listing.price), listing.tier);
    let mut dungeon = Vec::new();
    if let Some(quality) = listing.quality {
        dungeon.push(format!("q {quality}/50"));
    }
    if let Some(tier) = listing.floor_tier {
        dungeon.push(floor_name(tier));
    }
    if !dungeon.is_empty() {
        line.push_str(&format!(" | {}", dungeon.join(" ")));
    }
    // Gems are listed apart and in full.
    let gems: Vec<&str> = listing
        .upgrades
        .iter()
        .filter_map(|u| u.strip_prefix(GEM_PREFIX))
        .collect();
    if !gems.is_empty() {
        line.push_str(&format!(" | gems: {}", gems.join(", ")));
    }
    let (asked, other): (Vec<&String>, Vec<&String>) = listing
        .upgrades
        .iter()
        .filter(|u| !u.starts_with(GEM_PREFIX))
        .partition(|u| wanted.iter().any(|w| satisfies(u, w)));
    let hidden = other.len().saturating_sub(UPGRADES_SHOWN);
    let shown: Vec<&str> = asked
        .into_iter()
        .chain(other.into_iter().take(UPGRADES_SHOWN))
        .map(String::as_str)
        .collect();
    if !shown.is_empty() {
        line.push_str(&format!(" | {}", shown.join(", ")));
        if hidden > 0 {
            line.push_str(&format!(" (+{hidden})"));
        }
    }
    line.push_str(&format!(" | ends in {}", duration(listing.end - now)));
    if let Some(uuid) = listing.uuid {
        line.push_str(&format!(" | /viewauction {uuid:032x}"));
    }
    line
}

/// `13d 1h`, `5h 20m` or `12m`.
fn duration(millis: u64) -> String {
    let minutes = millis / 60_000;
    match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(query: &str) -> AuctionArgs {
        AuctionArgs {
            query: query.into(),
            with: None,
            rarity: None,
            min_stars: None,
            quality: None,
            floor: None,
            limit: None,
            offset: 0,
            force: false,
        }
    }

    #[test]
    fn shows_dungeon_quality_floor_and_the_view_command() {
        let page = json!({"auctions": [{
            "item_name": "Terminator", "tier": "EPIC", "bin": true, "starting_bid": 5,
            "end": 120000, "uuid": "00000000000000000000000000000abc"
        }]});
        let mut listings = parse(&page);
        listings[0].quality = Some(50);
        listings[0].floor_tier = Some(10);
        let out = render(&listings, &args("terminator"), "terminator", 60_000).unwrap();
        assert_eq!(
            out.lines().nth(1).unwrap(),
            "5 | Terminator EPIC | q 50/50 M7 | ends in 1m | /viewauction 00000000000000000000000000000abc"
        );
    }

    #[test]
    fn filters_by_quality_and_floor() {
        let listing = |price: f64, quality, floor_tier| Listing {
            name: "Hyperion".into(),
            id: "HYPERION".into(),
            tier: "LEGENDARY".into(),
            price,
            end: 100_000_000,
            quality,
            floor_tier,
            ..Default::default()
        };
        let listings = [
            listing(1.0, Some(40), Some(10)),
            listing(2.0, Some(50), Some(7)),
            listing(3.0, None, None),
        ];
        let mut query = args("HYPERION");
        query.quality = Some(45);
        assert_eq!(cheapest(&listings, &query, 0).unwrap().unwrap().price, 2.0);
        query.quality = None;
        query.floor = Some("m7".into());
        let out = render(&listings, &query, "HYPERION", 0).unwrap();
        assert!(out.starts_with("1 BIN match(es)"), "{out}");
        assert!(out.contains("| q 40/50 M7 |"), "{out}");
        query.floor = Some("F6".into());
        assert!(cheapest(&listings, &query, 0).unwrap().is_none());
        query.floor = Some("nowhere".into());
        assert!(cheapest(&listings, &query, 0).is_err());
    }

    #[test]
    fn quality_is_at_most_50() {
        let mut query = args("hyperion");
        query.quality = Some(51);
        assert!(check_filters(&query).is_err());
        query.quality = Some(50);
        assert!(check_filters(&query).is_ok());
    }

    #[test]
    fn exact_item_wins_over_items_that_only_contain_the_name() {
        let listing = Listing {
            name: "Hyperion Skin".into(),
            id: "HYPERION_SKIN".into(),
            price: 5.0,
            end: 100_000_000,
            ..Default::default()
        };
        let items = HashMap::from([
            ("HYPERION", "Hyperion".to_string()),
            ("HYPERION_SKIN", "Hyperion Skin".to_string()),
        ]);
        let (id, rarity) = exact_item(&[listing], &items, "hyperion", None, 0).unwrap();
        assert_eq!((id.as_str(), rarity), ("HYPERION", None));

        // No BIN of the exact item: the watch must not take the skin's listing.
        let skin = Listing {
            name: "Hyperion Skin".into(),
            id: "HYPERION_SKIN".into(),
            price: 5.0,
            end: 100_000_000,
            ..Default::default()
        };
        assert!(cheapest(&[skin], &args("HYPERION"), 0).unwrap().is_none());
    }

    #[test]
    fn exact_item_reads_a_rarity_in_front_and_lists_ambiguous_names() {
        let items = HashMap::from([
            ("ENDER_DRAGON", "Ender Dragon".to_string()),
            ("NECRON_BLADE", "Necron's Blade".to_string()),
            ("NECRON_HELMET", "Necron's Helmet".to_string()),
        ]);
        let (id, rarity) = exact_item(&[], &items, "epic ender dragon", None, 0).unwrap();
        assert_eq!(
            (id.as_str(), rarity.as_deref()),
            ("ENDER_DRAGON", Some("epic"))
        );
        assert!(exact_item(&[], &items, "epic ender dragon", Some("rare"), 0).is_err());
        let error = exact_item(&[], &items, "necron", None, 0).unwrap_err();
        assert!(
            format!("{error:#}")
                .contains("Necron's Blade [NECRON_BLADE], Necron's Helmet [NECRON_HELMET]"),
            "{error:#}"
        );
    }

    #[test]
    fn with_terms_must_exist_on_a_listing_of_the_item() {
        let listing = Listing {
            name: "Hyperion".into(),
            id: "HYPERION".into(),
            price: 1.0,
            end: 100_000_000,
            upgrades: vec!["Sharpness 5".into()],
            ..Default::default()
        };
        assert!(check_with(&[], "HYPERION", Some("sharpness 7"), 0).is_ok());
        let error = check_with(&[listing], "HYPERION", Some("sharpness 7"), 0).unwrap_err();
        assert!(
            format!("{error:#}").starts_with("no listing of 'HYPERION' has: sharpness 7."),
            "{error:#}"
        );
    }

    #[test]
    fn lists_active_bins_matching_the_query() {
        let page = json!({"auctions": [
            {"item_name": "Hyperion", "tier": "LEGENDARY", "bin": true, "starting_bid": 900000000, "end": 120000},
            {"item_name": "Hyperion", "bin": false, "starting_bid": 1, "end": 120000},
            {"item_name": "Heroic Hyperion", "bin": true, "starting_bid": 800000000, "end": 0}
        ]});
        let out = render(&parse(&page), &args("hyperion"), "hyperion", 60_000).unwrap();
        assert_eq!(
            out,
            "1 BIN match(es), lowest 900M (Hyperion)\n900M | Hyperion LEGENDARY | ends in 1m"
        );
    }

    #[test]
    fn filters_by_id_stars_and_upgrades() {
        let listing = |price: f64, stars, upgrades: &[&str]| Listing {
            name: "Warped Aspect of the Void".into(),
            id: "ASPECT_OF_THE_VOID".into(),
            price,
            end: 100_000_000,
            stars,
            upgrades: upgrades.iter().map(|u| u.to_string()).collect(),
            ..Default::default()
        };
        let listings = [
            listing(1.0, 0, &["Sharpness 10"]),
            listing(2.0, 5, &["ether transmission", "Sharpness 1"]),
        ];
        let mut query = args("aspect_of_the_void");
        query.with = Some("Ether Transmission, sharpness 1".into());
        query.min_stars = Some(5);
        let out = render(&listings, &query, "aspect_of_the_void", 0).unwrap();
        assert!(out.starts_with("1 BIN match(es), lowest 2"), "{out}");
        assert!(
            out.contains("Warped Aspect of the Void ★5  | ether transmission, Sharpness 1"),
            "{out}"
        );
        assert_eq!(duration(100_000_000), "1d 3h");
    }

    #[test]
    fn reads_rarity_levels_and_unknown_upgrades() {
        let pet = |tier: &str, upgrades: &[&str]| Listing {
            name: "[Lvl 1] Ender Dragon".into(),
            id: "ENDER_DRAGON".into(),
            tier: tier.into(),
            price: 1.0,
            end: 100,
            upgrades: upgrades.iter().map(|u| u.to_string()).collect(),
            ..Default::default()
        };
        let listings = [
            pet("EPIC", &["Projectile Protection 5"]),
            pet("LEGENDARY", &[]),
        ];
        let mut query = args("epic ender dragon");
        let out = render(&listings, &query, &query.query.clone(), 0).unwrap();
        assert!(out.starts_with("1 BIN match(es) of rarity epic"), "{out}");
        query.with = Some("protection 5".into());
        let out = render(&listings, &query, &query.query.clone(), 0).unwrap();
        assert!(
            out.contains("has: protection 5. Upgrades seen on it: Projectile Protection 5"),
            "{out}"
        );
        assert!(satisfies("Ultimate Wise 5", "wise 5"));
        query.with = None;
        query.rarity = Some("epic".into());
        let out = render(&listings, &query, "epic ender dragon", 0).unwrap();
        assert!(out.starts_with("1 BIN match(es)"), "{out}");
        query.rarity = Some("rare".into());
        let out = render(&listings, &query, "epic ender dragon", 0).unwrap();
        assert!(out.contains("pass only one"), "{out}");
        let pet = Item {
            lore: vec!["Held Item: Combat Exp Boost".into()],
            held_item: Some("PET_ITEM_COMBAT_SKILL_BOOST_EPIC".into()),
            ..Default::default()
        };
        assert_eq!(
            held_item(&pet).as_deref(),
            Some("holds Epic Combat Exp Boost")
        );
        assert!(render(&listings, &query, "hyperion", 0).is_none());
    }
}
