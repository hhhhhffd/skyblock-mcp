//! The `watch` tool: creates, lists and cancels the conditions the server checks in the background.

use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Context, Result, bail};

use crate::{
    App,
    args::{AuctionArgs, WatchArgs, check_text, latin},
    config::Webhook,
    format::{check_length, finish},
    profile::Profile,
    tools::{
        auctions::{self, check_filters},
        bazaar::{self, Side},
        calendar::{self, now_secs, span},
        item,
        slang::{self, Market},
    },
    watch::{Target, Tick, Watch, check},
};

const DEFAULT_HOURS: u64 = 168;
const MAX_HOURS: u64 = 720;
const DEFAULT_MINUTES_BEFORE: i64 = 5;
const MAX_MINUTES_BEFORE: i64 = 1440;

pub async fn run(app: &Arc<App>, args: &WatchArgs) -> Result<String> {
    let now = now_secs()?;
    match args.action.trim() {
        "create" => create(app, args, now).await,
        "list" => {
            reject(args, "list", &[])?;
            list(app, now)
        }
        "cancel" => {
            reject(args, "cancel", &["id"])?;
            let id = args
                .id
                .context("cancel needs id, as listed by action list")?;
            app.watches.cancel(id, now)?;
            Ok(format!("watch #{id} cancelled"))
        }
        other => bail!("action must be create, list or cancel, not '{other}'"),
    }
}

/// Rejects the arguments that do not apply to the action or kind: they would be silently ignored.
fn reject(args: &WatchArgs, what: &str, allowed: &[&str]) -> Result<()> {
    let given = [
        ("kind", args.kind.is_some()),
        ("id", args.id.is_some()),
        ("item", args.item.is_some()),
        ("min_sell", args.min_sell.is_some()),
        ("max_buy", args.max_buy.is_some()),
        ("amount", args.amount.is_some()),
        ("with", args.with.is_some()),
        ("rarity", args.rarity.is_some()),
        ("min_stars", args.min_stars.is_some()),
        ("quality", args.quality.is_some()),
        ("floor", args.floor.is_some()),
        ("max_price", args.max_price.is_some()),
        ("slots", args.slots.is_some()),
        ("event", args.event.is_some()),
        ("minutes_before", args.minutes_before.is_some()),
        ("player", args.player.is_some()),
        ("profile", args.profile.is_some()),
        ("repeat", args.repeat),
        ("expires_hours", args.expires_hours.is_some()),
    ];
    for (name, set) in given {
        if set && !allowed.contains(&name) {
            bail!("{name} does not apply to {what}");
        }
    }
    Ok(())
}

/// The arguments a kind of watch takes, besides the common `repeat` and `expires_hours`.
fn kind_args(kind: &str) -> Result<&'static [&'static str]> {
    Ok(match kind {
        "bazaar" => &["kind", "item", "min_sell", "max_buy", "amount"],
        "auction" => &[
            "kind",
            "item",
            "with",
            "rarity",
            "min_stars",
            "quality",
            "floor",
            "max_price",
        ],
        "forge" => &["kind", "slots", "minutes_before", "player", "profile"],
        "event" => &["kind", "event", "minutes_before"],
        "my_auctions" => &["kind", "player"],
        other => bail!("unknown kind '{other}', use bazaar, auction, forge, event or my_auctions"),
    })
}

