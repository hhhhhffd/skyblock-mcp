//! Slayer levels, XP to the next level, and boss kills per tier.

use anyhow::{Context, Result};
use serde_json::Value;

use crate::{
    App,
    args::PlayerArgs,
    format::{finish, level_from_totals, num, title},
    profile::Profile,
};

pub async fn run(app: &App, args: &PlayerArgs) -> Result<String> {
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let leveling = app.neu.constants("leveling.json").await?;
    let mut lines = vec![profile.header()];
    lines.extend(render(
        &profile.member()["slayer"]["slayer_bosses"],
        &leveling,
    )?);
    Ok(finish(lines))
}

fn render(bosses: &Value, leveling: &Value) -> Result<Vec<String>> {
    let has_data = |boss: &Value| {
        boss.as_object()
            .is_some_and(|b| b.keys().any(|k| k == "xp" || k.starts_with("boss_kills")))
    };
    let Some(bosses) = bosses
        .as_object()
        .filter(|bosses| bosses.values().any(has_data))
    else {
        return Ok(vec!["Slayers: no data".to_string()]);
    };
    let total_xp = bosses
        .values()
        .fold(0.0, |total, boss| total + amount(&boss["xp"]));
    let mut lines = vec![format!("Total slayer XP {}", num(total_xp))];
    for (id, boss) in bosses.iter().filter(|(_, boss)| has_data(boss)) {
        lines.push(boss_line(id, boss, leveling)?);
    }
    Ok(lines)
}

fn boss_line(id: &str, boss: &Value, leveling: &Value) -> Result<String> {
    let thresholds = total_xp_per_level(leveling, id)?;
    let xp = amount(&boss["xp"]);
    let (level, _) = level_from_totals(xp, &thresholds);
    let next = match thresholds.get(level) {
        Some(next) => format!("{} XP to level {}", num(next - xp), level + 1),
        None => "max level".to_string(),
    };
    // The API omits tiers never killed, so a gap does not end the list.
    let mut tiers: Vec<f64> = (0..5)
        .map(|tier| amount(&boss[format!("boss_kills_tier_{tier}")]))
        .collect();
    while tiers.last() == Some(&0.0) {
        tiers.pop();
    }
    let kills = tiers.iter().fold(0.0, |total, count| total + count);
    let by_tier: Vec<String> = tiers
        .iter()
        .enumerate()
        .map(|(tier, count)| format!("T{} {}", tier + 1, num(*count)))
        .collect();
    Ok(format!(
        "{} ({id}): level {level}, {} XP, {next}, {} kills ({})",
        boss_name(leveling, id),
        num(xp),
        num(kills),
        by_tier.join(", ")
    ))
}

/// Total XP needed for each level of a boss, from the NEU `slayer_xp` table.
fn total_xp_per_level(leveling: &Value, id: &str) -> Result<Vec<f64>> {
    leveling["slayer_xp"][id]
        .as_array()
        .with_context(|| format!("no slayer XP table for {id}"))?
        .iter()
        .map(|xp| {
            xp.as_f64()
                .with_context(|| format!("bad slayer XP table for {id}"))
        })
        .collect()
}

/// Display name of a boss id, e.g. `zombie` -> `Revenant Horror`.
fn boss_name(leveling: &Value, id: &str) -> String {
    leveling["fancy_name_to_slayer"]
        .as_object()
        .into_iter()
        .flatten()
        .find(|(_, slayer)| slayer.as_str() == Some(id))
        .map_or_else(|| title(id), |(name, _)| name.clone())
}

fn amount(value: &Value) -> f64 {
    value.as_f64().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reports_level_progress_and_kills() {
        let leveling = json!({
            "slayer_xp": {"zombie": [5, 15, 200, 1000, 5000, 20000, 100000, 400000, 1000000]},
            "fancy_name_to_slayer": {"Revenant Horror": "zombie"},
        });
        let boss = json!({
            "xp": 404000,
            "boss_kills_tier_0": 5,
            "boss_kills_tier_1": 5,
            "boss_kills_tier_2": 6,
            "boss_kills_tier_3": 202,
        });
        assert_eq!(
            boss_line("zombie", &boss, &leveling).unwrap(),
            "Revenant Horror (zombie): level 8, 404k XP, 596k XP to level 9, 218 kills (T1 5, T2 5, T3 6, T4 202)"
        );
    }

    #[test]
    fn reports_max_level() {
        let leveling = json!({"slayer_xp": {"vampire": [20, 75]}});
        let boss = json!({"xp": 500});
        let line = boss_line("vampire", &boss, &leveling).unwrap();
        assert_eq!(
            line,
            "Vampire (vampire): level 2, 500 XP, max level, 0 kills ()"
        );
    }
}
