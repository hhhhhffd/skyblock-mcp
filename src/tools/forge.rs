//! Forge: when each forging item is ready, using NEU forge durations and Quick Forge.

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{
    App,
    args::PlayerArgs,
    format::{finish, title},
    profile::Profile,
    tools::calendar::{now_secs, span, utc},
};

pub struct Process {
    /// Forge key in the API, e.g. `forge_1`.
    pub forge: String,
    pub slot: i64,
    pub item: String,
    /// Unix seconds when the process started.
    pub started: i64,
    /// Unix seconds when it is ready, or why that is unknown.
    pub ready: Result<i64, String>,
}

pub async fn run(app: &App, args: &PlayerArgs) -> Result<String> {
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let member = profile.member();
    let now = now_secs()?;
    let processes = processes(app, member).await?;

    let mut lines = vec![profile.header()];
    lines.push(format!(
        "Quick Forge: -{}% forge time",
        quick_forge_reduction(member)
    ));
    match app.hypixel.election(args.force).await {
        Ok(election) if molten_forge(&election) => lines.push(
            "Molten Forge is active: processes started during its term may finish up to 25% sooner, not included below"
                .to_string(),
        ),
        Ok(_) => {}
        Err(error) => lines.push(format!(
            "Mayor unavailable, Molten Forge not checked: {error:#}"
        )),
    }
    if processes.is_empty() {
        lines.push("no forge processes".to_string());
    }
    lines.extend(processes.iter().map(|process| process_line(process, now)));
    lines.push("Gemstone Gauntlet reductions are not visible in the API.".to_string());
    Ok(finish(lines))
}

/// Every forge process of a member, sorted by forge and slot, with its ready time. Durations come
/// from NEU and Quick Forge; the Molten Forge perk is not included.
pub async fn processes(app: &App, member: &Value) -> Result<Vec<Process>> {
    let reduction = quick_forge_reduction(member);
    let mut found = Vec::new();
    for (forge, slots) in member["forge"]["forge_processes"]
        .as_object()
        .into_iter()
        .flatten()
    {
        for process in slots.as_object().into_iter().flatten().map(|(_, p)| p) {
            let id = process["id"]
                .as_str()
                .with_context(|| format!("{forge} process has no id"))?;
            let started = process["startTime"]
                .as_i64()
                .with_context(|| format!("{forge} process {id} has no startTime"))?
                / 1000;
            let slot = process["slot"]
                .as_i64()
                .with_context(|| format!("{forge} process {id} has no slot"))?;
            let pet = process["type"] == "PETS";
            let ready = match duration(app, id, pet).await {
                Ok(seconds) => Ok(ready_at(started, seconds, reduction)),
                Err(error) => Err(format!("{error:#}")),
            };
            found.push(Process {
                forge: forge.clone(),
                slot,
                item: item_name(id, pet),
                started,
                ready,
            });
        }
    }
    found.sort_by_key(|process| (process.forge.clone(), process.slot));
    Ok(found)
}

/// Tiers tried for a forged pet, most likely first. NEU stores a pet as `<TYPE>;<tier>`, and only
/// the tier that is forged has a forge recipe; Legendary (4) is the usual one.
const PET_TIERS: [u8; 6] = [4, 3, 5, 2, 1, 0];

/// NEU item ids to try for a forge process. A pet is forged by its type, so its id is `AMMONITE`
/// and the NEU file is `AMMONITE;<tier>`.
fn neu_ids(id: &str, pet: bool) -> Vec<String> {
    if pet {
        PET_TIERS
            .iter()
            .map(|tier| format!("{id};{tier}"))
            .collect()
    } else {
        vec![id.to_string()]
    }
}

