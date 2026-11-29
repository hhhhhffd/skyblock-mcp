//! Networth, calculated by the local `skyblock-networth` service (Go, SkyHelper-Networth-Go).

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use crate::{
    App,
    args::{SectionArgs, limit},
    format::{finish, num},
    profile::Profile,
};

/// Prices older than this are worth mentioning.
const STALE_PRICES_SECONDS: u64 = 600;

pub async fn run(app: &App, args: &SectionArgs) -> Result<String> {
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    if profile.member().is_null() {
        bail!("no member data for {} in this profile", profile.player.name);
    }

    let mut notes = Vec::new();
    let museum = match app.hypixel.museum(profile.id(), args.force).await {
        Ok(data) => data["members"][profile.player.uuid.as_str()].clone(),
        Err(error) => {
            notes.push(format!(
                "note: museum unavailable ({error:#}), museum items not counted"
            ));
            Value::Null
        }
    };
    let bank = profile.data()["banking"]["balance"].as_f64();
    let purse = profile.member()["currencies"]["coin_purse"].as_f64();

    let body = json!({
        "member": profile.member(),
        "museum": museum,
        "bank": bank.unwrap_or(0.0),
        "force": args.force,
    });
    let result = calculate(app, &body).await?;
    if profile.member()["inventory"].is_null() {
        notes.push(
            "note: inventory API is disabled, stored items are not counted: the total is far too low"
                .into(),
        );
    }
    if let Some(age) = result["pricesAgeSeconds"]
        .as_u64()
        .filter(|&age| age > STALE_PRICES_SECONDS)
    {
        notes.push(format!(
            "note: prices are {} minutes old, refreshing them failed",
            age / 60
        ));
    }

    let header = profile.header();
    match args
        .section
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => Ok(render_summary(&header, &result, purse, bank, &notes)),
        Some(section) => render_section(&header, &result, section, args, &notes),
    }
}

async fn calculate(app: &App, body: &Value) -> Result<Value> {
    let url = format!("{}/networth", app.config.networth_url);
    let response = app
        .http
        .post(&url)
        .json(body)
        .send()
        .await
        .map_err(|error| {
            anyhow!(
                "networth service unreachable at {url}, start skyblock-networth or set NETWORTH_URL ({})",
                error.without_url()
            )
        })?;
    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        bail!("networth service error {status}: {}", text.trim());
    }
    response
        .json()
        .await
        .context("networth service returned invalid JSON")
}

fn render_summary(
    header: &str,
    result: &Value,
    purse: Option<f64>,
    bank: Option<f64>,
    notes: &[String],
) -> String {
    let mut lines = vec![
        header.to_string(),
        format!(
            "networth {}, unsoulbound {}, non-cosmetic {}",
            amount(&result["networth"]),
            amount(&result["unsoulbound"]),
            amount(&result["nonCosmetic"]),
        ),
    ];
    // The service adds purse and bank to the networth but does not list them as categories.
    let purse = purse.map_or("purse unknown".to_string(), |p| {
        format!("purse {} (in networth)", num(p))
    });
    let bank = bank.map_or("bank not included (no banking data)".to_string(), |b| {
        format!("bank {} (in networth)", num(b))
    });
    lines.push(format!("{purse}, {bank}"));
    lines.extend(
        categories(result)
            .into_iter()
            .map(|(name, total)| format!("{name} {}", num(total))),
    );
    lines.extend(notes.iter().cloned());
    finish(lines)
}

fn render_section(
    header: &str,
    result: &Value,
    section: &str,
    args: &SectionArgs,
    notes: &[String],
) -> Result<String> {
    let types = result["types"]
        .as_object()
        .context("networth service returned no categories")?;
    let Some(category) = types.get(section) else {
        let mut names: Vec<&str> = types.keys().map(String::as_str).collect();
        names.sort_unstable();
        bail!(
            "unknown networth section '{section}', valid: {}",
            names.join(", ")
        );
    };

    let query = args
        .query
        .as_deref()
        .map(|q| q.trim().to_lowercase())
        .filter(|q| !q.is_empty());
    let items: Vec<&Value> = category["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| {
            query.as_ref().is_none_or(|q| {
                item["name"]
                    .as_str()
                    .is_some_and(|name| name.to_lowercase().contains(q))
            })
        })
        .collect();

    let mut lines = vec![
        header.to_string(),
        format!(
            "{section} total {}, {} matching item(s)",
            amount(&category["total"]),
            items.len(),
        ),
    ];
    for (rank, item) in items
        .iter()
        .enumerate()
        .skip(args.offset)
        .take(limit(args.limit, 10))
    {
        let name = item["name"].as_str().unwrap_or("?");
        let count = item["count"].as_u64().unwrap_or(1);
        let price = amount(&item["price"]);
        let copies = if count > 1 {
            format!(" x{count}")
        } else {
            String::new()
        };
        lines.push(format!("{}. {name}{copies} {price}", rank + 1));
    }
    lines.extend(notes.iter().cloned());
    Ok(finish(lines))
}

/// Non-empty categories, largest total first.
fn categories(result: &Value) -> Vec<(&str, f64)> {
    let mut list: Vec<(&str, f64)> = result["types"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, category)| {
            let total = category["total"].as_f64()?;
            (total > 0.0).then_some((name.as_str(), total))
        })
        .collect();
    list.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
    list
}

/// A number from the service, or `?` when it is missing.
fn amount(value: &Value) -> String {
    value.as_f64().map_or_else(|| "?".to_string(), num)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "networth": 3000.0,
            "unsoulbound": 2500.0,
            "nonCosmetic": 2900.0,
            "types": {
                "storage": {"total": 1000.0, "items": [
                    {"name": "Hyperion", "price": 900.0, "count": 1},
                    {"name": "Enchanted Diamond", "price": 100.0, "count": 4},
                ]},
                "armor": {"total": 2000.0, "items": []},
                "quiver": {"total": 0.0, "items": []},
            }
        })
    }

    #[test]
    fn summarizes_categories_largest_first() {
        let out = render_summary("Mango @ Peach (normal)", &sample(), Some(10.0), None, &[]);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "Mango @ Peach (normal)");
        assert_eq!(lines[1], "networth 3k, unsoulbound 2.5k, non-cosmetic 2.9k");
        assert_eq!(
            lines[2],
            "purse 10 (in networth), bank not included (no banking data)"
        );
        assert_eq!(lines[3], "armor 2k");
        assert_eq!(lines[4], "storage 1k");
        assert_eq!(lines.len(), 5);
    }

    #[test]
    fn lists_section_items_with_query_and_offset() {
        let args = SectionArgs {
            player: None,
            profile: None,
            section: Some("storage".into()),
            query: Some("DIAMOND".into()),
            limit: None,
            offset: 0,
            force: false,
        };
        let out = render_section("H", &sample(), "storage", &args, &[]).unwrap();
        assert_eq!(
            out.lines().nth(1),
            Some("storage total 1k, 1 matching item(s)")
        );
        assert_eq!(out.lines().nth(2), Some("1. Enchanted Diamond x4 100"));

        let err = render_section("H", &sample(), "nope", &args, &[]).unwrap_err();
        assert!(err.to_string().contains("valid: armor, quiver, storage"));
    }
}
