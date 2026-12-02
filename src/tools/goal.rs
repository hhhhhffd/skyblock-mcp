//! The `goal` tool: records what the player wants to reach. Tracked goals are checked against the
//! server owner's profile whenever they are listed or changed; a goal that is reached is marked done
//! and stays done.

use std::{collections::HashMap, sync::Arc};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use crate::{
    App,
    args::{GoalArgs, check_text},
    format::{check_length, finish, num, squash, title},
    goals::{Goal, Track},
    profile::Profile,
    tools::{
        calendar::now_secs,
        inventory, item, networth,
        overview::date,
        pets::RARITIES,
        skills,
        slang::{self, Market},
    },
};

const NUMERIC_TRACKS: [&str; 4] = ["purse", "bank", "networth", "magical_power"];
const KUUDRA_TIERS: [&str; 5] = ["basic", "hot", "burning", "fiery", "infernal"];

pub async fn run(app: &App, args: &GoalArgs) -> Result<String> {
    let now = now_secs()?;
    match args.action.trim() {
        "add" => add(app, args, now).await,
        "list" => {
            reject(args, "list", &[])?;
            let goals = app.goals.list();
            if goals.is_empty() {
                return Ok("no goals".to_string());
            }
            Ok(finish(report(app, goals, now).await?))
        }
        "edit" => edit(app, args, now).await,
        "remove" => {
            reject(args, "remove", &["id"])?;
            let id = args
                .id
                .context("remove needs id, as listed by action list")?;
            let goal = app.goals.remove(id)?;
            Ok(format!("goal #{} removed: {}", goal.id, goal.text))
        }
        other => bail!("action must be add, list, edit or remove, not '{other}'"),
    }
}

/// Rejects the arguments that do not apply to the action: they would be silently ignored.
fn reject(args: &GoalArgs, action: &str, allowed: &[&str]) -> Result<()> {
    let given = [
        ("id", args.id.is_some()),
        ("text", args.text.is_some()),
        ("track", args.track.is_some()),
        ("target", args.target.is_some()),
        ("item", args.item.is_some()),
        ("rarity", args.rarity.is_some()),
        ("name", args.name.is_some()),
        ("done", args.done.is_some()),
    ];
    for (name, set) in given {
        if set && !allowed.contains(&name) {
            bail!("{name} does not apply to {action}");
        }
    }
    Ok(())
}

async fn add(app: &App, args: &GoalArgs, now: i64) -> Result<String> {
    reject(
        args,
        "add",
        &["text", "track", "target", "item", "rarity", "name"],
    )?;
    let text = goal_text(args.text.as_deref())?;
    let track = track_of(app, args.track.as_deref().unwrap_or("none"), args).await?;
    let id = app.goals.add(now, text, track)?;
    let goal = app.goals.get(id)?;
    Ok(finish(report(app, vec![goal], now).await?))
}

async fn edit(app: &App, args: &GoalArgs, now: i64) -> Result<String> {
    reject(
        args,
        "edit",
        &[
            "id", "text", "track", "target", "item", "rarity", "name", "done",
        ],
    )?;
    let id = args.id.context("edit needs id, as listed by action list")?;
    let changes_track = args.track.is_some()
        || args.target.is_some()
        || args.item.is_some()
        || args.rarity.is_some()
        || args.name.is_some();
    if args.text.is_none() && !changes_track && args.done.is_none() {
        bail!("edit needs text, track, target, item, rarity, name or done");
    }
    let mut goal = app.goals.get(id)?;
    if let Some(text) = args.text.as_deref() {
        goal.text = goal_text(Some(text))?;
    }
    if changes_track {
        let kind = match (args.track.as_deref(), &goal.track) {
            (Some(kind), _) => kind.trim().to_string(),
            (None, Some(track)) => track.metric().to_string(),
            (None, None) => {
                bail!("track is needed to set target, item, rarity or name on a goal without one")
            }
        };
        // Values the edit leaves out stay as the goal has them, e.g. the item of a rarity change.
        let track_args = match (&args.track, &goal.track) {
            (None, Some(track)) => keep_track_values(args, track),
            _ => args.clone(),
        };
        let track = track_of(app, &kind, &track_args).await?;
        // A changed track starts over: the goal is checked again and may be reached at once.
        if track != goal.track {
            goal.track = track;
            goal.completed = None;
        }
    }
    if let Some(done) = args.done {
        if goal.track.is_some() {
            bail!(
                "goal #{id} is tracked, so its progress decides whether it is done: edit track none to mark it by hand"
            );
        }
        goal.completed = if done {
            goal.completed.or(Some(now))
        } else {
            None
        };
    }
    app.goals.replace(goal.clone())?;
    Ok(finish(report(app, vec![goal], now).await?))
}

