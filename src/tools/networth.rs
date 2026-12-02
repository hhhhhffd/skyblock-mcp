//! Networth, calculated by the local `skyblock-networth` service (Go, SkyHelper-Networth-Go).

use std::collections::HashMap;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use crate::{
    App,
    args::{SectionArgs, limit},
    format::{finish, matches, num, paged, strip_codes},
    profile::Profile,
};

/// Prices older than this are worth mentioning.
const STALE_PRICES_SECONDS: u64 = 600;

/// Categories read from one container of the member, and where it lies.
const CONTAINERS: [(&str, &str); 11] = [
    ("inventory", "/inventory/inv_contents"),
    ("enderchest", "/inventory/ender_chest_contents"),
    ("storage", "/inventory/backpack_contents"),
    ("personal_vault", "/inventory/personal_vault_contents"),
    ("armor", "/inventory/inv_armor"),
    ("equipment", "/inventory/equipment_contents"),
    ("accessories", "/inventory/bag_contents/talisman_bag"),
    ("fishing_bag", "/inventory/bag_contents/fishing_bag"),
    ("potion_bag", "/inventory/bag_contents/potion_bag"),
    ("quiver", "/inventory/bag_contents/quiver"),
    ("sacks_bag", "/inventory/bag_contents/sacks_bag"),
];

pub async fn run(app: &App, args: &SectionArgs) -> Result<String> {
    if args.section().is_none() {
        args.reject("the networth summary", &["query", "limit", "offset"])?;
    }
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
    let result = calculate_profile(app, &profile, args.force, &mut notes).await?;
    let bank = profile.data()["banking"]["balance"].as_f64();
    let purse = profile.member()["currencies"]["coin_purse"].as_f64();

    // Profiles with the inventory API off may still expose sacks, so check the main inventory.
    let inventory_hidden = profile.member()["inventory"]["inv_contents"].is_null();
    if inventory_hidden {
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
            "note: prices are {} minutes old, they could not be refreshed in time",
            age / 60
        ));
    }

    let header = profile.header();
    match args.section() {
        None if inventory_hidden && result["networth"].as_f64() == Some(0.0) => Ok(finish(vec![
            header,
            "networth unavailable: the inventory API is disabled and nothing else is visible"
                .into(),
        ])),
        None => {
            notes.extend(uncounted_note(profile.member()));
            Ok(render_summary(&header, &result, purse, bank, &notes))
        }
        Some(section) => {
            let name = match section.as_str() {
                "backpacks" => "storage",
                "vault" => "personal_vault",
                other => other,
            };
            if let Some(note) = section_note(name, profile.member(), &result) {
                notes.push(note);
            }
            render_section(&header, &result, &section, args, &notes)
        }
    }
}

/// Names the containers the summary cannot count, so that their absence is not read as empty.
/// A hidden inventory has its own note.
fn uncounted_note(member: &Value) -> Option<String> {
    if member["inventory"]["inv_contents"].is_null() {
        return None;
    }
    let hidden: Vec<&str> = CONTAINERS
        .iter()
        .filter(|(_, path)| member.pointer(path).is_none_or(Value::is_null))
        .map(|(section, _)| *section)
        .collect();
    (!hidden.is_empty()).then(|| {
        format!(
            "note: not available, value unknown: {} (inventory API disabled or never opened)",
            hidden.join(", ")
        )
    })
}

/// Explains an empty or short category, so it is not read as "owns nothing".
fn section_note(section: &str, member: &Value, result: &Value) -> Option<String> {
    if section == "pets" {
        let Some(pets) = member["pets_data"]["pets"].as_array() else {
            return Some("note: pet data is not available: its value is unknown, not zero".into());
        };
        let owned = pets.len();
        let priced: u64 = result["types"]["pets"]["items"]
            .as_array()?
            .iter()
            .map(|item| item["count"].as_u64().unwrap_or(1).max(1))
            .sum();
        return (priced < owned as u64).then(|| {
            format!("note: {priced} of {owned} pets listed, the rest have no known price")
        });
    }
    let (_, path) = CONTAINERS.iter().find(|(name, _)| *name == section)?;
    let missing = member.pointer(path).is_none_or(Value::is_null);
    missing.then(|| {
        format!("note: {section} is not available (inventory API disabled or never opened): its value is unknown, not zero")
    })
}

