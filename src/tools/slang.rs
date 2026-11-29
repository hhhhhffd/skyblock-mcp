//! Resolving player slang, and searches that understand it.

use anyhow::{Result, bail};

use crate::{
    App,
    format::{check_length, matches, squash},
    slang::{Glossary, distance},
    tools::{item, wiki},
};

/// The `slang` tool: what a word or abbreviation means.
pub async fn run(app: &App, query: &str) -> Result<String> {
    let query = query.trim();
    if squash(query).is_empty() {
        bail!("query must not be empty");
    }
    check_length("query", query)?;
    let glossary = Glossary::load(&app.config.data_dir).await?;
    if let Some(entry) = glossary.find(query) {
        return Ok(format!("'{query}' = {} (glossary)", entry.meaning));
    }
    if let Some(expanded) = glossary.expand(query) {
        return Ok(format!("'{query}' = {expanded} (glossary)"));
    }
    let mut lines: Vec<String> = query
        .split_whitespace()
        .filter_map(|word| {
            let entry = glossary.find(word)?;
            Some(format!("'{word}' = {} (glossary)", entry.meaning))
        })
        .collect();
    if let Some(title) = wiki::redirect(app, query).await? {
        lines.push(format!("'{query}' = {title} (wiki page of that name)"));
    }
    if lines.is_empty() {
        lines.push(format!("'{query}' is not a known term"));
        lines.extend(suggestions(&glossary, query));
        lines.push("try forum_search or wiki_search with it".into());
    }
    Ok(lines.join("\n"))
}

/// Which name search is running, to point to the right one when it finds nothing.
#[derive(Clone, Copy, PartialEq)]
pub enum Market {
    Items,
    Bazaar,
    Auctions,
}

/// Where else the item is traded, and names a typo away.
async fn hints(app: &App, market: Market, query: &str) -> Result<Vec<String>> {
    let items = app.hypixel.items(false).await?;
    let names = item::names(&items);
    let bazaar = app.hypixel.bazaar(false).await?;
    let on_bazaar = |id: &str| bazaar["products"].get(id).is_some();
    let named = |id: &str, name: &str| matches(name, query) || matches(id, query);
    let mut lines = Vec::new();
    let elsewhere = match market {
        Market::Auctions => names
            .iter()
            .filter(|(id, name)| on_bazaar(id) && named(id, name))
            .map(|(_, name)| name.as_str())
            .min()
            .map(|name| format!("{name} is traded on the bazaar: use the bazaar tool")),
        Market::Bazaar => names
            .iter()
            .filter(|(id, name)| !on_bazaar(id) && named(id, name))
            .map(|(_, name)| name.as_str())
            .min()
            .map(|name| format!("{name} is not a bazaar product: use the auctions tool")),
        Market::Items => None,
    };
    lines.extend(elsewhere);
    if lines.is_empty() {
        let wanted = squash(query);
        let mut close: Vec<(usize, &str)> = names
            .values()
            .filter_map(|name| {
                let typos = distance(&wanted, &squash(name));
                (wanted.len() >= 4 && typos <= 2).then_some((typos, name.as_str()))
            })
            .collect();
        close.sort_unstable();
        close.dedup();
        let close: Vec<&str> = close.iter().take(3).map(|(_, name)| *name).collect();
        if !close.is_empty() {
            lines.push(format!("similar item names: {}", close.join(", ")));
        }
    }
    Ok(lines)
}

/// Runs a name search that understands slang. `find` returns `None` when no name matches.
/// The glossary reading applies first, then the words as written (a real name may contain a term);
/// the wiki is asked only when both found nothing.
pub async fn search(
    app: &App,
    market: Market,
    query: &str,
    find: impl Fn(&str) -> Option<String>,
) -> Result<String> {
    check_length("query", query)?;
    let glossary = Glossary::load(&app.config.data_dir).await?;
    if let Some(name) = glossary.expand(query)
        && let Some(out) = find(&name)
    {
        return Ok(read_as(query, &name, &out));
    }
    if let Some(out) = find(query) {
        return Ok(out);
    }
    // A failed wiki lookup must not replace the plain "nothing found" answer.
    match wiki::redirect(app, query).await {
        Ok(Some(title)) => {
            // Pet pages are titled "<name> Pet", the items just "<name>".
            let name = title.strip_suffix(" Pet").unwrap_or(&title);
            if let Some(out) = find(name) {
                return Ok(read_as(query, name, &out));
            }
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(error = format!("{error:#}"), "slang lookup failed"),
    }
    let mut lines = vec![format!("nothing found for '{}'", query.trim())];
    // Known slang needs no guesses, only the news that this search has nothing under that name.
    let expanded = glossary.expand(query);
    match &expanded {
        Some(name) => lines.push(format!("it was understood as '{name}'")),
        None => lines.extend(suggestions(&glossary, query)),
    }
    let name = expanded.as_deref().unwrap_or(query);
    // Hints are extras: failing to load them must not hide the answer.
    match hints(app, market, name).await {
        Ok(hints) => lines.extend(hints),
        Err(error) => tracing::warn!(error = format!("{error:#}"), "search hints failed"),
    }
    bail!(lines.join("\n"))
}

/// The note telling the model how its words were understood.
pub fn read_as(query: &str, name: &str, out: &str) -> String {
    format!("read '{}' as '{name}'\n{out}", query.trim())
}

fn suggestions(glossary: &Glossary, query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .flat_map(|word| glossary.similar(word))
        .map(|e| format!("did you mean '{}' = {}?", e.term, e.meaning))
        .collect()
}