/// Forge time of an item in seconds, from its NEU forge recipe.
async fn duration(app: &App, id: &str, pet: bool) -> Result<u64> {
    let mut last_failure = None;
    for neu_id in neu_ids(id, pet) {
        let item = match app.neu.item(&neu_id).await {
            Ok(item) => item,
            Err(error) => {
                last_failure = Some(error);
                continue;
            }
        };
        let seconds = item["recipes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|recipe| recipe["type"] == "forge")
            .and_then(|recipe| recipe["duration"].as_u64());
        if let Some(seconds) = seconds {
            return Ok(seconds);
        }
    }
    match last_failure {
        Some(error) => Err(error.context(format!("no NEU forge recipe for {id}"))),
        None => bail!("NEU has no forge recipe with a duration for {id}"),
    }
}

/// Unix seconds when a process started at `started` and taking `seconds` finishes, with `reduction`
/// percent of the time removed.
fn ready_at(started: i64, seconds: u64, reduction: f64) -> i64 {
    started + (seconds as f64 * (1.0 - reduction / 100.0)).round() as i64
}

/// Percent of forge time Quick Forge removes, from the member's mining skill tree.
fn quick_forge_reduction(member: &Value) -> f64 {
    let mining = &member["skill_tree"]["nodes"]["mining"];
    if mining["toggle_quick_forge"] == false {
        return 0.0;
    }
    match mining["quick_forge"].as_u64() {
        None | Some(0) => 0.0,
        Some(level) if level >= 20 => 30.0,
        Some(level) => 10.0 + 0.5 * level as f64,
    }
}

/// Whether the mayor or the minister has the Molten Forge perk, which shortens forging further.
fn molten_forge(election: &Value) -> bool {
    let mayor = &election["mayor"];
    mayor["perks"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|perk| perk["name"] == "Molten Forge")
        || mayor["minister"]["perk"]["name"] == "Molten Forge"
}

/// `ENCHANTED_GLACITE` style ids are items; `AMMONITE;4` and `AMMONITE` of type PETS are pets.
fn item_name(id: &str, pet: bool) -> String {
    match id.split_once(';') {
        Some((pet_type, _)) => format!("{} pet", title(pet_type)),
        None if pet => format!("{} pet", title(id)),
        None => title(id),
    }
}

fn process_line(process: &Process, now: i64) -> String {
    let label = format!("{} slot {}: {}", process.forge, process.slot, process.item);
    match &process.ready {
        Ok(ready) if *ready <= now => format!("{label}, READY"),
        Ok(ready) => format!("{label}, ready {}, in {}", utc(*ready), span(ready - now)),
        Err(reason) => format!(
            "{label}, started {}, duration unknown: {reason}",
            utc(process.started)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn quick_forge_follows_the_level() {
        let member = |mining: Value| json!({"skill_tree": {"nodes": {"mining": mining}}});
        assert_eq!(
            quick_forge_reduction(&member(json!({"quick_forge": 20}))),
            30.0
        );
        assert_eq!(
            quick_forge_reduction(&member(json!({"quick_forge": 5}))),
            12.5
        );
        assert_eq!(
            quick_forge_reduction(&member(json!({"quick_forge": 0}))),
            0.0
        );
        assert_eq!(
            quick_forge_reduction(&member(
                json!({"quick_forge": 20, "toggle_quick_forge": false})
            )),
            0.0
        );
        assert_eq!(quick_forge_reduction(&json!({})), 0.0);
    }

    #[test]
    fn shortens_glacite_amalgamation_as_in_game() {
        // Base 14400 s with Quick Forge 20 is 10080 s.
        assert_eq!(ready_at(1000, 14400, 30.0), 1000 + 10080);
        assert_eq!(ready_at(0, 14400, 0.0), 14400);
    }

    #[test]
    fn detects_molten_forge_in_mayor_or_minister_perks() {
        let election = |mayor: Value| json!({ "mayor": mayor });
        assert!(molten_forge(&election(json!({
            "perks": [{"name": "Molten Forge"}]
        }))));
        assert!(molten_forge(&election(json!({
            "minister": {"perk": {"name": "Molten Forge"}}
        }))));
        assert!(!molten_forge(&election(json!({
            "perks": [{"name": "Shopping Spree"}],
            "minister": {"perk": {"name": "Huntress' Intuition"}}
        }))));
    }

    #[test]
    fn names_items_and_pets() {
        assert_eq!(
            item_name("GLACITE_AMALGAMATION", false),
            "Glacite Amalgamation"
        );
        assert_eq!(item_name("AMMONITE;4", false), "Ammonite pet");
        assert_eq!(item_name("AMMONITE", true), "Ammonite pet");
    }

    #[test]
    fn forged_pet_is_looked_up_by_tier() {
        let ids = neu_ids("AMMONITE", true);
        assert_eq!(ids[0], "AMMONITE;4");
        assert!(!ids.contains(&"AMMONITE".to_string()));
        assert_eq!(
            neu_ids("GLACITE_AMALGAMATION", false),
            ["GLACITE_AMALGAMATION"]
        );
    }
}