/// The service's answer for the profile, with the museum and the bank included. A museum that
/// cannot be read is noted in `notes` and its items are not counted.
async fn calculate_profile(
    app: &App,
    profile: &Profile,
    force: bool,
    notes: &mut Vec<String>,
) -> Result<Value> {
    let museum = match app.hypixel.museum(profile.id(), force).await {
        Ok(data) => data["members"][profile.player.uuid.as_str()].clone(),
        Err(error) => {
            notes.push(format!(
                "note: museum unavailable ({error:#}), museum items not counted"
            ));
            Value::Null
        }
    };
    let bank = profile.data()["banking"]["balance"].as_f64();
    let body = json!({
        "member": profile.member(),
        "museum": museum,
        "bank": bank.unwrap_or(0.0),
        "force": force,
    });
    calculate(app, &body).await
}

/// The total networth of the profile, as goals measure it.
pub async fn total(app: &App, profile: &Profile, force: bool) -> Result<f64> {
    let result = calculate_profile(app, profile, force, &mut Vec::new()).await?;
    result["networth"]
        .as_f64()
        .context("networth service returned no networth")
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
    // The inventory tool's names for the same places.
    let wanted = match section {
        "backpacks" => "storage",
        "vault" => "personal_vault",
        other => other,
    };
    let found = types
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(wanted));
    let Some((section, category)) = found else {
        let mut names: Vec<&str> = types.keys().map(String::as_str).collect();
        names.sort_unstable();
        bail!(
            "unknown networth section '{section}', valid: {}",
            names.join(", ")
        );
    };

    let query = args.query();
    let items: Vec<&Value> = category["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| {
            query.is_none_or(|q| item["name"].as_str().is_some_and(|name| matches(name, q)))
        })
        .collect();

    // A zero explained by a note ("not available", "no known price") is not a value.
    let total = if category["total"].as_f64() == Some(0.0) && !notes.is_empty() && items.is_empty()
    {
        "unknown".to_string()
    } else {
        amount(&category["total"])
    };
    let merged = merge(&items);
    let mut lines = vec![
        header.to_string(),
        format!("{section} total {total}, {} matching item(s)", merged.len()),
    ];
    let rows: Vec<String> = merged
        .iter()
        .enumerate()
        .map(|(rank, row)| {
            let copies = if row.count > 1 {
                format!(" x{}", row.count)
            } else {
                String::new()
            };
            let price = row.price.map_or_else(|| "?".to_string(), num);
            format!("{}. {}{copies} {price}", rank + 1, row.name)
        })
        .collect();
    // Notes come first so that the size limit cannot cut them.
    lines.extend(notes.iter().cloned());
    paged(&mut lines, &rows, args.offset, limit(args.limit, 10));
    Ok(finish(lines))
}

struct Row {
    name: String,
    count: u64,
    price: Option<f64>,
}

/// Joins entries of one name and unit price (stacks spread over many slots), most valuable first.
/// Differently upgraded gear differs in price and stays apart.
fn merge(items: &[&Value]) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut seen: HashMap<(String, i64), usize> = HashMap::new();
    for item in items {
        let name = strip_codes(item["name"].as_str().unwrap_or("?"));
        // Removed codes can leave double spaces before the star count.
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let count = item["count"].as_u64().unwrap_or(1).max(1);
        let price = item["price"].as_f64();
        let unit = price.map_or(-1, |p| (p / count as f64).round() as i64);
        match seen.get(&(name.clone(), unit)) {
            Some(&at) => {
                rows[at].count += count;
                rows[at].price = rows[at].price.zip(price).map(|(a, b)| a + b);
            }
            None => {
                seen.insert((name.clone(), unit), rows.len());
                rows.push(Row { name, count, price });
            }
        }
    }
    rows.sort_by(|a, b| b.price.unwrap_or(0.0).total_cmp(&a.price.unwrap_or(0.0)));
    rows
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
