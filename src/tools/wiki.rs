//! Search and reading of the community SkyBlock wiki (CC BY-NC-SA).

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use crate::{
    App,
    args::{WikiPageArgs, WikiSearchArgs, limit},
    format::{finish, strip_codes},
    html,
};

const SITE: &str = "https://hypixelskyblock.minecraft.wiki";
/// Page text per answer, leaving room for the continuation note under the output cap.
const PAGE_BYTES: usize = 3900;
/// Longer source lines are wrapped so paging by line stays fine grained.
const WRAP_AT: usize = 400;

pub async fn search(app: &App, args: &WikiSearchArgs) -> Result<String> {
    if args.query.trim().is_empty() {
        bail!("query must not be empty");
    }
    let count = limit(args.limit, 8).to_string();
    let offset = args.offset.to_string();
    let body = api(
        app,
        &[
            ("action", "query"),
            ("list", "search"),
            ("srsearch", args.query.trim()),
            ("srlimit", &count),
            ("sroffset", &offset),
        ],
    )
    .await?;
    render_search(&body, &args.query)
}

pub async fn page(app: &App, args: &WikiPageArgs) -> Result<String> {
    if args.title.trim().is_empty() {
        bail!("title must not be empty");
    }
    if !args.rendered {
        let out = read_page(app, args, false).await?;
        // Text pulled in from subpages shows only as `{{/Name}}` unless rendered.
        if !(out.contains("{{/") || out.contains("{{:")) {
            return Ok(out);
        }
    }
    read_page(app, args, true).await
}

async fn read_page(app: &App, args: &WikiPageArgs, rendered: bool) -> Result<String> {
    let prop = if rendered { "text" } else { "wikitext" };
    let body = api(
        app,
        &[
            ("action", "parse"),
            ("page", args.title.trim()),
            ("prop", prop),
            ("redirects", "1"),
            ("disableeditsection", "1"),
            ("disabletoc", "1"),
        ],
    )
    .await?;
    let title = body["parse"]["title"]
        .as_str()
        .context("wiki response has no page title")?;
    let text = body["parse"][prop]
        .as_str()
        .context("wiki response has no page text")?;
    let text = if rendered {
        html::to_text(text)
    } else {
        text.to_string()
    };
    render_page(title, &text, args.section.as_deref(), args.offset)
}

/// The title of the wiki page that `term` names or redirects to, if there is one.
pub async fn redirect(app: &App, term: &str) -> Result<Option<String>> {
    let term = term.trim();
    // `|` would ask for several titles at once; such text is no slang anyway.
    if term.is_empty() || term.len() > 60 || term.contains(['|', '#', '[', ']', '{', '}']) {
        return Ok(None);
    }
    // Redirects are case sensitive past the first letter, abbreviations are often in capitals.
    for variant in [term.to_string(), term.to_uppercase()] {
        let body = api(
            app,
            &[
                ("action", "query"),
                ("redirects", "1"),
                ("titles", &variant),
            ],
        )
        .await?;
        if let Some(title) = page_title(&body) {
            return Ok(Some(title));
        }
    }
    Ok(None)
}

fn page_title(body: &Value) -> Option<String> {
    let page = &body["query"]["pages"][0];
    if page["missing"] == true || page["invalid"] == true {
        return None;
    }
    page["title"].as_str().map(str::to_string)
}

async fn api(app: &App, params: &[(&str, &str)]) -> Result<Value> {
    let url = reqwest::Url::parse_with_params(
        &format!("{SITE}/api.php"),
        params
            .iter()
            .copied()
            .chain([("format", "json"), ("formatversion", "2")]),
    )
    .context("cannot build wiki URL")?;
    let response = app
        .http
        .get(url)
        .send()
        .await
        .map_err(|e| anyhow!("wiki request failed: {}", e.without_url()))?;
    let status = response.status();
    if !status.is_success() {
        bail!("wiki returned {status}");
    }
    let body: Value = response.json().await.context("bad wiki response")?;
    if let Some(error) = body["error"]["info"].as_str() {
        bail!("wiki: {error}");
    }
    Ok(body)
}

fn render_search(body: &Value, query: &str) -> Result<String> {
    let found = body["query"]["search"]
        .as_array()
        .context("wiki response has no search results")?;
    if found.is_empty() {
        return Ok(format!("no wiki page matches '{query}'"));
    }
    let total = body["query"]["searchinfo"]["totalhits"]
        .as_u64()
        .unwrap_or(found.len() as u64);
    let mut lines = vec![format!(
        "{total} wiki page(s). Read one with wiki_page(title)"
    )];
    for hit in found {
        let snippet = clean_snippet(hit["snippet"].as_str().unwrap_or_default());
        lines.push(format!(
            "{} — {snippet}",
            hit["title"].as_str().unwrap_or("?")
        ));
    }
    Ok(finish(lines))
}

