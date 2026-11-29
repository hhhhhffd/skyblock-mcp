//! Search over active BIN auctions, including the upgrades on each listed item.

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, bail};
use serde_json::Value;
use tokio::task::JoinSet;

use crate::{
    App,
    args::{AuctionArgs, limit},
    cache::Cache,
    format::{finish, num, paged, squash, title},
    inventory::{self, Item},
};

const TTL: Duration = Duration::from_secs(60);
const PARALLEL_PAGES: usize = 8;
const MAX_PAGES: u64 = 500;
/// Upgrades printed per listing besides the ones asked for.
const UPGRADES_SHOWN: usize = 6;

#[derive(Debug, Default)]
pub struct Listing {
    name: String,
    tier: String,
    price: f64,
    /// Unix milliseconds.
    end: u64,
    /// SkyBlock id, the pet type for pets; empty when the item data cannot be read.
    id: String,
    stars: u32,
    /// Enchantments and other upgrades, most notable first.
    upgrades: Vec<String>,
}

pub struct Index {
    cache: Cache<Vec<Listing>>,
}

impl Index {
    pub fn new() -> Self {
        Self {
            cache: Cache::new(TTL),
        }
    }
}

pub async fn run(app: &Arc<App>, args: &AuctionArgs) -> Result<String> {
    if squash(&args.query).is_empty() {
        bail!("query must not be empty");
    }
    let listings = app
        .auctions
        .cache
        .get("bin", args.force, || fetch(app.clone()))
        .await?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .context("system clock is before 1970")?
        .as_millis() as u64;
    Ok(render(&listings, args, now))
}

/// Downloads every page and keeps the BIN listings, sorted by price.
async fn fetch(app: Arc<App>) -> Result<Vec<Listing>> {
    let first = app.hypixel.auction_page(0).await?;
    let pages = first["totalPages"]
        .as_u64()
        .context("auction response has no totalPages")?
        .min(MAX_PAGES);
    let mut listings = parse(&first);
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
            Err(error) if error.to_string().contains("Page not found") => {}
            Err(error) => return Err(error),
        }
    }
    listings.sort_by(|a, b| a.price.total_cmp(&b.price));
    Ok(listings)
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
                listing.stars = item.stars;
                listing.upgrades = upgrades(&item);
                listing.id = item.pet_type.unwrap_or(item.id);
            }
            Some(listing)
        })
        .collect()
}

/// Named upgrades first, then ultimate enchantments, then the rest by level.
fn upgrades(item: &Item) -> Vec<String> {
    let mut all = item.upgrades.clone();
    let (ultimate, normal): (Vec<_>, Vec<_>) = item
        .enchantments
        .iter()
        .partition(|(id, _)| id.starts_with("ultimate_"));
    all.extend(
        ultimate
            .into_iter()
            .chain(normal)
            .map(|(id, level)| format!("{} {level}", title(id))),
    );
    all
}

/// Whether the upgrade satisfies a wanted term. A term ending in a level must match it exactly,
/// so "sharpness 1" does not accept "Sharpness 10".
fn satisfies(upgrade: &str, wanted: &str) -> bool {
    if wanted.ends_with(|c: char| c.is_ascii_digit()) {
        squash(upgrade).ends_with(&squash(wanted))
    } else {
        squash(upgrade).contains(&squash(wanted))
    }
}

fn render(listings: &[Listing], args: &AuctionArgs, now: u64) -> String {
    let query = squash(&args.query);
    let wanted: Vec<&str> = args
        .with
        .as_deref()
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .collect();
    let mut found: Vec<&Listing> = listings
        .iter()
        .filter(|l| {
            l.end > now
                && (squash(&l.name).contains(&query) || squash(&l.id).contains(&query))
                && args.min_stars.is_none_or(|min| l.stars >= min)
                && wanted
                    .iter()
                    .all(|w| l.upgrades.iter().any(|u| satisfies(u, w)))
        })
        .collect();
    // "golden_dragon" means the pet, not the skins and fragments that contain those words.
    let is_exact = |l: &&Listing| squash(&l.id) == query;
    let mut related = 0;
    if found.iter().any(is_exact) {
        let total = found.len();
        found.retain(is_exact);
        related = total - found.len();
    }
    let Some(lowest) = found.first() else {
        return format!(
            "no active BIN auction matches '{}' with these filters",
            args.query
        );
    };
    let mut lines = vec![format!(
        "{} BIN match(es), lowest {} ({})",
        found.len(),
        num(lowest.price),
        lowest.name
    )];
    if related > 0 {
        lines.push(format!(
            "exact id matches only; {related} other listing(s) merely contain the text"
        ));
    }
    let rows: Vec<String> = found.iter().map(|l| row(l, &wanted, now)).collect();
    paged(&mut lines, &rows, args.offset, limit(args.limit, 10));
    finish(lines)
}

fn row(listing: &Listing, wanted: &[&str], now: u64) -> String {
    let mut line = format!("{} | {} {}", num(listing.price), listing.name, listing.tier);
    if listing.stars > 0 {
        line.push_str(&format!(" | stars {}", listing.stars));
    }
    let (asked, other): (Vec<&String>, Vec<&String>) = listing
        .upgrades
        .iter()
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
            min_stars: None,
            limit: None,
            offset: 0,
            force: false,
        }
    }

    #[test]
    fn lists_active_bins_matching_the_query() {
        let page = json!({"auctions": [
            {"item_name": "Hyperion", "tier": "LEGENDARY", "bin": true, "starting_bid": 900000000, "end": 120000},
            {"item_name": "Hyperion", "bin": false, "starting_bid": 1, "end": 120000},
            {"item_name": "Heroic Hyperion", "bin": true, "starting_bid": 800000000, "end": 0}
        ]});
        let out = render(&parse(&page), &args("hyperion"), 60_000);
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
        let out = render(&listings, &query, 0);
        assert!(out.starts_with("1 BIN match(es), lowest 2"), "{out}");
        assert!(out.contains("stars 5 | ether transmission, Sharpness 1"));
        assert_eq!(duration(100_000_000), "1d 3h");
    }
}
