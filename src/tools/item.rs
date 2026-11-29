//! Item reference data from Hypixel resources.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{
    App,
    args::{SearchArgs, limit},
    format::{finish, num, strip_codes, title},
};

pub async fn run(app: &App, args: &SearchArgs) -> Result<String> {
    let data = app.hypixel.items(args.force).await?;
    render(&data, args)
}

/// Item id to display name, from the items resource.
pub fn names(items: &Value) -> HashMap<&str, String> {
    items["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| Some((i["id"].as_str()?, strip_codes(i["name"].as_str()?))))
        .collect()
}

fn render(data: &Value, args: &SearchArgs) -> Result<String> {
    let items = data["items"]
        .as_array()
        .context("items response has no items")?;
    let query = args.query.trim().to_lowercase();
    if query.is_empty() {
        bail!("query must not be empty");
    }
    let name = |i: &Value| strip_codes(i["name"].as_str().unwrap_or_default());
    let exact = |i: &Value| {
        name(i).to_lowercase() == query
            || i["id"]
                .as_str()
                .is_some_and(|id| id.to_lowercase() == query)
    };
    let mut found: Vec<&Value> = items
        .iter()
        .filter(|i| {
            name(i).to_lowercase().contains(&query)
                || i["id"]
                    .as_str()
                    .is_some_and(|id| id.to_lowercase().contains(&query))
        })
        .collect();
    if found.is_empty() {
        bail!("no item matches '{}'", args.query);
    }
    found.sort_by_key(|i| (!exact(i), name(i)));

    let mut lines = vec![format!("{} match(es)", found.len())];
    for item in found.iter().skip(args.offset).take(limit(args.limit, 10)) {
        let mut line = format!(
            "{} [{}] {}",
            name(item),
            item["id"].as_str().unwrap_or("?"),
            item["tier"].as_str().unwrap_or("COMMON"),
        );
        if let Some(category) = item["category"].as_str() {
            line.push_str(&format!(" {category}"));
        }
        if let Some(price) = item["npc_sell_price"].as_f64() {
            line.push_str(&format!(", npc sell {}", num(price)));
        }
        if let Some(stats) = item["stats"].as_object() {
            let stats: Vec<_> = stats
                .iter()
                .filter_map(|(k, v)| Some(format!("{} {}", title(k), num(v.as_f64()?))))
                .collect();
            line.push_str(&format!(", {}", stats.join(", ")));
        }
        lines.push(line);
    }
    Ok(finish(lines))
}
