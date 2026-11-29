//! Compact text output helpers shared by all tools.

/// Upper bound for one tool answer, to keep the model's context small.
const MAX_OUTPUT_BYTES: usize = 4096;
/// Room kept for the "N more lines" marker.
const MARKER_RESERVE: usize = 96;

/// Joins lines, cutting at the size limit with a note on how much was dropped.
pub fn finish(lines: Vec<String>) -> String {
    finish_up_to(lines, MAX_OUTPUT_BYTES)
}

/// `finish` with a limit other than the default, for answers that are meant to be longer.
pub fn finish_up_to(lines: Vec<String>, max: usize) -> String {
    let full = lines.join("\n");
    if full.len() <= max {
        return full;
    }
    let mut out = String::new();
    let mut kept = 0;
    for line in &lines {
        if out.len() + line.len() + 1 > max - MARKER_RESERVE {
            break;
        }
        out.push_str(line);
        out.push('\n');
        kept += 1;
    }
    out.push_str(&format!(
        "…{} more lines cut by the size limit",
        lines.len() - kept
    ));
    out
}

/// Appends up to `count` of `rows` starting at `offset`, as many as fit the size limit, and says
/// where to continue whenever rows remain.
pub fn paged(lines: &mut Vec<String>, rows: &[String], offset: usize, count: usize) {
    paged_up_to(lines, rows, offset, count, MAX_OUTPUT_BYTES);
}

/// Like `paged`, for answers with their own size limit.
pub fn paged_up_to(
    lines: &mut Vec<String>,
    rows: &[String],
    offset: usize,
    count: usize,
    max_bytes: usize,
) {
    if offset >= rows.len() {
        if offset > 0 {
            lines.push(format!(
                "offset {offset} is past the end ({} entries)",
                rows.len()
            ));
        }
        return;
    }
    let mut size: usize = lines.iter().map(|l| l.len() + 1).sum();
    let mut end = offset;
    for row in rows.iter().skip(offset).take(count) {
        size += row.len() + 1;
        // Always show one row, so that paging makes progress.
        if end > offset && size > max_bytes - MARKER_RESERVE {
            break;
        }
        lines.push(row.clone());
        end += 1;
    }
    if end < rows.len() {
        lines.push(format!(
            "…showing {}-{end} of {}, next offset={end}",
            offset + 1,
            rows.len()
        ));
    }
}

/// Longest search text accepted, so that answers echoing it stay small.
pub const MAX_QUERY_CHARS: usize = 100;

/// Errors on a search text too long to be a name.
pub fn check_length(what: &str, text: &str) -> anyhow::Result<()> {
    if text.chars().count() > MAX_QUERY_CHARS {
        anyhow::bail!("{what} is too long, at most {MAX_QUERY_CHARS} characters");
    }
    Ok(())
}

/// Lowercase letters and digits only, so "cave spider", "CAVE_SPIDER" and "Cavespider" compare equal.
pub fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether `text` contains `query`, ignoring case, spaces and punctuation. A match spanning
/// several words must start at a word, so that "edgar" does not find "Advanced Gardening Hoe".
/// `a|b` matches either. A query without letters or digits matches nothing.
pub fn matches(text: &str, query: &str) -> bool {
    query.split('|').any(|one| matches_one(text, one))
}

fn matches_one(text: &str, text_query: &str) -> bool {
    let query = squash(text_query);
    if query.is_empty() {
        return false;
    }
    let words: Vec<String> = split_words(text).collect();
    let joined = words
        .iter()
        .enumerate()
        .any(|(i, word)| word.contains(&query) || words[i..].concat().starts_with(&query));
    joined || in_words(&words, text_query)
}

/// Whether every word of a several-word query is part of a word of the text, in the same order:
/// "necron chest" finds "Necron's Chestplate".
fn in_words(words: &[String], query: &str) -> bool {
    let parts: Vec<String> = split_words(query).filter(|p| !p.is_empty()).collect();
    let mut from = 0;
    parts.len() > 1
        && parts.iter().all(|part| {
            let found = words[from..].iter().position(|w| w.contains(part));
            from += found.unwrap_or(0);
            found.is_some()
        })
}

fn split_words(text: &str) -> impl Iterator<Item = String> {
    text.split(|c: char| c.is_whitespace() || c == '_' || c == '-')
        .map(squash)
}

/// `1234567.0` -> `1.23M`.
pub fn num(value: f64) -> String {
    const UNITS: [(f64, &str); 4] = [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "k")];
    let abs = value.abs();
    for (i, (size, suffix)) in UNITS.iter().enumerate() {
        // 999 999 would round to "1000k": promote it to the next unit.
        if abs >= size * 0.999995 {
            return format!("{}{suffix}", trim(value / size, 2));
        }
        if i == UNITS.len() - 1 {
            break;
        }
    }
    trim(value, 1)
}

