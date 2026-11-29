//! Compact text output helpers shared by all tools.

/// Upper bound for one tool answer, to keep the model's context small.
const MAX_OUTPUT_BYTES: usize = 4096;
/// Room kept for the "N more lines" marker.
const MARKER_RESERVE: usize = 96;

/// Joins lines, cutting at the size limit with a note on how much was dropped.
pub fn finish(lines: Vec<String>) -> String {
    let full = lines.join("\n");
    if full.len() <= MAX_OUTPUT_BYTES {
        return full;
    }
    let mut out = String::new();
    let mut kept = 0;
    for line in &lines {
        if out.len() + line.len() + 1 > MAX_OUTPUT_BYTES - MARKER_RESERVE {
            break;
        }
        out.push_str(line);
        out.push('\n');
        kept += 1;
    }
    out.push_str(&format!(
        "…+{} more lines (narrow with section/query, or page with offset)",
        lines.len() - kept
    ));
    out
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

fn trim(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

/// Removes Minecraft `§x` color codes and Hypixel's icon glyphs (private use area).
pub fn strip_codes(text: &str) -> String {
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
    fn truncates_long_output() {
        let out = finish(vec!["x".repeat(100); 100]);
        assert!(out.len() <= MAX_OUTPUT_BYTES);
        assert!(out.contains("more lines"));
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
