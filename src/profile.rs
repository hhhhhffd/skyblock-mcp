//! Selection of one player's SkyBlock profile.

use std::sync::Arc;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{App, hypixel::Player};

pub struct Profile {
    pub player: Arc<Player>,
    response: Arc<Value>,
    index: usize,
}

impl Profile {
    /// `player` defaults to the configured owner; `profile` (cute name or id) defaults to the
    /// configured profile for the owner, otherwise the one selected in game.
    pub async fn load(
        app: &App,
        player: Option<&str>,
        profile: Option<&str>,
        force: bool,
    ) -> Result<Self> {
        let query = non_empty(player).unwrap_or(&app.config.ign);
        let player = app.hypixel.player(query).await?;
        let owner = app.hypixel.player(&app.config.ign).await;
        let is_owner = owner.is_ok_and(|o| o.uuid == player.uuid);
        let wanted =
            non_empty(profile).or_else(|| app.config.profile.as_deref().filter(|_| is_owner));
        let response = app.hypixel.profiles(&player.uuid, force).await?;
        let index = select(&response, wanted).with_context(|| format!("player {}", player.name))?;
        Ok(Self {
            player,
            response,
            index,
        })
    }

    /// The whole profile object (`banking`, `members`, `community_upgrades`, ...).
    pub fn data(&self) -> &Value {
        &self.response["profiles"][self.index]
    }

    /// The selected player's member object.
    pub fn member(&self) -> &Value {
        &self.data()["members"][&self.player.uuid]
    }

    pub fn id(&self) -> &str {
        self.data()["profile_id"].as_str().unwrap_or_default()
    }

    pub fn name(&self) -> &str {
        self.data()["cute_name"].as_str().unwrap_or("?")
    }

    pub fn game_mode(&self) -> &str {
        self.data()["game_mode"].as_str().unwrap_or("normal")
    }

    /// Cute names of all the player's profiles.
    pub fn all_names(&self) -> Vec<&str> {
        self.response["profiles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p["cute_name"].as_str())
            .collect()
    }

    /// First line of every profile tool's output.
    pub fn header(&self) -> String {
        format!(
            "{} @ {} ({})",
            self.player.name,
            self.name(),
            self.game_mode()
        )
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

fn select(response: &Value, wanted: Option<&str>) -> Result<usize> {
    let Some(profiles) = response["profiles"].as_array().filter(|p| !p.is_empty()) else {
        bail!("has no SkyBlock profiles");
    };
    let found = match wanted {
        Some(wanted) => profiles.iter().position(|p| {
            p["cute_name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(wanted))
                || p["profile_id"].as_str() == Some(wanted)
        }),
        None => profiles.iter().position(|p| p["selected"] == true),
    };
    found.with_context(|| {
        let names: Vec<_> = profiles
            .iter()
            .filter_map(|p| p["cute_name"].as_str())
            .collect();
        match wanted {
            Some(w) => format!("no profile '{w}', available: {}", names.join(", ")),
            None => format!("no selected profile, pass one of: {}", names.join(", ")),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn selects_by_name_or_selected_flag() {
        let response = json!({"profiles": [
            {"cute_name": "Apple", "profile_id": "a"},
            {"cute_name": "Peach", "profile_id": "b", "selected": true},
        ]});
        assert_eq!(select(&response, None).unwrap(), 1);
        assert_eq!(select(&response, Some("apple")).unwrap(), 0);
        assert_eq!(select(&response, Some("b")).unwrap(), 1);
        assert!(select(&response, Some("Mango")).is_err());
        assert!(select(&json!({"profiles": null}), None).is_err());
    }
}
