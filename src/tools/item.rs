//! Item reference data from Hypixel resources.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{
    App,
    args::{SearchArgs, check_text, limit},
    format::{finish, matches, num, paged, squash, strip_codes, title},
    tools::slang::{self, Market},
};

pub async fn run(app: &App, args: &SearchArgs) -> Result<String> {
    check_text("query", &args.query, r#"{"query": "enchanted diamond"}"#)?;
    let data = app.hypixel.items(args.force).await?;
    if squash(&args.query).is_empty() {
        bail!("query must not be empty");
    }
    let all = data["items"]
        .as_array()
        .context("items response has no items")?;
    // The note is an extra: failing to build it must not hide the search result.
    let note = slang::pet_note(app, &args.query)
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(error = format!("{error:#}"), "pet lookup failed");
            None
        });
    // A pet's skins are not the pet: they are listed only when the query asks for a skin.
    let exclude_skins = note.is_some() && !args.query.to_lowercase().contains("skin");
    let found = slang::search(app, Market::Items, &args.query, |query| {
        render(all, query, args, exclude_skins)
    })
    .await;
    match (note, found) {
        (Some(note), Ok(out)) => Ok(format!("{note}\n{out}")),
        // Only an empty search is answered by the note alone; other failures stay visible.
        (Some(note), Err(error)) if error.to_string().starts_with("nothing found") => Ok(note),
        (_, found) => found,
    }
}

/// Whether the name starts with the query, or one of its words does. Ranks "Ender Pearl" above
/// "Tender Wood" for "ender". `|` separates alternatives, as in `matches`.
fn starts_word(name: &str, query: &str) -> bool {
    query
        .split('|')
        .map(squash)
        .filter(|q| !q.is_empty())
        .any(|q| {
            squash(name).starts_with(&q)
                || name
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|word| squash(word).starts_with(&q))
        })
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

/// `None` when no item matches.
fn render(items: &[Value], query: &str, args: &SearchArgs, exclude_skins: bool) -> Option<String> {
    let name = |i: &Value| strip_codes(i["name"].as_str().unwrap_or_default());
    let id = |i: &Value| i["id"].as_str().unwrap_or_default().to_string();
    let wanted = squash(query);
    let exact = |i: &Value| squash(&name(i)) == wanted || squash(&id(i)) == wanted;
    let mut found: Vec<&Value> = items
        .iter()
        .filter(|i| !(exclude_skins && id(i).starts_with("PET_SKIN_")))
        .filter(|i| matches(&name(i), query) || matches(&id(i), query))
        .collect();
    if found.is_empty() {
        return None;
    }
    found.sort_by_key(|i| (!exact(i), !starts_word(&name(i), query), name(i)));

    let mut lines = vec![format!("{} match(es)", found.len())];
    let mut rows = Vec::new();
    for item in &found {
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
        rows.push(line);
    }
    paged(&mut lines, &rows, args.offset, limit(args.limit, 10));
    Some(finish(lines))
}
