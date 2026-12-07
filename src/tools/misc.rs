//! Essence, kills and deaths, Crimson Isle, rift, bestiary and museum of the selected member.

use anyhow::{Result, bail};
use serde_json::{Map, Value};

use crate::{
    App,
    args::{SectionArgs, limit},
    format::{finish, matches, num, paged, title},
    profile::Profile,
    tools::museum,
};

const SECTIONS: [&str; 6] = ["essence", "kills", "crimson", "rift", "bestiary", "museum"];
const LIST_LIMIT: usize = 10;
const TIMECHARMS: usize = 8;

pub async fn run(app: &App, args: &SectionArgs) -> Result<String> {
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    // The museum is a separate request, unlike the other sections.
    if args.section().as_deref() == Some("museum") {
        let data = app.hypixel.museum(profile.id(), args.force).await?;
        let table = app.neu.constants("museum.json").await?;
        let mut lines = vec![profile.header()];
        museum::render(
            &mut lines,
            &data["members"][profile.player.uuid.as_str()],
            &table,
            args.query(),
            limit(args.limit, 50),
            args.offset,
        );
        return Ok(finish(lines));
    }
    render(&profile.header(), profile.member(), args)
}

fn render(header: &str, member: &Value, args: &SectionArgs) -> Result<String> {
    let section = args.section();
    let query = args.query();
    let count = limit(args.limit, LIST_LIMIT);

    let mut lines = vec![header.to_string()];
    match section.as_deref() {
        None => {
            args.reject("the misc summary", &["query", "limit", "offset"])?;
            lines.extend(summary(member));
        }
        Some("essence") => {
            let (head, rows) = essence(member);
            lines.push(head);
            let rows: Vec<String> = rows
                .into_iter()
                .filter(|row| {
                    query.is_none_or(|q| matches(row.split(':').next().unwrap_or(row), q))
                })
                .collect();
            paged(&mut lines, &rows, args.offset, limit(args.limit, 50));
        }
        Some("kills") => kills(&mut lines, member, query, count, args.offset),
        Some("crimson") => {
            args.reject("misc crimson", &["query", "limit", "offset"])?;
            lines.extend(crimson(member));
        }
        Some("rift") => {
            args.reject("misc rift", &["query", "limit", "offset"])?;
            lines.extend(rift(member));
        }
        Some("bestiary") => bestiary(&mut lines, member, query, count, args.offset),
        Some(other) => bail!("unknown section '{other}', valid: {}", SECTIONS.join(", ")),
    }
    Ok(finish(lines))
}

fn summary(member: &Value) -> Vec<String> {
    let kills = member["player_stats"]["kills"].as_object().map(total);
    let deaths = member["player_stats"]["deaths"].as_object().map(total);
    let held = member["currencies"]["essence"].as_object();
    let essence = held.filter(|e| !e.is_empty()).map(|e| {
        e.values()
            .filter_map(|v| v["current"].as_f64())
            .sum::<f64>()
    });
    let nether = &member["nether_island_player_data"];
    let faction = match nether["selected_faction"].as_str() {
        Some(faction) => title(faction),
        None if nether.is_object() => "not selected".to_string(),
        None => "no data".to_string(),
    };
    let motes = member["currencies"]["motes_purse"].as_f64();
    let visits = member["player_stats"]["rift"]["visits"].as_f64();
    let milestone = member["bestiary"]["milestone"]["last_claimed_milestone"].as_f64();

    vec![
        essence.map_or("essence: no data".to_string(), |e| {
            format!("essence: {} total", num(e))
        }),
        format!("kills: {}, deaths {}", figure(kills), figure(deaths)),
        format!("crimson: faction {faction}"),
        format!("rift: motes {}, visits {}", figure(motes), figure(visits)),
        format!("bestiary: last milestone {}", figure(milestone)),
        format!("sections: {}", SECTIONS.join(", ")),
    ]
}

/// Headline and one row per essence held.
fn essence(member: &Value) -> (String, Vec<String>) {
    let essence = member["currencies"]["essence"].as_object();
    let Some(essence) = essence.filter(|e| !e.is_empty()) else {
        return (unavailable("essence").concat(), Vec::new());
    };
    let mut rows: Vec<(String, f64)> = essence
        .iter()
        .filter_map(|(id, v)| Some((title(id), v["current"].as_f64()?)))
        .collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let sum: f64 = rows.iter().map(|(_, amount)| amount).sum();
    let rows = rows
        .iter()
        .filter(|(_, amount)| *amount > 0.0)
        .map(|(name, amount)| format!("{name}: {}", num(*amount)))
        .collect();
    (format!("essence: {} total", num(sum)), rows)
}