fn goal_text(text: Option<&str>) -> Result<String> {
    let text = text.map(str::trim).unwrap_or_default();
    if text.is_empty() {
        bail!(r#"text is required, pass e.g. {{"text": "craft a Terminator"}}"#);
    }
    check_length("text", text)?;
    Ok(text.to_string())
}

/// The track a kind and its arguments describe; `None` for a goal the player marks done by hand.
async fn track_of(app: &App, kind: &str, args: &GoalArgs) -> Result<Option<Track>> {
    let kind = kind.trim();
    let counted = matches!(kind, "kuudra" | "dungeon");
    let known =
        matches!(kind, "none" | "item" | "skill") || counted || NUMERIC_TRACKS.contains(&kind);
    if !known {
        bail!(
            "track must be none, purse, bank, networth, magical_power, item, skill, kuudra or dungeon, not '{kind}'"
        );
    }
    let takes_target = counted || kind == "skill" || NUMERIC_TRACKS.contains(&kind);
    if !takes_target && args.target.is_some() {
        bail!("target does not apply to {kind}");
    }
    if kind != "item" && args.item.is_some() {
        bail!("item does not apply to {kind}");
    }
    if kind != "item" && args.rarity.is_some() {
        bail!("rarity does not apply to {kind}");
    }
    let takes_name = counted || kind == "skill";
    if !takes_name && args.name.is_some() {
        bail!("name does not apply to {kind}");
    }
    Ok(match kind {
        "none" => None,
        "purse" => Some(Track::Purse {
            target: amount(args, kind)?,
        }),
        "bank" => Some(Track::Bank {
            target: amount(args, kind)?,
        }),
        "networth" => Some(Track::Networth {
            target: amount(args, kind)?,
        }),
        "magical_power" => Some(Track::MagicalPower {
            target: amount(args, kind)?,
        }),
        "skill" => Some(skill_track(app, args).await?),
        "kuudra" => Some(Track::Kuudra {
            tier: kuudra_tier(args.name.as_deref())?,
            target: completions(args)?,
        }),
        "dungeon" => Some(Track::Dungeon {
            floor: dungeon_floor(args.name.as_deref())?,
            target: completions(args)?,
        }),
        _ => Some(item_track(app, args).await?),
    })
}

/// The arguments of an edit that keeps the track kind: what the edit does not give is the goal's own.
fn keep_track_values(args: &GoalArgs, track: &Track) -> GoalArgs {
    let mut kept = args.clone();
    match track {
        Track::Purse { target }
        | Track::Bank { target }
        | Track::Networth { target }
        | Track::MagicalPower { target } => {
            kept.target.get_or_insert(*target);
        }
        Track::Item { id, rarity, .. } => {
            kept.item.get_or_insert_with(|| id.clone());
            if let Some(rarity) = rarity {
                kept.rarity.get_or_insert_with(|| rarity.clone());
            }
        }
        Track::Skill { name, target }
        | Track::Kuudra { tier: name, target }
        | Track::Dungeon {
            floor: name,
            target,
        } => {
            kept.name.get_or_insert_with(|| name.clone());
            kept.target.get_or_insert(*target);
        }
    }
    kept
}

/// The value to reach, in coins or magical power.
fn amount(args: &GoalArgs, kind: &str) -> Result<f64> {
    let target = args
        .target
        .with_context(|| format!("{kind} needs target, the value to reach, e.g. 5000000000"))?;
    if !(target.is_finite() && target > 0.0) {
        bail!("target must be a positive number");
    }
    Ok(target)
}

/// A level or a count: a whole number from 1 up.
fn whole_count(value: f64, what: &str) -> Result<f64> {
    if !(value.is_finite() && value >= 1.0 && value.fract() == 0.0) {
        bail!("{what} must be a whole number, at least 1");
    }
    Ok(value)
}

/// Completions to reach, one by default.
fn completions(args: &GoalArgs) -> Result<f64> {
    whole_count(args.target.unwrap_or(1.0), "completions")
}

async fn skill_track(app: &App, args: &GoalArgs) -> Result<Track> {
    let name = args.name.as_deref().map(str::trim).unwrap_or_default();
    let tables = app.hypixel.skill_tables(false).await?;
    let known = tables["skills"]
        .as_object()
        .context("skill tables have no skills")?;
    let Some(skill) = known.keys().find(|skill| skill.eq_ignore_ascii_case(name)) else {
        let mut names: Vec<String> = known.keys().map(|skill| skill.to_lowercase()).collect();
        names.sort();
        bail!("name must be a skill, one of: {}", names.join(", "));
    };
    let level = args
        .target
        .context("skill needs target, the level to reach, e.g. 60")?;
    Ok(Track::Skill {
        name: skill.clone(),
        target: whole_count(level, "skill level")?,
    })
}

fn kuudra_tier(name: Option<&str>) -> Result<String> {
    let tier = name
        .map(|name| name.trim().to_lowercase())
        .unwrap_or_default();
    if !KUUDRA_TIERS.contains(&tier.as_str()) {
        bail!("name must be a Kuudra tier: {}", KUUDRA_TIERS.join(", "));
    }
    Ok(tier)
}

fn dungeon_floor(name: Option<&str>) -> Result<String> {
    let floor = name
        .map(|name| name.trim().to_uppercase())
        .unwrap_or_default();
    let valid = matches!(floor.as_bytes(), [b'F' | b'M', number] if (b'1'..=b'7').contains(number));
    if !valid {
        bail!("name must be a dungeon floor: F1 to F7 (Catacombs) or M1 to M7 (Master Mode)");
    }
    Ok(floor)
}

async fn item_track(app: &App, args: &GoalArgs) -> Result<Track> {
    let query = args.item.as_deref().unwrap_or_default();
    check_text("item", query, r#"{"item": "terminator"}"#)?;
    let items = app.hypixel.items(false).await?;
    let pets = app.neu.constants("pets.json").await?;
    let mut names = item::names(&items);
    // Pets are not in the item list: their types are named by NEU's pet constants.
    for id in pets["pet_types"]
        .as_object()
        .into_iter()
        .flat_map(|types| types.keys())
    {
        let name = pets["id_to_display_name"][id]
            .as_str()
            .map_or_else(|| title(id), str::to_string);
        names.entry(id.as_str()).or_insert(name);
    }
    let Some(located) = slang::locate(app, query, |query| exact_id(&names, query)).await? else {
        bail!(slang::not_found(app, Market::Items, query).await?);
    };
    let id = located.value;
    let is_pet = pets["pet_types"].get(id.as_str()).is_some();
    let rarity = match (
        args.rarity.as_deref().map(|r| r.trim().to_uppercase()),
        is_pet,
    ) {
        (Some(rarity), true) => {
            if !RARITIES.contains(&rarity.as_str()) {
                bail!("rarity must be one of: {}", RARITIES.join(", "));
            }
            Some(rarity)
        }
        (Some(_), false) => bail!("rarity applies to pets only, {id} is not a pet"),
        (None, true) => {
            bail!(
                "{id} is a pet: give its rarity, e.g. legendary, since a pet of another rarity does not count"
            )
        }
        (None, false) => None,
    };
    let name = names
        .get(id.as_str())
        .cloned()
        .unwrap_or_else(|| id.clone());
    Ok(Track::Item { id, name, rarity })
}

/// The SkyBlock id of the item a query names: the id itself, or else an item with that name.
fn exact_id(names: &HashMap<&str, String>, query: &str) -> Option<String> {
    let wanted = squash(query);
    names
        .iter()
        .filter(|(id, name)| squash(id) == wanted || squash(name) == wanted)
        .map(|(id, _)| id.to_string())
        .min()
}

/// Sources the tracked goals are checked against: the server owner's profile, the item names and
/// the skill tables.
struct Sources {
    profile: Profile,
    items: Arc<Value>,
    tables: Arc<Value>,
}

impl Sources {
    async fn load(app: &App) -> Result<Self> {
        let profile = Profile::load(app, None, None, false).await?;
        let items = app.hypixel.items(false).await?;
        let tables = app.hypixel.skill_tables(false).await?;
        Ok(Self {
            profile,
            items,
            tables,
        })
    }
}

struct Progress {
    reached: bool,
    shown: String,
}

fn measured(label: &str, current: f64, target: f64) -> Progress {
    Progress {
        reached: current >= target,
        shown: format!("{label} {} of {}", num(current), num(target)),
    }
}

async fn progress(app: &App, sources: &Sources, track: &Track) -> Result<Progress> {
    let member = sources.profile.member();
    Ok(match track {
        Track::Purse { target } => measured(
            track.metric(),
            member["currencies"]["coin_purse"]
                .as_f64()
                .context("the purse is not in the profile data")?,
            *target,
        ),
        Track::Bank { target } => measured(
            track.metric(),
            sources.profile.data()["banking"]["balance"]
                .as_f64()
                .context("bank unavailable (banking API disabled)")?,
            *target,
        ),
        Track::Networth { target } => measured(
            track.metric(),
            networth::total(app, &sources.profile, false).await?,
            *target,
        ),
        Track::MagicalPower { target } => measured(
            track.metric(),
            member["accessory_bag_storage"]["highest_magical_power"]
                .as_f64()
                .context("magical power is not in the profile data")?,
            *target,
        ),
        Track::Item { id, rarity, .. } => {
            let owned = owns(member, &item::names(&sources.items), id, rarity.as_deref())?;
            Progress {
                reached: owned,
                shown: if owned { "owned" } else { "not owned" }.to_string(),
            }
        }
        Track::Skill { name, target } => {
            let level = skills::levels(member, &sources.tables)?
                .into_iter()
                .find(|skill| skill.name == *name)
                .map_or(0.0, |skill| skill.level as f64);
            measured(&format!("{} level", name.to_lowercase()), level, *target)
        }
        Track::Kuudra { tier, target } => {
            let nether = &member["nether_island_player_data"];
            if nether.is_null() {
                bail!("nether island data is not in the profile");
            }
            // The API leaves out a tier never completed, which counts as zero.
            let key = if tier == "basic" {
                "none"
            } else {
                tier.as_str()
            };
            let count = nether["kuudra_completed_tiers"][key]
                .as_f64()
                .unwrap_or(0.0);
            measured(&format!("{tier} Kuudra completions"), count, *target)
        }
        Track::Dungeon { floor, target } => {
            let dungeon_types = member["dungeons"]["dungeon_types"]
                .as_object()
                .context("dungeon data is not in the profile")?;
            let (dungeon_type, number) = match floor.strip_prefix('M') {
                Some(number) => ("master_catacombs", number),
                None => ("catacombs", &floor[1..]),
            };
            // A floor never completed is left out, which counts as zero.
            let count = dungeon_types
                .get(dungeon_type)
                .and_then(|dungeon| dungeon["tier_completions"][number].as_f64())
                .unwrap_or(0.0);
            measured(&format!("{floor} completions"), count, *target)
        }
    })
}

/// Whether the profile owns the item: a pet of that type (of that rarity, when given), or an item in
/// any stored container. A pet is only in the pet list, so a pet goal does not look into containers.
fn owns(
    member: &Value,
    names: &HashMap<&str, String>,
    id: &str,
    rarity: Option<&str>,
) -> Result<bool> {
    let pet = member["pets_data"]["pets"].as_array().is_some_and(|pets| {
        pets.iter().any(|pet| {
            pet["type"].as_str() == Some(id)
                && rarity.is_none_or(|rarity| pet["tier"].as_str() == Some(rarity))
        })
    });
    if rarity.is_some() {
        return Ok(pet);
    }
    Ok(pet || inventory::holds(member, names, id)?)
}

/// One line per goal. A tracked goal is checked now; one reached is marked done for good. A check
/// that fails is reported on its goal's line, so that the other goals still show.
async fn report(app: &App, goals: Vec<Goal>, now: i64) -> Result<Vec<String>> {
    let needs_check = goals
        .iter()
        .any(|goal| goal.completed.is_none() && goal.track.is_some());
    let sources = if needs_check {
        Some(Sources::load(app).await)
    } else {
        None
    };

    let mut lines = Vec::new();
    for goal in goals {
        let line = match (goal.completed, &goal.track) {
            (Some(at), _) => format!("#{} [x] {}, done {}", goal.id, goal.text, date(at * 1000)),
            (None, None) => format!("#{} [ ] {}", goal.id, goal.text),
            (None, Some(track)) => {
                let checked = match &sources {
                    Some(Ok(sources)) => progress(app, sources, track).await,
                    Some(Err(error)) => Err(anyhow!("{error:#}")),
                    None => unreachable!("sources are loaded for every tracked goal"),
                };
                match checked {
                    Ok(progress) if progress.reached => {
                        app.goals.replace(Goal {
                            completed: Some(now),
                            ..goal.clone()
                        })?;
                        format!(
                            "#{} [x] {}: {}, done {}",
                            goal.id,
                            goal.text,
                            progress.shown,
                            date(now * 1000)
                        )
                    }
                    Ok(progress) => format!("#{} [ ] {}: {}", goal.id, goal.text, progress.shown),
                    Err(error) => format!(
                        "#{} [ ] {}: progress unavailable ({error:#})",
                        goal.id, goal.text
                    ),
                }
            }
        };
        lines.push(line);
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn names() -> HashMap<&'static str, String> {
        HashMap::from([
            ("TERMINATOR", "Terminator".to_string()),
            ("ENDER_DRAGON", "Ender Dragon".to_string()),
        ])
    }

    #[test]
    fn query_names_an_item_by_id_or_name() {
        let names = names();
        assert_eq!(
            exact_id(&names, "terminator").as_deref(),
            Some("TERMINATOR")
        );
        assert_eq!(
            exact_id(&names, "ENDER_DRAGON").as_deref(),
            Some("ENDER_DRAGON")
        );
        assert_eq!(
            exact_id(&names, "ender dragon").as_deref(),
            Some("ENDER_DRAGON")
        );
        assert_eq!(exact_id(&names, "term"), None);
    }

    #[test]
    fn a_pet_counts_only_at_its_rarity() {
        let member = json!({
            "pets_data": {"pets": [{"type": "ENDER_DRAGON", "tier": "EPIC"}]},
        });
        assert!(owns(&member, &names(), "ENDER_DRAGON", Some("EPIC")).unwrap());
        assert!(!owns(&member, &names(), "ENDER_DRAGON", Some("LEGENDARY")).unwrap());
    }

    #[test]
    fn a_measured_goal_is_reached_at_its_target() {
        assert!(measured("networth", 5e9, 5e9).reached);
        assert!(!measured("networth", 4.9e9, 5e9).reached);
        assert_eq!(
            measured("networth", 4.1e9, 5e9).shown,
            "networth 4.1B of 5B"
        );
    }

    #[test]
    fn dungeon_floors_and_kuudra_tiers_are_checked() {
        assert_eq!(dungeon_floor(Some(" m7 ")).unwrap(), "M7");
        assert!(dungeon_floor(Some("M8")).is_err());
        assert!(dungeon_floor(Some("F0")).is_err());
        assert!(dungeon_floor(None).is_err());
        assert_eq!(kuudra_tier(Some("Infernal")).unwrap(), "infernal");
        assert!(kuudra_tier(Some("ultimate")).is_err());
    }

    #[test]
    fn counts_are_whole_numbers_from_one() {
        assert!(whole_count(60.0, "skill level").is_ok());
        assert!(whole_count(0.0, "completions").is_err());
        assert!(whole_count(1.5, "completions").is_err());
    }
}