async fn create(app: &Arc<App>, args: &WatchArgs, now: i64) -> Result<String> {
    let kind = args.kind.as_deref().unwrap_or_default().trim();
    if kind.is_empty() {
        bail!("kind is required for create: bazaar, auction, forge, event or my_auctions");
    }
    let mut allowed = kind_args(kind)?.to_vec();
    allowed.extend(["repeat", "expires_hours"]);
    reject(args, &format!("a {kind} watch"), &allowed)?;
    if matches!(
        app.config.webhook,
        Webhook::Sse {
            webhook_secret: None
        }
    ) {
        bail!(
            "watch create needs the server to deliver events: WEBHOOK_SECRET_PATH (the SSE \
             webhook) or WEBHOOK_MODE=discord must be set"
        );
    }
    let hours = args.expires_hours.unwrap_or(DEFAULT_HOURS);
    if !(1..=MAX_HOURS).contains(&hours) {
        bail!("expires_hours must be from 1 to {MAX_HOURS}");
    }
    let target = match kind {
        "bazaar" => bazaar_target(app, args).await?,
        "auction" => auction_target(app, args, now).await?,
        "forge" => forge_target(app, args).await?,
        "event" => event_target(args, now)?,
        _ => sales_target(app, args).await?,
    };
    let watch = Watch {
        id: 0,
        created: now,
        expires: now + hours as i64 * 3600,
        repeat: args.repeat,
        target,
        met: false,
        seen: Vec::new(),
        listed: BTreeMap::new(),
        pending: BTreeMap::new(),
        synced: false,
    };
    // The check validates the target against live data and gives the current state. Its state is
    // kept only for my_auctions: the lots sold before creation must not fire. Other kinds fire at
    // the first check when the condition already holds.
    let mut probe = watch.clone();
    let checked = check(app, &Tick::default(), &mut probe, now).await?;
    let is_sales = matches!(watch.target, Target::Sales { .. });
    let watch = if is_sales { probe } else { watch };
    let describe = watch.target.describe();
    let id = app.watches.add(now, watch)?;
    let note = if checked.fired.is_empty() {
        String::new()
    } else {
        "; the condition holds already, so it fires at the next check".to_string()
    };
    let repeat = if args.repeat { "repeats" } else { "fires once" };
    Ok(format!(
        "watch #{id} created: {describe}\nnow: {}{note}\n{repeat}, expires in {}",
        checked.summary,
        span(hours as i64 * 3600)
    ))
}

async fn bazaar_target(app: &Arc<App>, args: &WatchArgs) -> Result<Target> {
    let item = args.item.as_deref().unwrap_or_default();
    check_text(
        "item",
        item,
        r#"{"item": "enchanted diamond", "min_sell": 100}"#,
    )?;
    let (side, price) = match (args.min_sell, args.max_buy) {
        (Some(price), None) => (Side::InstaSell, price),
        (None, Some(price)) => (Side::InstaBuy, price),
        _ => bail!("a bazaar watch needs exactly one of min_sell or max_buy"),
    };
    if !(price.is_finite() && price > 0.0) {
        bail!("the price must be a positive number of coins per item");
    }
    let amount = args.amount.unwrap_or(1);
    if amount == 0 {
        bail!("amount must be at least 1");
    }
    let data = app.hypixel.bazaar(false).await?;
    let items = app.hypixel.items(false).await?;
    let products = data["products"]
        .as_object()
        .context("bazaar response has no products")?;
    let names = item::names(&items);
    let Some(located) = slang::locate(app, item, |query| {
        bazaar::names_product(products, &names, query).then_some(())
    })
    .await?
    else {
        bail!(slang::not_found(app, Market::Bazaar, item).await?);
    };
    let product = bazaar::watched_product(products, &names, &located.query)?;
    let name = names
        .get(product.as_str())
        .map_or_else(|| product.clone(), |name| name.to_string());
    Ok(Target::Bazaar {
        product,
        name,
        side,
        price,
        amount,
    })
}

async fn auction_target(app: &Arc<App>, args: &WatchArgs, now: i64) -> Result<Target> {
    let item = args.item.as_deref().unwrap_or_default();
    check_text(
        "item",
        item,
        r#"{"item": "aspect of the void", "max_price": 5000000}"#,
    )?;
    let max_price = args
        .max_price
        .context("an auction watch needs max_price, the most coins it may cost")?;
    if !(max_price.is_finite() && max_price > 0.0) {
        bail!("max_price must be a positive number of coins");
    }
    let with = args.with.clone().unwrap_or_default();
    check_length("with", &with)?;
    latin("with", &with)?;
    let mut search = AuctionArgs {
        query: item.to_string(),
        with: args.with.clone(),
        rarity: args.rarity.clone(),
        min_stars: args.min_stars,
        quality: args.quality,
        floor: args.floor.clone(),
        limit: None,
        offset: 0,
        force: false,
    };
    check_filters(&search)?;
    let bin = auctions::listings(app, false).await?;
    let listings = &bin.listings;
    let now_ms = now as u64 * 1000;
    let Some(located) = slang::locate(app, item, |query| {
        auctions::is_named(listings, args.rarity.as_deref(), query, now_ms).then_some(())
    })
    .await?
    else {
        bail!(slang::not_found(app, Market::Auctions, item).await?);
    };
    // The watch follows one exact item from now on: a name that is only part of another item's
    // name must not match that item's listings.
    let items = app.hypixel.items(false).await?;
    let names = item::names(&items);
    let (id, rarity) = auctions::exact_item(
        listings,
        &names,
        &located.query,
        args.rarity.as_deref(),
        now_ms,
    )?;
    auctions::check_with(listings, &id, args.with.as_deref(), now_ms)?;
    search.query = id;
    search.rarity = rarity;
    Ok(Target::Auction {
        args: search,
        max_price,
    })
}

