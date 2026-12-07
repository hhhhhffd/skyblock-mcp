//! Permanent consumables the API does not report, as recorded by hand. Kept in
//! DATA_DIR/consumed.json, one set of counts per player profile.

use std::{collections::BTreeMap, fs, path::PathBuf, sync::Mutex};

use anyhow::{Context, Result};

use crate::watch::{read_json, write_json};

const STATE_FILE: &str = "consumed.json";

/// Item id -> how many were consumed.
pub type Counts = BTreeMap<String, u32>;

/// `<player uuid>/<profile id>` -> counts.
type State = BTreeMap<String, Counts>;

pub struct Consumed {
    dir: PathBuf,
    state: Mutex<State>,
}

impl Consumed {
    /// A file that cannot be parsed is an error, so that it is never overwritten by an empty state.
    pub fn load(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create DATA_DIR {}", dir.display()))?;
        let state = read_json(&dir.join(STATE_FILE))?;
        Ok(Self {
            dir,
            state: Mutex::new(state),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("consumed state lock poisoned")
    }

    pub fn counts(&self, profile: &str) -> Counts {
        self.lock().get(profile).cloned().unwrap_or_default()
    }

    /// Replaces the counts of the items in `changes`, keeping the others. Nothing changes if the
    /// file cannot be written.
    pub fn record(&self, profile: &str, changes: Counts) -> Result<()> {
        let mut state = self.lock();
        let mut updated = state.clone();
        updated
            .entry(profile.to_string())
            .or_default()
            .extend(changes);
        write_json(&self.dir.join(STATE_FILE), &updated)?;
        *state = updated;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_kept_per_profile_across_a_restart() {
        let dir =
            std::env::temp_dir().join(format!("skyblock-mcp-consumed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let consumed = Consumed::load(dir.clone()).unwrap();
        let counts = |pairs: &[(&str, u32)]| -> Counts {
            pairs.iter().map(|(id, n)| (id.to_string(), *n)).collect()
        };
        consumed
            .record("a/1", counts(&[("BEE_SALIVA", 2), ("BRAIN_FOOD", 1)]))
            .unwrap();
        consumed
            .record("a/1", counts(&[("BEE_SALIVA", 5)]))
            .unwrap();
        drop(consumed);

        let consumed = Consumed::load(dir.clone()).unwrap();
        assert_eq!(
            consumed.counts("a/1"),
            counts(&[("BEE_SALIVA", 5), ("BRAIN_FOOD", 1)])
        );
        assert!(consumed.counts("a/2").is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
