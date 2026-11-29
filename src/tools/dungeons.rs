//! Catacombs and dungeon class levels, with per-floor stats for the floors and master sections.

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{
    App,
    args::{SectionArgs, limit},
    format::{finish, matches, num, paged},
    profile::Profile,
    tools::skills::{self, cumulative, from_xp},
};

/// Floors of the Catacombs; floor 0 is the entrance.
const FLOORS: std::ops::RangeInclusive<usize> = 0..=7;

pub async fn run(app: &App, args: &SectionArgs) -> Result<String> {
    let wanted = args.section();
    let section = match wanted.as_deref() {
        None => None,
        Some("floors") => Some(("catacombs", "F")),
        Some("master") => Some(("master_catacombs", "M")),
        Some(other) => bail!(
            "unknown dungeons section '{other}', valid: floors, master (omit for the summary)"
        ),
    };
    if section.is_none() {
        args.reject("the dungeons summary", &["query", "limit", "offset"])?;
    }
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let leveling = app.neu.constants("leveling.json").await?;
    let dungeons = &profile.member()["dungeons"];

    let mut lines = vec![profile.header()];
    match section {
        None => lines.extend(summary(dungeons, &leveling)?),
        Some((dungeon_type, prefix)) => {
            let rows: Vec<String> = floors(&dungeons["dungeon_types"][dungeon_type], prefix)
                .into_iter()
                .filter(|row| {
                    let floor = row.split(':').next().unwrap_or_default();
                    args.query().is_none_or(|q| matches(floor, q))
                })
                .collect();
            if rows.is_empty() {
                lines.push("no floor matches".into());
            }
            paged(&mut lines, &rows, args.offset, limit(args.limit, 10));
        }
    }
    Ok(finish(lines))
}

fn summary(dungeons: &Value, leveling: &Value) -> Result<Vec<String>> {
    let types = &dungeons["dungeon_types"];
    let Some(catacombs_xp) = types["catacombs"]["experience"].as_f64() else {
        return Ok(vec!["Catacombs: no data".to_string()]);
    };
    let thresholds =
        cumulative(&leveling["catacombs"]).context("NEU catacombs table is unusable")?;
    let cap = leveling["leveling_caps"]["catacombs"]
        .as_u64()
        .context("NEU catacombs level cap is missing")? as usize;
    let mut lines = vec![skills::describe(&from_xp(
        "catacombs",
        catacombs_xp,
        &thresholds,
        cap,
    ))];

    let classes: Vec<_> = dungeons["player_classes"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(class, data)| from_xp(class, amount(&data["experience"]), &thresholds, cap))
        .collect();
    let selected = dungeons["selected_dungeon_class"]
        .as_str()
        .map_or("none".to_string(), crate::format::title);
    let average = if classes.is_empty() {
        "no data".to_string()
    } else {
        let sum: f64 = classes.iter().map(|c| c.level as f64 + c.progress).sum();
        format!("{:.2}", sum / classes.len() as f64)
    };
    lines.push(format!(
        "Class average {average}, selected class {selected}"
    ));
    lines.extend(classes.iter().map(skills::describe));

    let secrets = dungeons["secrets"]
        .as_f64()
        .map_or_else(|| "no data".to_string(), num);
    lines.push(format!("Secrets found {secrets}"));
    let normal = types["catacombs"]["highest_tier_completed"]
        .as_u64()
        .map_or("none".to_string(), |floor| format!("F{floor}"));
    let master = highest_floor(&types["master_catacombs"]["tier_completions"])
        .map_or("none".to_string(), |floor| format!("M{floor}"));
    lines.push(format!(
        "Highest floor: catacombs {normal}, master {master}"
    ));
    Ok(lines)
}

/// Per-floor completions, best score and fastest S+ time of one dungeon type.
fn floors(dungeon_type: &Value, prefix: &str) -> Vec<String> {
    if dungeon_type.is_null() {
        return vec!["No dungeon data".to_string()];
    }
    FLOORS
        // Master mode has no entrance.
        .filter(|&floor| floor > 0 || prefix == "F")
        .map(|floor| {
            let key = floor.to_string();
            let runs = amount(&dungeon_type["tier_completions"][&key]);
            let score = match dungeon_type["best_score"][&key].as_f64() {
                Some(score) => num(score),
                None => "-".to_string(),
            };
            let fastest = match dungeon_type["fastest_time_s_plus"][&key].as_f64() {
                Some(ms) => clock(ms),
                None => "-".to_string(),
            };
            let name = match floor {
                0 if prefix == "F" => "Entrance".to_string(),
                _ => format!("{prefix}{floor}"),
            };
            format!(
                "{name}: {} completions, best score {score}, fastest S+ {fastest}",
                num(runs)
            )
        })
        .collect()
}

/// Highest floor with at least one completion in a `tier_completions` object.
fn highest_floor(completions: &Value) -> Option<usize> {
    FLOORS
        .rev()
        .filter(|&floor| floor > 0)
        .find(|floor| amount(&completions[floor.to_string()]) > 0.0)
}

/// Milliseconds as `m:ss`.
fn clock(ms: f64) -> String {
    let seconds = (ms / 1000.0).round() as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn amount(value: &Value) -> f64 {
    value.as_f64().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lists_floor_stats() {
        let catacombs = json!({
            "tier_completions": {"7": 2.0},
            "best_score": {"7": 280.0},
            "fastest_time_s_plus": {"7": 495711.0},
        });
        let lines = floors(&catacombs, "F");
        assert_eq!(lines.len(), 8);
        assert_eq!(
            lines[7],
            "F7: 2 completions, best score 280, fastest S+ 8:16"
        );
        assert_eq!(
            lines[0],
            "Entrance: 0 completions, best score -, fastest S+ -"
        );
    }

    #[test]
    fn finds_highest_completed_floor() {
        assert_eq!(
            highest_floor(&json!({"0": 4.0, "3": 1.0, "5": 0.0})),
            Some(3)
        );
        assert_eq!(highest_floor(&json!({})), None);
    }
}