fn render_page(title: &str, text: &str, section: Option<&str>, offset: usize) -> Result<String> {
    let all: Vec<&str> = text.lines().collect();
    let headings: Vec<(usize, usize, &str)> = all
        .iter()
        .enumerate()
        .filter_map(|(i, line)| heading(line).map(|(level, name)| (i, level, name)))
        .collect();

    let body: &[&str] = match section.map(str::trim).filter(|s| !s.is_empty()) {
        None => &all,
        Some(wanted) => {
            let at = headings
                .iter()
                .position(|(_, _, name)| name.eq_ignore_ascii_case(wanted))
                .with_context(|| {
                    let names: Vec<_> = headings.iter().map(|h| h.2).collect();
                    format!("no section '{wanted}', available: {}", names.join(", "))
                })?;
            let (start, level, _) = headings[at];
            // A section runs until the next heading of the same or a higher level.
            let end = headings[at + 1..]
                .iter()
                .find(|h| h.1 <= level)
                .map_or(all.len(), |h| h.0);
            &all[start..end]
        }
    };

    let content: Vec<String> = body.iter().flat_map(|line| wrap(&clean(line))).collect();
    if offset > 0 && offset >= content.len() {
        bail!("offset {offset} is past the end ({} lines)", content.len());
    }
    let mut lines = vec![format!(
        "{title} | {SITE}/w/{} (CC BY-NC-SA)",
        title.replace(' ', "_")
    )];
    if section.is_none() && offset == 0 && !headings.is_empty() {
        let names: Vec<_> = headings.iter().map(|h| h.2).collect();
        lines.push(format!("Sections: {}", names.join(", ")));
    }
    let mut used: usize = lines.iter().map(|l| l.len() + 1).sum();
    for (index, line) in content.iter().enumerate().skip(offset) {
        used += line.len() + 1;
        if used > PAGE_BYTES {
            lines.push(format!(
                "…{} more lines, continue with offset={index}",
                content.len() - index
            ));
            break;
        }
        lines.push(line.clone());
    }
    Ok(finish(lines))
}

/// `== Name ==` -> `(2, "Name")`.
fn heading(line: &str) -> Option<(usize, &str)> {
    let line = line.trim();
    let level = line.chars().take_while(|&c| c == '=').count();
    if level < 2 || !line.ends_with("==") {
        return None;
    }
    let name = line.trim_matches('=').trim();
    (!name.is_empty()).then_some((level, name))
}

/// Light wikitext cleanup: links become their label, color codes and formatting quotes go away.
/// Templates stay, as their parameters carry the data (stats, recipes, drop chances).
fn clean(line: &str) -> String {
    let text = unlink(line).replace("'''", "").replace("''", "");
    strip_codes(&text)
}

/// Replaces every `[[target|label]]` with its label, honoring links and templates nested in it.
fn unlink(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("[[") {
        let Some((length, label_start)) = link_end(&rest[start + 2..]) else {
            break;
        };
        let inner = &rest[start + 2..start + 2 + length];
        out.push_str(&rest[..start]);
        out.push_str(&unlink(&inner[label_start..]));
        rest = &rest[start + length + 4..];
    }
    out.push_str(rest);
    out
}

/// For text following `[[`: the length up to the closing `]]`, and where the label begins
/// (after the last `|` that belongs to this link, not to something nested).
fn link_end(text: &str) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let (mut depth, mut label, mut i) = (0usize, 0, 0);
    while i < bytes.len() {
        match &bytes[i..(i + 2).min(bytes.len())] {
            b"[[" | b"{{" => {
                depth += 1;
                i += 2;
            }
            b"]]" if depth == 0 => return Some((i, label)),
            b"]]" | b"}}" => {
                depth = depth.saturating_sub(1);
                i += 2;
            }
            _ => {
                if bytes[i] == b'|' && depth == 0 {
                    label = i + 1;
                }
                i += 1;
            }
        }
    }
    None
}

pub fn wrap(line: &str) -> Vec<String> {
    if line.is_empty() {
        return Vec::new();
    }
    let mut parts = Vec::new();
    let mut part = String::new();
    for word in line.split_inclusive(' ') {
        if !part.is_empty() && part.len() + word.len() > WRAP_AT {
            parts.push(std::mem::take(&mut part));
        }
        for c in word.chars() {
            if part.len() >= WRAP_AT {
                parts.push(std::mem::take(&mut part));
            }
            part.push(c);
        }
    }
    parts.push(part);
    parts
}

fn clean_snippet(snippet: &str) -> String {
    html::to_text(snippet)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "Intro '''bold''' [[Sword|blade]]\n== Obtaining ==\nfrom [[Necron]]\n=== Crafting ===\nrecipe\n== Trivia ==\nfun";

    #[test]
    fn shows_page_with_section_list() {
        let out = render_page("Hyperion", TEXT, None, 0).unwrap();
        assert!(out.contains("Sections: Obtaining, Crafting, Trivia"));
        assert!(out.contains("Intro bold blade"));
    }

    #[test]
    fn cuts_out_one_section_with_its_subsections() {
        let out = render_page("Hyperion", TEXT, Some("obtaining"), 0).unwrap();
        assert!(out.contains("from Necron") && out.contains("recipe"));
        assert!(!out.contains("fun"));
        assert!(render_page("Hyperion", TEXT, Some("nope"), 0).is_err());
    }

    #[test]
    fn tells_where_to_continue_a_long_page() {
        let text = vec!["x".repeat(300); 40].join("\n");
        let first = render_page("Long", &text, None, 0).unwrap();
        assert!(
            first.ends_with("more lines, continue with offset=12"),
            "{first}"
        );
        let next = render_page("Long", &text, None, 12).unwrap();
        assert!(next.contains("continue with offset=2"));
    }

    #[test]
    fn keeps_templates_nested_in_links_whole() {
        assert_eq!(
            clean("see [[Master Mode|{{red|MASTER MODE}}]] now"),
            "see {{red|MASTER MODE}} now"
        );
        assert_eq!(clean("[[File:a.png|thumb|A [[Sword|blade]]]]!"), "A blade!");
    }

    #[test]
    fn wraps_long_lines_without_losing_text() {
        let line = "слово ".repeat(200);
        let parts = wrap(&line);
        assert!(parts.len() > 1);
        assert_eq!(parts.concat(), line);
    }
}
