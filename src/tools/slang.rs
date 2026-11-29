//! Resolving player slang, and searches that understand it.

use anyhow::{Result, bail};

use crate::{
    App,
    format::{check_length, squash},
    slang::Glossary,
    tools::wiki,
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

/// Runs a name search that understands slang. `find` returns `None` when no name matches.
/// The glossary reading applies first, then the words as written (a real name may contain a term);
/// the wiki is asked only when both found nothing.
pub async fn search(
    app: &App,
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
    match glossary.expand(query) {
        Some(name) => lines.push(format!("it was understood as '{name}'")),
        None => lines.extend(suggestions(&glossary, query)),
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
