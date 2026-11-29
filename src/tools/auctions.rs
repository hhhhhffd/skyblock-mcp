//! Search over active BIN auctions.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use tokio::task::JoinSet;

use crate::{
    App,
    args::{SearchArgs, limit},
    cache::Cache,
    format::{finish, num},
};

const TTL: Duration = Duration::from_secs(60);
const PARALLEL_PAGES: usize = 8;
const MAX_PAGES: u64 = 500;

#[derive(Debug)]
pub struct Listing {
    name: String,
    tier: String,
    price: f64,
    /// Unix milliseconds.
    end: u64,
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

pub async fn run(app: &std::sync::Arc<App>, args: &SearchArgs) -> Result<String> {
    if args.query.trim().is_empty() {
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
async fn fetch(app: std::sync::Arc<App>) -> Result<Vec<Listing>> {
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
            tasks.spawn(async move { app.hypixel.auction_page(page).await });
            next += 1;
        }
        let Some(done) = tasks.join_next().await else {
            break;
        };
        match done.context("auction download task failed")? {
            Ok(page) => listings.extend(parse(&page)),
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
            Some(Listing {
                name: a["item_name"].as_str()?.to_string(),
                tier: a["tier"].as_str().unwrap_or("?").to_string(),
                price: a["starting_bid"].as_f64()?,
                end: a["end"].as_u64()?,
            })
        })
        .collect()
}

fn render(listings: &[Listing], args: &SearchArgs, now: u64) -> String {
    let query = args.query.trim().to_lowercase();
    let found: Vec<&Listing> = listings
        .iter()
        .filter(|l| l.end > now && l.name.to_lowercase().contains(&query))
        .collect();
    let Some(lowest) = found.first() else {
        return format!("no active BIN auction matches '{}'", args.query);
    };
    let mut lines = vec![format!(
        "{} BIN match(es), lowest {} ({})",
        found.len(),
        num(lowest.price),
        lowest.name
    )];
    for listing in found.iter().skip(args.offset).take(limit(args.limit, 10)) {
        lines.push(format!(
            "{} | {} {} | ends in {}m",
            num(listing.price),
            listing.name,
            listing.tier,
            (listing.end - now) / 60_000
        ));
    }
    finish(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lists_active_bins_matching_the_query() {
        let page = json!({"auctions": [
            {"item_name": "Hyperion", "tier": "LEGENDARY", "bin": true, "starting_bid": 900000000, "end": 120000},
            {"item_name": "Hyperion", "bin": false, "starting_bid": 1, "end": 120000},
            {"item_name": "Heroic Hyperion", "bin": true, "starting_bid": 800000000, "end": 0}
        ]});
        let args = SearchArgs {
            query: "hyperion".into(),
            limit: None,
            offset: 0,
            force: false,
        };
        let out = render(&parse(&page), &args, 60_000);
        assert_eq!(
            out,
            "1 BIN match(es), lowest 900M (Hyperion)\n900M | Hyperion LEGENDARY | ends in 1m"
        );
    }
}
