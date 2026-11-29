//! Resolving player slang, and searches that understand it.

use anyhow::{Result, bail};
use serde_json::Value;

use crate::{
    App,
    args::required,
    format::{check_length, matches, squash, title},
    slang::{Glossary, distance},
    tools::{auctions::split_rarity, item, wiki},
};

/// The `slang` tool: what a word or abbreviation means.
pub async fn run(app: &App, query: &str) -> Result<String> {
    required("query", query, r#"{"query": "edrag"}"#)?;
    let query = query.trim();
    if squash(query).is_empty() {
        bail!("query must not be empty");
    }
    check_length("query", query)?;
    let glossary = with_item_names(app, Glossary::load(&app.config.data_dir).await?).await;
    if glossary.is_item_name(query) {
        return Ok(format!("'{query}' is an item name, not slang"));
    }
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
        lines.extend(script_hint(query).map(str::to_string));
        lines.push("try forum_search or wiki_search with it".into());
    }
    Ok(lines.join("\n"))
}

/// The glossary for `query`. The item list is only needed when the query holds slang.
pub async fn glossary(app: &App, query: &str) -> Result<Glossary> {
    let glossary = Glossary::load(&app.config.data_dir).await?;
    Ok(match glossary.expand(query) {
        Some(_) => with_item_names(app, glossary).await,
        None => glossary,
    })
}

/// Teaches the glossary the real item names. Without them slang still works, so a failure to load
/// them is only logged.
async fn with_item_names(app: &App, glossary: Glossary) -> Glossary {
    match app.hypixel.items(false).await {
        Ok(items) => glossary.with_item_names(item::names(&items).values().map(String::as_str)),
        Err(error) => {
            tracing::warn!(error = format!("{error:#}"), "item names unavailable");
            glossary
        }
    }
}

/// A note that `query` names a pet, which the item list does not have; `None` otherwise.
pub async fn pet_note(app: &App, query: &str) -> Result<Option<String>> {
    let glossary = glossary(app, query).await?;
    let name = glossary.expand(query).unwrap_or_else(|| query.to_string());
    let name = split_rarity(&name).map_or(name.as_str(), |(_, rest)| rest);
    let pets = app.neu.constants("pets.json").await?;
    Ok(pet_named(&pets, name).map(|pet| {
        format!(
            "{pet} is a pet: pets are not in the item list. Prices: auctions; the owner's: pets"
        )
    }))
}

/// The display name of the pet type called `name`.
fn pet_named(pets: &Value, name: &str) -> Option<String> {
    let wanted = squash(name);
    pets["pet_types"].as_object()?.keys().find_map(|id| {
        let shown = pets["id_to_display_name"][id]
            .as_str()
            .map_or_else(|| title(id), str::to_string);
        (squash(&shown) == wanted || squash(id) == wanted).then_some(shown)
    })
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
    // An exact name first: a query "Ender Dragon" must not point at "Neon BlueEnder Dragon".
    let wanted = squash(query);
    let mut lines = Vec::new();
    let elsewhere = match market {
        Market::Auctions => names
            .iter()
            .filter(|(id, name)| on_bazaar(id) && named(id, name))
            .map(|(_, name)| name.as_str())
            .min_by_key(|name| (squash(name) != wanted, *name))
            .map(|name| format!("{name} is traded on the bazaar: use the bazaar tool")),
        Market::Bazaar => {
            let pets = app.neu.constants("pets.json").await?;
            match pet_named(&pets, query) {
                Some(pet) => Some(format!(
                    "{pet} is a pet, not a bazaar product: use the auctions tool"
                )),
                None => names
                    .iter()
                    .filter(|(id, name)| !on_bazaar(id) && named(id, name))
                    .map(|(_, name)| name.as_str())
                    .min_by_key(|name| (squash(name) != wanted, *name))
                    .map(|name| format!("{name} is not a bazaar product: use the auctions tool")),
            }
        }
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
    let glossary = with_item_names(app, Glossary::load(&app.config.data_dir).await?).await;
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
    lines.extend(script_hint(query).map(str::to_string));
    // Known slang needs no guesses, only the news that this search has nothing under that name.
    let expanded = glossary.expand(query);
    match &expanded {
        Some(name) => lines.push(format!("it was understood as '{name}'")),
        None if glossary.is_item_name(query) => {}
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

/// Item names and slang are in Latin letters, so a query in another script can only match nothing.
pub fn script_hint(query: &str) -> Option<&'static str> {
    query
        .chars()
        .any(|c| ('\u{0400}'..='\u{04ff}').contains(&c))
        .then_some("write the query in Latin letters: item names and slang are in English, Cyrillic is not understood")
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recognizes_pet_names() {
        let pets = json!({
            "pet_types": {"ENDER_DRAGON": "COMBAT", "TYRANNOSAURUS": "COMBAT"},
            "id_to_display_name": {"TYRANNOSAURUS": "T-Rex"}
        });
        assert_eq!(
            pet_named(&pets, "ender dragon").as_deref(),
            Some("Ender Dragon")
        );
        assert_eq!(pet_named(&pets, "t-rex").as_deref(), Some("T-Rex"));
        assert_eq!(pet_named(&pets, "ender"), None);
    }

    #[test]
    fn asks_for_latin_letters_only_when_needed() {
        assert!(script_hint("сахар").is_some());
        assert!(script_hint("sugar, сахар").is_some());
        assert!(script_hint("enchanted sugar").is_none());
    }
}
