//! Collection tiers. Amounts are summed over all coop members, as SkyCrypt does.

use anyhow::{Context, Result, anyhow};
use serde_json::{Map, Value};

use crate::{
    App,
    args::{SectionArgs, limit},
    format::{finish, matches, num, paged, title},
    profile::Profile,
};

const CATEGORIES: [&str; 6] = ["farming", "mining", "combat", "foraging", "fishing", "rift"];

pub async fn run(app: &App, args: &SectionArgs) -> Result<String> {
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let tables = app.hypixel.collection_tables(args.force).await?;
    let members = profile.data()["members"]
        .as_object()
        .context("profile has no members")?;
    render(&profile.header(), members, &tables, args)
}

struct Entry {
    name: String,
    amount: f64,
    tier: usize,
    max: usize,
    /// Amount still needed for the next tier; `None` when maxed.
    to_next: Option<f64>,
}

impl Entry {
    fn maxed(&self) -> bool {
        self.max > 0 && self.tier == self.max
    }
}

fn render(
    header: &str,
    members: &Map<String, Value>,
    tables: &Value,
    args: &SectionArgs,
) -> Result<String> {
    let collections = tables["collections"]
        .as_object()
        .context("collection tables have no collections")?;
    let section = args.section();
    let section = section.as_deref();
    let query = args.query();
    let categories = selected_categories(section)?;

    if !members.values().any(|m| m["collection"].is_object()) {
        return Ok(format!(
            "{header}\ncollection data is not available (collections API disabled?)"
        ));
    }

    let visible = members
        .values()
        .filter(|m| m["collection"].is_object())
        .count();
    let hidden = (visible < members.len()).then(|| {
        format!(
            "note: collections of only {visible} of {} members are visible, amounts may be too low",
            members.len()
        )
    });

    if section.is_none() && query.is_none() {
        args.reject("the collections summary", &["limit", "offset"])?;
        let mut lines = vec![header.to_string()];
        lines.extend(hidden);
        for category in CATEGORIES {
            let entries = entries(category, collections, members)?;
            let maxed = entries.iter().filter(|e| e.maxed()).count();
            let tier: usize = entries.iter().map(|e| e.tier).sum();
            let max: usize = entries.iter().map(|e| e.max).sum();
            lines.push(format!(
                "{}: {maxed}/{} maxed, tiers {tier}/{max}",
                title(category),
                entries.len()
            ));
        }
        return Ok(finish(lines));
    }

    let mut matched = Vec::new();
    for category in categories {
        for entry in entries(category, collections, members)? {
            if query.is_none_or(|q| matches(&entry.name, q)) {
                matched.push(entry);
            }
        }
    }

    let mut lines = vec![header.to_string()];
    lines.extend(hidden);
    lines.push(format!("{} collection(s) match", matched.len()));
    let rows: Vec<String> = matched.iter().map(line).collect();
    paged(&mut lines, &rows, args.offset, limit(args.limit, 50));
    Ok(finish(lines))
}

fn selected_categories(section: Option<&str>) -> Result<Vec<&'static str>> {
    let Some(section) = section else {
        return Ok(CATEGORIES.to_vec());
    };
    CATEGORIES
        .iter()
        .copied()
        .find(|c| c.eq_ignore_ascii_case(section))
        .map(|c| vec![c])
        .ok_or_else(|| {
            anyhow!(
                "unknown section '{section}', valid: {}",
                CATEGORIES.join(", ")
            )
        })
}

fn entries(
    category: &str,
    collections: &Map<String, Value>,
    members: &Map<String, Value>,
) -> Result<Vec<Entry>> {
    let key = category.to_uppercase();
    let items = collections
        .get(&key)
        .and_then(|c| c["items"].as_object())
        .with_context(|| format!("collection tables have no {key} items"))?;
    Ok(items
        .iter()
        .map(|(id, item)| {
            let amount: f64 = members
                .values()
                .filter_map(|m| m["collection"][id.as_str()].as_f64())
                .fold(0.0, |total, amount| total + amount);
            let required: Vec<f64> = item["tiers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t["amountRequired"].as_f64())
                .collect();
            let tier = required.iter().filter(|&&r| amount >= r).count();
            let max = item["maxTiers"]
                .as_u64()
                .map_or(required.len(), |m| m as usize);
            let to_next = required
                .iter()
                .copied()
                .filter(|&r| r > amount)
                .reduce(f64::min)
                .map(|next| next - amount);
            Entry {
                name: item["name"].as_str().unwrap_or(id.as_str()).to_string(),
                amount,
                tier,
                max,
                to_next,
            }
        })
        .collect())
}

fn line(entry: &Entry) -> String {
    let progress = match entry.to_next {
        Some(next) => format!("{} to next", num(next)),
        None => "max".to_string(),
    };
    format!(
        "{}: {}, tier {}/{}, {progress}",
        entry.name,
        num(entry.amount),
        entry.tier,
        entry.max
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::SectionArgs;
    use serde_json::json;

    fn args(section: Option<&str>) -> SectionArgs {
        SectionArgs {
            player: None,
            profile: None,
            section: section.map(str::to_string),
            query: None,
            limit: None,
            offset: 0,
            force: false,
        }
    }

    #[test]
    fn sums_members_and_finds_tiers() {
        let tables = json!({"collections": {"FARMING": {"name": "Farming", "items": {
            "INK_SACK:3": {"name": "Cocoa Beans", "maxTiers": 2, "tiers": [
                {"tier": 1, "amountRequired": 75},
                {"tier": 2, "amountRequired": 200}
            ]},
            "WHEAT": {"name": "Wheat", "maxTiers": 2, "tiers": [
                {"tier": 1, "amountRequired": 75},
                {"tier": 2, "amountRequired": 200}
            ]}
        }},
        "MINING": {"name": "Mining", "items": {}}, "COMBAT": {"name": "Combat", "items": {}},
        "FORAGING": {"name": "Foraging", "items": {}}, "FISHING": {"name": "Fishing", "items": {}},
        "RIFT": {"name": "Rift", "items": {}}}});
        let members = json!({
            "a": {"collection": {"INK_SACK:3": 100, "WHEAT": 10}},
            "b": {"collection": {"INK_SACK:3": 150}}
        });
        let members = members.as_object().unwrap();

        let out = render("Peach", members, &tables, &args(Some("farming"))).unwrap();
        assert_eq!(
            out,
            "Peach\n2 collection(s) match\n\
             Cocoa Beans: 250, tier 2/2, max\n\
             Wheat: 10, tier 0/2, 65 to next"
        );

        let summary = render("Peach", members, &tables, &args(None)).unwrap();
        assert_eq!(
            summary.lines().nth(1),
            Some("Farming: 1/2 maxed, tiers 2/4")
        );
        assert!(summary.ends_with("Rift: 0/0 maxed, tiers 0/0"));
    }

    #[test]
    fn rejects_unknown_section() {
        let err = selected_categories(Some("mining2"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("farming, mining, combat, foraging, fishing, rift"));
    }
}