/// `value` with `decimals` digits at most, zeros at the end dropped.
pub fn trim(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

/// Removes Minecraft `§x` and `%%color%%` codes and Hypixel's icon glyphs (private use area).
pub fn strip_codes(text: &str) -> String {
    let text = strip_percent_codes(text);
    let mut chars = text.chars();
    let mut out = String::with_capacity(text.len());
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
        } else if !('\u{E000}'..='\u{F8FF}').contains(&c) {
            out.push(c);
        }
    }
    out.trim().to_string()
}

/// Drops `%%name%%` markers, which some item names in the resources carry.
fn strip_percent_codes(text: &str) -> String {
    let parts: Vec<&str> = text.split("%%").collect();
    // An even number of parts means an unpaired marker: leave the text alone.
    if parts.len().is_multiple_of(2) {
        return text.to_string();
    }
    parts.into_iter().step_by(2).collect()
}

/// `ENCHANTED_DIAMOND` -> `Enchanted Diamond`.
pub fn title(id: &str) -> String {
    id.split(['_', ' '])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            let first = chars.next().map(|c| c.to_ascii_uppercase());
            first
                .into_iter()
                .chain(chars.map(|c| c.to_ascii_lowercase()))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Level reached for `xp`, where `thresholds[i]` is the total XP needed for level `i + 1`.
/// Returns the level and the fraction of the way to the next one (0 at max level).
pub fn level_from_totals(xp: f64, thresholds: &[f64]) -> (usize, f64) {
    let level = thresholds.iter().take_while(|&&t| xp >= t).count();
    let Some(&next) = thresholds.get(level) else {
        return (level, 0.0);
    };
    let previous = if level == 0 {
        0.0
    } else {
        thresholds[level - 1]
    };
    (level, ((xp - previous) / (next - previous)).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_numbers() {
        assert_eq!(num(0.0), "0");
        assert_eq!(num(12.34), "12.3");
        assert_eq!(num(1500.0), "1.5k");
        assert_eq!(num(999_999.0), "1M");
        assert_eq!(num(3_242_916_222.0), "3.24B");
        assert_eq!(num(-2_000_000.0), "-2M");
    }

    #[test]
    fn strips_codes_and_icons() {
        assert_eq!(
            strip_codes("\u{E068} §6Auto Recombobulator"),
            "Auto Recombobulator"
        );
    }

    #[test]
    fn pages_rows_and_says_where_to_continue() {
        let rows: Vec<String> = (0..5).map(|i| i.to_string()).collect();
        let page = |offset, count| {
            let mut lines = Vec::new();
            paged(&mut lines, &rows, offset, count);
            lines
        };
        assert_eq!(page(0, 2), ["0", "1", "…showing 1-2 of 5, next offset=2"]);
        assert_eq!(page(3, 9), ["3", "4"]);
        assert_eq!(page(9, 2), ["offset 9 is past the end (5 entries)"]);
    }

    #[test]
    fn matches_ignoring_separators() {
        assert!(matches("Cavespider", "cave spider"));
        assert!(matches("MAGMA_FISH_SILVER", "magma_fish"));
        assert!(!matches("Zombie", "spider"));
        assert!(matches("Juju Shortbow", "bow"));
        assert!(matches("Necron's Blade", "necrons blade"));
        assert!(!matches("Advanced Gardening Hoe", "edgar"));
        assert!(!matches("Zombie", "!!!"));
        assert!(matches("Necron's Chestplate", "necron chest"));
        assert!(matches("Necron's Chestplate", "necron chestplate"));
        assert!(!matches("Necron's Chestplate", "chest necron"));
        assert!(matches(
            "Juju Shortbow",
            "juju shortbow|Juju Shortbow shortbow"
        ));
        assert_eq!(
            strip_codes("%%aqua%%Warding Diamathame"),
            "Warding Diamathame"
        );
    }

    #[test]
    fn truncates_long_output() {
        let out = finish(vec!["x".repeat(100); 100]);
        assert!(out.len() <= MAX_OUTPUT_BYTES);
        assert!(out.contains("more lines cut"));
    }

    #[test]
    fn computes_levels() {
        let table = [50.0, 175.0, 375.0];
        assert_eq!(level_from_totals(0.0, &table), (0, 0.0));
        assert_eq!(level_from_totals(50.0, &table), (1, 0.0));
        assert_eq!(level_from_totals(275.0, &table), (2, 0.5));
        assert_eq!(level_from_totals(9999.0, &table), (3, 0.0));
    }
}
