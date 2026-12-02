//! Goals: what the player wants to reach. Kept in DATA_DIR/goals.json. A goal without a track is a
//! note that is marked done by hand; a tracked goal is marked done when its progress is reached.

use std::{fs, path::PathBuf, sync::Mutex};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::watch::{read_json, write_json};

const STATE_FILE: &str = "goals.json";

/// What a tracked goal measures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "metric", rename_all = "snake_case")]
pub enum Track {
    /// Coins in the purse, reached at `target`.
    Purse { target: f64 },
    /// Coins in the bank, reached at `target`.
    Bank { target: f64 },
    /// Networth, reached at `target`.
    Networth { target: f64 },
    /// Highest magical power of the accessory bag, reached at `target`.
    MagicalPower { target: f64 },
    /// Owned: stored in any container or held as a pet. `id` is the SkyBlock id, `name` its name.
    /// A pet also needs `rarity` (e.g. LEGENDARY): a pet of another rarity does not count.
    Item {
        id: String,
        name: String,
        #[serde(default)]
        rarity: Option<String>,
    },
    /// Skill level (e.g. COMBAT), reached at `target` levels.
    Skill { name: String, target: f64 },
    /// Completions of a Kuudra tier (basic, hot, burning, fiery, infernal), at least `target`.
    Kuudra { tier: String, target: f64 },
    /// Completions of a dungeon floor: F1 to F7 (Catacombs) or M1 to M7 (Master Mode).
    Dungeon { floor: String, target: f64 },
}

impl Track {
    pub fn metric(&self) -> &'static str {
        match self {
            Track::Purse { .. } => "purse",
            Track::Bank { .. } => "bank",
            Track::Networth { .. } => "networth",
            Track::MagicalPower { .. } => "magical_power",
            Track::Item { .. } => "item",
            Track::Skill { .. } => "skill",
            Track::Kuudra { .. } => "kuudra",
            Track::Dungeon { .. } => "dungeon",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Goal {
    pub id: u64,
    pub text: String,
    /// Unix seconds the goal was added at.
    pub created: i64,
    /// Unix seconds the goal was reached at. Stays set even if the progress drops later.
    pub completed: Option<i64>,
    /// Absent for a goal marked done by hand.
    pub track: Option<Track>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct State {
    goals: Vec<Goal>,
    next_id: u64,
}

/// The goals, persisted in DATA_DIR. A change that cannot be written is undone and reported.
pub struct Goals {
    dir: PathBuf,
    state: Mutex<State>,
}

impl Goals {
    /// A file that cannot be parsed is an error, so that it is never overwritten by an empty state.
    pub fn load(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create DATA_DIR {}", dir.display()))?;
        let saved: State = read_json(&dir.join(STATE_FILE))?;
        // Ids start at 1 and never go back, even when the saved counter was behind the goals.
        let next_id = saved
            .goals
            .iter()
            .map(|goal| goal.id + 1)
            .max()
            .unwrap_or(1)
            .max(saved.next_id)
            .max(1);
        Ok(Self {
            dir,
            state: Mutex::new(State {
                goals: saved.goals,
                next_id,
            }),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("goal state lock poisoned")
    }

    /// Applies `change` and writes the result. If that fails, the state is restored.
    fn mutate<T>(&self, change: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let mut state = self.lock();
        let saved = state.clone();
        let result = change(&mut state).and_then(|out| {
            write_json(&self.dir.join(STATE_FILE), &*state)?;
            Ok(out)
        });
        if result.is_err() {
            *state = saved;
        }
        result
    }

    pub fn list(&self) -> Vec<Goal> {
        self.lock().goals.clone()
    }

    pub fn get(&self, id: u64) -> Result<Goal> {
        self.lock()
            .goals
            .iter()
            .find(|goal| goal.id == id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("no goal #{id}, list the goals to see the ids"))
    }

    pub fn add(&self, now: i64, text: String, track: Option<Track>) -> Result<u64> {
        self.mutate(|state| {
            let id = state.next_id;
            state.next_id += 1;
            state.goals.push(Goal {
                id,
                text,
                created: now,
                completed: None,
                track,
            });
            Ok(id)
        })
    }

    /// Replaces the goal `id` with `goal`, which keeps that id.
    pub fn replace(&self, goal: Goal) -> Result<()> {
        self.mutate(|state| {
            let Some(saved) = state.goals.iter_mut().find(|saved| saved.id == goal.id) else {
                bail!("no goal #{}, list the goals to see the ids", goal.id);
            };
            *saved = goal;
            Ok(())
        })
    }

    pub fn remove(&self, id: u64) -> Result<Goal> {
        self.mutate(|state| {
            let Some(position) = state.goals.iter().position(|goal| goal.id == id) else {
                bail!("no goal #{id}, list the goals to see the ids");
            };
            Ok(state.goals.remove(position))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("skyblock-mcp-goals-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn goals_keep_their_ids_tracks_and_completion_across_a_restart() {
        let dir = scratch_dir("restart");
        let goals = Goals::load(dir.clone()).unwrap();
        let note = goals.add(1, "craft a Terminator".into(), None).unwrap();
        let tracked = goals
            .add(
                2,
                "5B networth".into(),
                Some(Track::Networth { target: 5e9 }),
            )
            .unwrap();
        goals.remove(note).unwrap();
        drop(goals);

        let goals = Goals::load(dir.clone()).unwrap();
        assert_eq!(goals.list().len(), 1);
        assert_eq!(
            goals.get(tracked).unwrap().track,
            Some(Track::Networth { target: 5e9 })
        );
        // The id of a removed goal is not handed out again.
        assert_eq!(goals.add(3, "next".into(), None).unwrap(), tracked + 1);
    }

    #[test]
    fn a_goal_that_is_not_there_is_an_error() {
        let goals = Goals::load(scratch_dir("missing")).unwrap();
        assert!(goals.get(7).is_err());
        assert!(goals.remove(7).is_err());
        assert!(
            goals
                .replace(Goal {
                    id: 7,
                    text: "x".into(),
                    created: 0,
                    completed: None,
                    track: None
                })
                .is_err()
        );
    }
}