async fn forge_target(app: &Arc<App>, args: &WatchArgs) -> Result<Target> {
    let all = match args.slots.as_deref().map(str::trim).unwrap_or("any") {
        "any" => false,
        "all" => true,
        other => bail!("slots must be any or all, not '{other}'"),
    };
    let minutes_before = lead_minutes(args, 0)?;
    let profile =
        Profile::load(app, args.player.as_deref(), args.profile.as_deref(), false).await?;
    Ok(Target::Forge {
        player: profile.player.uuid.clone(),
        profile: profile.id().to_string(),
        all,
        minutes_before,
    })
}

/// `minutes_before` of a new watch, or the default of its kind.
fn lead_minutes(args: &WatchArgs, default: i64) -> Result<i64> {
    let minutes = args.minutes_before.unwrap_or(default);
    if !(0..=MAX_MINUTES_BEFORE).contains(&minutes) {
        bail!("minutes_before must be from 0 to {MAX_MINUTES_BEFORE}");
    }
    Ok(minutes)
}

fn event_target(args: &WatchArgs, now: i64) -> Result<Target> {
    let event = args.event.as_deref().unwrap_or_default();
    check_text("event", event, r#"{"event": "Dark Auction"}"#)?;
    let minutes_before = lead_minutes(args, DEFAULT_MINUTES_BEFORE)?;
    let Some(occurrence) = calendar::next_occurrence(event, now) else {
        bail!(
            "unknown event '{event}', use one of: {}",
            calendar::event_names().collect::<Vec<_>>().join(", ")
        );
    };
    check_lead(occurrence.name, minutes_before)?;
    Ok(Target::Event {
        name: occurrence.name.to_string(),
        minutes_before,
    })
}

/// An hourly event's occurrences are an hour apart, so a lead of an hour or more would cover several
/// of them at once.
fn check_lead(name: &str, minutes_before: i64) -> Result<()> {
    if calendar::is_hourly(name) && minutes_before >= 60 {
        bail!("{name} starts every hour: minutes_before must be below 60");
    }
    Ok(())
}

async fn sales_target(app: &Arc<App>, args: &WatchArgs) -> Result<Target> {
    let query = args
        .player
        .as_deref()
        .map(str::trim)
        .filter(|player| !player.is_empty())
        .unwrap_or(app.config.ign.as_str());
    let player = app.hypixel.player(query).await?;
    Ok(Target::Sales {
        player: player.uuid.clone(),
        name: player.name.clone(),
    })
}

fn list(app: &Arc<App>, now: i64) -> Result<String> {
    let watches = app.watches.active(now);
    if watches.is_empty() {
        return Ok("no active watches".to_string());
    }
    let lines: Vec<String> = watches
        .iter()
        .map(|watch| {
            format!(
                "#{} {} | {} | expires in {}",
                watch.id,
                watch.target.describe(),
                if watch.repeat {
                    "repeats"
                } else {
                    "fires once"
                },
                span(watch.expires - now)
            )
        })
        .collect();
    Ok(finish(lines))
}

#[cfg(test)]
mod tests {
    use super::check_lead;

    #[test]
    fn hourly_events_take_a_lead_below_an_hour() {
        assert!(check_lead("Dark Auction", 59).is_ok());
        assert!(check_lead("Dark Auction", 60).is_err());
        assert!(check_lead("Spooky Festival", 1440).is_ok());
    }
}