fn kills(
    lines: &mut Vec<String>,
    member: &Value,
    query: Option<&str>,
    count: usize,
    offset: usize,
) {
    let stats = &member["player_stats"];
    let (Some(kills), Some(deaths)) = (stats["kills"].as_object(), stats["deaths"].as_object())
    else {
        lines.extend(unavailable("kills"));
        return;
    };
    let kill_counts = mob_counts(kills);
    lines.push(format!(
        "kills: {} total, {} mobs",
        num(total(kills)),
        kill_counts.len()
    ));
    paged(lines, &mob_rows(&kill_counts, query), offset, count);
    lines.push(format!("deaths: {} total", num(total(deaths))));
    paged(lines, &mob_rows(&mob_counts(deaths), query), offset, count);
}

fn crimson(member: &Value) -> Vec<String> {
    let nether = &member["nether_island_player_data"];
    let Some(nether) = nether.as_object() else {
        return unavailable("crimson");
    };
    let faction = match nether.get("selected_faction").and_then(Value::as_str) {
        Some(faction) => title(faction),
        None => "not selected".to_string(),
    };
    let mut lines = vec![format!("faction: {faction}")];

    let reputations: Vec<String> = nether
        .iter()
        .filter_map(|(key, value)| {
            let faction = key.strip_suffix("_reputation")?;
            Some(format!("{} {}", title(faction), num(value.as_f64()?)))
        })
        .collect();
    if !reputations.is_empty() {
        lines.push(format!("reputation: {}", reputations.join(", ")));
    }

    if let Some(tiers) = nether["kuudra_completed_tiers"].as_object() {
        let completions: Vec<String> = tiers
            .iter()
            .filter(|(key, _)| !key.starts_with("highest_wave"))
            .filter_map(|(key, value)| {
                let label = if key == "none" { "basic" } else { key.as_str() };
                Some(format!("{} {}", title(label), num(value.as_f64()?)))
            })
            .collect();
        lines.push(format!("kuudra completions: {}", completions.join(", ")));
    }

    let points: Vec<String> = nether["dojo"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| {
            let challenge = key.strip_prefix("dojo_points_")?;
            Some(format!("{} {}", title(challenge), num(value.as_f64()?)))
        })
        .collect();
    if !points.is_empty() {
        lines.push(format!("dojo points: {}", points.join(", ")));
    }
    lines
}

fn rift(member: &Value) -> Vec<String> {
    let stats = &member["player_stats"]["rift"];
    let purse = member["currencies"]["motes_purse"].as_f64();
    let lifetime = stats["lifetime_motes_earned"].as_f64();
    let orbs = stats["motes_orb_pickup"].as_f64();
    let visits = stats["visits"].as_f64();
    let souls = member["rift"]["enigma"]["found_souls"]
        .as_array()
        .map(Vec::len);
    if purse.is_none() && visits.is_none() && souls.is_none() {
        return unavailable("rift");
    }
    let mut lines = vec![
        format!(
            "motes: {} purse, {} lifetime, {} orb pickups",
            figure(purse),
            figure(lifetime),
            figure(orbs)
        ),
        format!("visits: {}", figure(visits)),
        format!(
            "enigma souls found: {}",
            souls.map_or("-".to_string(), |n| n.to_string())
        ),
    ];
    lines.push(timecharms(&member["rift"]["gallery"]["secured_trophies"]));
    lines
}

fn timecharms(trophies: &Value) -> String {
    let Some(trophies) = trophies.as_array() else {
        return "timecharms: no data".to_string();
    };
    let names: Vec<String> = trophies
        .iter()
        .filter_map(|t| t["type"].as_str().map(title))
        .collect();
    format!(
        "timecharms {}/{TIMECHARMS}: {}",
        names.len(),
        names.join(", ")
    )
}

fn bestiary(
    lines: &mut Vec<String>,
    member: &Value,
    query: Option<&str>,
    count: usize,
    offset: usize,
) {
    let bestiary = &member["bestiary"];
    let Some(kills) = bestiary["kills"].as_object() else {
        lines.extend(unavailable("bestiary"));
        return;
    };
    let milestone = bestiary["milestone"]["last_claimed_milestone"].as_f64();
    let counts = mob_counts(kills);
    lines.push(format!(
        "bestiary: last milestone {}, {} entries",
        figure(milestone),
        counts.len()
    ));
    paged(lines, &mob_rows(&counts, query), offset, count);
}

