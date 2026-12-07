//! Museum donations and the milestone they add up to.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::format::{matches, paged, title};

const CATEGORIES: [&str; 7] = [
    "combat",
    "farming",
    "mining",
    "fishing",
    "foraging",
    "dungeoneering",
    "hunting",
];
/// SkyBlock XP from donations that grants one Museum Milestone.
const XP_PER_MILESTONE: u64 = 100;

/// `museum` is the member's part of `/skyblock/museum`, `table` the NEU `museum.json`.
/// The API reports neither the milestone nor the lower tiers a donation covers: both come from
/// the table.
pub fn render(
    lines: &mut Vec<String>,
    museum: &Value,
    table: &Value,
    query: Option<&str>,
    count: usize,
    offset: usize,
) {
    let Some(items) = museum["items"].as_object() else {
        lines.push("museum: no data (Museum API disabled or nothing donated)".to_string());
        return;
    };
    // Item id -> note shown after the name.
    let mut donated: BTreeMap<&str, &str> = items
        .iter()
        .map(|(id, entry)| {
            let note = if entry["borrowing"] == true {
                ", taken out"
            } else {
                ""
            };
            (table["mapped_ids"][id].as_str().unwrap_or(id), note)
        })
        .collect();
    let direct: Vec<&str> = donated.keys().copied().collect();
    for id in direct {
        let mut lower = table["children"][id].as_str();
        while let Some(id) = lower.filter(|id| !donated.contains_key(id)) {
            donated.insert(id, ", counted by a higher tier");
            lower = table["children"][id].as_str();
        }
    }

    let xp: u64 = donated
        .keys()
        .filter_map(|id| table["itemToXp"][*id].as_u64())
        .sum();
    lines.push(format!(
        "museum milestone {} ({xp} SkyBlock XP from donations, {} to the next)",
        xp / XP_PER_MILESTONE,
        XP_PER_MILESTONE - xp % XP_PER_MILESTONE
    ));

    let mut rows = Vec::new();
    let mut totals = Vec::new();
    for category in CATEGORIES {
        let known: Vec<&str> = table["items"][category]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let mut found = 0;
        for id in &known {
            if let Some(note) = donated.remove(id) {
                found += 1;
                rows.push((category, title(id), note));
            }
        }
        totals.push(format!("{category} {found}/{}", known.len()));
    }
    // Donations newer than the table.
    rows.extend(
        donated
            .into_iter()
            .map(|(id, note)| ("unknown category", title(id), note)),
    );
    lines.push(format!("donated: {}", totals.join(", ")));

    let special: Vec<String> = museum["special"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["id"].as_str())
        .map(title)
        .collect();
    rows.extend(special.into_iter().map(|name| ("special", name, "")));

    let rows: Vec<String> = rows
        .into_iter()
        .filter(|(category, name, _)| {
            query.is_none_or(|q| matches(name, q) || matches(category, q))
        })
        .map(|(category, name, note)| format!("{name} ({category}{note})"))
        .collect();
    paged(lines, &rows, offset, count);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn counts_lower_tiers_toward_the_milestone() {
        let table = json!({
            "items": {"combat": ["ZOMBIE_SWORD", "ORNATE_ZOMBIE_SWORD", "FLORID_ZOMBIE_SWORD"]},
            "children": {
                "FLORID_ZOMBIE_SWORD": "ORNATE_ZOMBIE_SWORD",
                "ORNATE_ZOMBIE_SWORD": "ZOMBIE_SWORD",
            },
            "itemToXp": {"ZOMBIE_SWORD": 50, "ORNATE_ZOMBIE_SWORD": 40, "FLORID_ZOMBIE_SWORD": 30},
        });
        let museum = json!({
            "items": {"FLORID_ZOMBIE_SWORD": {"borrowing": true}},
            "special": [{"id": "SPOOKY_PIE"}],
        });
        let mut lines = Vec::new();
        render(&mut lines, &museum, &table, None, 50, 0);
        assert_eq!(
            lines[0],
            "museum milestone 1 (120 SkyBlock XP from donations, 80 to the next)"
        );
        assert!(lines[1].starts_with("donated: combat 3/3, farming 0/0"));
        assert_eq!(
            lines[2..],
            [
                "Zombie Sword (combat, counted by a higher tier)",
                "Ornate Zombie Sword (combat, counted by a higher tier)",
                "Florid Zombie Sword (combat, taken out)",
                "Spooky Pie (special)",
            ]
        );

        let mut lines = Vec::new();
        render(&mut lines, &Value::Null, &table, None, 50, 0);
        assert_eq!(
            lines,
            ["museum: no data (Museum API disabled or nothing donated)"]
        );
    }
}
