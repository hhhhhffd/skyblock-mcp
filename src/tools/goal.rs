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
        slang::{self, Market},
    },
};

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
        ("done", args.done.is_some()),
    ];
    for (name, set) in given {
        if set && !allowed.contains(&name) {
            bail!("{name} does not apply to {action}");
        }
    }
    Ok(())
}

const NUMERIC_TRACKS: [&str; 4] = ["purse", "bank", "networth", "magical_power"];

async fn add(app: &App, args: &GoalArgs, now: i64) -> Result<String> {
    reject(args, "add", &["text", "track", "target", "item"])?;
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
        &["id", "text", "track", "target", "item", "done"],
    )?;
    let id = args.id.context("edit needs id, as listed by action list")?;
    if args.text.is_none()
        && args.track.is_none()
        && args.target.is_none()
        && args.item.is_none()
        && args.done.is_none()
    {
        bail!("edit needs text, track, target, item or done");
    }
    let mut goal = app.goals.get(id)?;
    if let Some(text) = args.text.as_deref() {
        goal.text = goal_text(Some(text))?;
    }
    if args.track.is_some() || args.target.is_some() || args.item.is_some() {
        let kind = match (args.track.as_deref(), &goal.track) {
            (Some(kind), _) => kind.trim().to_string(),
            (None, Some(track)) => track.metric().to_string(),
            (None, None) => {
                if args.target.is_some() || args.item.is_some() {
                    bail!("track is needed to set target or item on a goal without one");
                }
                "none".to_string()
            }
        };
        let track = track_of(app, &kind, args).await?;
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
    if !(kind == "none" || kind == "item" || NUMERIC_TRACKS.contains(&kind)) {
        bail!("track must be none, purse, bank, networth, magical_power or item, not '{kind}'");
    }
    if kind != "item" && args.item.is_some() {
        bail!("item does not apply to {kind}");
    }
    if !NUMERIC_TRACKS.contains(&kind) && args.target.is_some() {
        bail!("target does not apply to {kind}");
    }
    let target = || -> Result<f64> {
        let target = args
            .target
            .with_context(|| format!("{kind} needs target, the value to reach, e.g. 5000000000"))?;
        if !(target.is_finite() && target > 0.0) {
            bail!("target must be a positive number");
        }
        Ok(target)
    };
    Ok(match kind {
        "none" => None,
        "purse" => Some(Track::Purse { target: target()? }),
        "bank" => Some(Track::Bank { target: target()? }),
        "networth" => Some(Track::Networth { target: target()? }),
        "magical_power" => Some(Track::MagicalPower { target: target()? }),
        _ => Some(item_track(app, args).await?),
    })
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
    let name = names
        .get(located.value.as_str())
        .cloned()
        .unwrap_or_else(|| located.value.clone());
    Ok(Track::Item {
        id: located.value,
        name,
    })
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

/// Sources the tracked goals are checked against: the server owner's profile and the item names.
struct Sources {
    profile: Profile,
    items: Arc<Value>,
}

impl Sources {
    async fn load(app: &App) -> Result<Self> {
        let profile = Profile::load(app, None, None, false).await?;
        let items = app.hypixel.items(false).await?;
        Ok(Self { profile, items })
    }
}

struct Progress {
    reached: bool,
    shown: String,
}

fn measured(metric: &str, current: f64, target: f64) -> Progress {
    Progress {
        reached: current >= target,
        shown: format!("{metric} {} of {}", num(current), num(target)),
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
        Track::Item { id, .. } => {
            let owned = owns(member, &item::names(&sources.items), id)?;
            Progress {
                reached: owned,
                shown: if owned { "owned" } else { "not owned" }.to_string(),
            }
        }
    })
}

/// Whether the profile owns the item: a pet of that type, or an item in any stored container.
fn owns(member: &Value, names: &HashMap<&str, String>, id: &str) -> Result<bool> {
    let pet = member["pets_data"]["pets"]
        .as_array()
        .is_some_and(|pets| pets.iter().any(|pet| pet["type"].as_str() == Some(id)));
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
    fn a_pet_of_the_type_is_owned() {
        let member = json!({
            "pets_data": {"pets": [{"type": "ENDER_DRAGON", "tier": "EPIC"}]},
        });
        assert!(owns(&member, &names(), "ENDER_DRAGON").unwrap());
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
}