/// Entries of a kill or death counter, without its `total` key.
fn mob_counts(map: &Map<String, Value>) -> Vec<(&str, f64)> {
    map.iter()
        .filter(|(id, _)| id.as_str() != "total")
        .filter_map(|(id, value)| Some((id.as_str(), value.as_f64()?)))
        .collect()
}

fn total(map: &Map<String, Value>) -> f64 {
    mob_counts(map).iter().map(|(_, n)| n).sum()
}

/// Matching mobs, most frequent first.
fn mob_rows(counts: &[(&str, f64)], query: Option<&str>) -> Vec<String> {
    let mut matched: Vec<&(&str, f64)> = counts
        .iter()
        .filter(|(id, _)| query.is_none_or(|q| matches(id, q)))
        .collect();
    matched.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    matched
        .into_iter()
        .map(|(id, n)| format!("{}: {}", title(id), num(*n)))
        .collect()
}

fn figure(value: Option<f64>) -> String {
    value.map_or("no data".to_string(), num)
}

fn unavailable(section: &str) -> Vec<String> {
    vec![format!(
        "{section}: no data (API disabled or section missing?)"
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(section: Option<&str>, query: Option<&str>) -> SectionArgs {
        SectionArgs {
            player: None,
            profile: None,
            section: section.map(str::to_string),
            query: query.map(str::to_string),
            limit: (section == Some("kills")).then_some(2),
            offset: 0,
            force: false,
        }
    }

    fn member() -> Value {
        json!({
            "currencies": {"motes_purse": 1500.0, "essence": {
                "UNDEAD": {"current": 5000.0}, "ICE": {"current": 31.0}, "GOLD": {"current": 0.0}
            }},
            "player_stats": {
                "kills": {"total": 3000.0, "zombie": 2000.0, "spider": 900.0, "creeper": 100.0},
                "deaths": {"total": 5.0, "void": 4.0, "trap": 1.0},
                "rift": {"visits": 87.0, "lifetime_motes_earned": 610000.0, "motes_orb_pickup": 20.0}
            },
            "nether_island_player_data": {
                "selected_faction": "mages",
                "mages_reputation": 5900.0,
                "barbarians_reputation": -5.0,
                "mages_reputation_highest": 5925,
                "kuudra_completed_tiers": {"none": 2, "hot": 4, "highest_wave_hot": 12},
                "dojo": {"dojo_points_archer": 904, "dojo_time_archer": 120000}
            },
            "rift": {"enigma": {"found_souls": ["TELKAR", "RIFT_1"]}},
            "bestiary": {"milestone": {"last_claimed_milestone": 168}, "kills": {
                "zombie_30": 9251.0, "ice_walker_45": 2646.0
            }}
        })
    }

    #[test]
    fn renders_kills_with_query_and_limit() {
        let out = render("Peach", &member(), &args(Some("kills"), Some("z"))).unwrap();
        assert_eq!(
            out,
            "Peach\nkills: 3k total, 3 mobs\nZombie: 2k\ndeaths: 5 total"
        );
    }

    #[test]
    fn renders_crimson_and_rift() {
        let crimson = render("Peach", &member(), &args(Some("crimson"), None)).unwrap();
        assert!(crimson.contains("faction: Mages"));
        assert!(crimson.contains("reputation: Barbarians -5, Mages 5.9k"));
        assert!(!crimson.contains("highest"));
        assert!(crimson.contains("kuudra completions: Hot 4, Basic 2"));
        assert!(crimson.contains("dojo points: Archer 904"));

        let rift = render("Peach", &member(), &args(Some("rift"), None)).unwrap();
        assert!(rift.contains("motes: 1.5k purse, 610k lifetime, 20 orb pickups"));
        assert!(rift.contains("visits: 87"));
        assert!(rift.contains("enigma souls found: 2"));
    }

    #[test]
    fn summary_and_unknown_section() {
        let out = render("Peach", &member(), &args(None, None)).unwrap();
        assert!(out.contains("essence: 5.03k total"));
        assert!(render("Peach", &member(), &args(Some("nope"), None)).is_err());
    }
}
