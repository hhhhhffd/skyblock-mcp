//! Active buffs of a member: booster cookie, God Potion, its mixins and every other effect.

use serde_json::Value;

use crate::{format::title, tools::calendar::span};

/// The effects a God Potion brews, with the level it gives. Night Vision, Fire Resistance, Haste
/// and Jerry Candy are left out: weak potions and other sources give the same levels.
const GOD_POTION: [(&str, u64); 28] = [
    ("absorption", 8),
    ("adrenaline", 8),
    ("agility", 4),
    ("alchemy_xp_boost", 3),
    ("archery", 4),
    ("burning", 4),
    ("combat_xp_boost", 3),
    ("critical", 4),
    ("dodge", 4),
    ("enchanting_xp_boost", 3),
    ("experience", 4),
    ("farming_xp_boost", 3),
    ("fishing_xp_boost", 3),
    ("foraging_xp_boost", 3),
    ("magic_find", 4),
    ("mana", 8),
    ("mining_xp_boost", 3),
    ("pet_luck", 4),
    ("rabbit", 6),
    ("regeneration", 8),
    ("resistance", 8),
    ("speed", 8),
    ("spelunker", 4),
    ("spirit", 4),
    ("strength", 8),
    ("stun", 4),
    ("true_defense", 4),
    ("water_breathing", 6),
];
/// The API has no God Potion flag, so this many of its effects at its levels stand for it. Splash
/// potions reach a handful; players can switch some God Potion effects off. A God Potion active in
/// game can be missing from the effects altogether, so too few of them do not mean there is none.
const GOD_POTION_EFFECTS: usize = 15;
/// Weak effects a God Potion also gives, counted as its own once it is recognized.
const GOD_POTION_EXTRA: [&str; 5] = [
    "fire_resistance",
    "haste",
    "jerry_candy",
    "jump_boost",
    "night_vision",
];
const TICKS_PER_SECOND: u64 = 20;

struct Effect<'a> {
    id: &'a str,
    level: u64,
    /// Seconds left; `None` for an effect without an end.
    left: Option<u64>,
    paused: bool,
}

impl Effect<'_> {
    /// Mixin effects are the ones whose ids are written in capitals, e.g. `WOLF_FUR`.
    fn is_mixin(&self) -> bool {
        self.id.chars().all(|c| c.is_ascii_uppercase() || c == '_')
    }

    fn in_god_potion(&self) -> bool {
        GOD_POTION
            .iter()
            .any(|(id, level)| *id == self.id && self.level >= *level)
    }

    /// `1h 16m`, `permanent`, with `paused` for effects that do not run now.
    fn duration(&self) -> String {
        let left = self
            .left
            .map_or_else(|| "permanent".to_string(), |s| span(s as i64));
        if self.paused {
            format!("{left}, paused")
        } else {
            left
        }
    }
}

/// Lines on the booster cookie, God Potion, mixins and other buffs. `now_ms` is the Unix time.
pub fn lines(member: &Value, now_ms: u64) -> Vec<String> {
    let cookie = match member["profile"]["cookie_buff_active"].as_bool() {
        Some(true) => "yes",
        Some(false) => "no",
        None => "no data",
    };
    let mut lines = vec![format!("Booster Cookie: {cookie}")];

    let data = &member["player_data"];
    if !data["active_effects"].is_array() {
        lines.push("God Potion, mixins, other buffs: no data".into());
        return lines;
    }
    let effects: Vec<Effect> = [("active_effects", false), ("paused_effects", true)]
        .into_iter()
        .flat_map(|(key, paused)| {
            data[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(move |e| {
                    let ticks = e["ticks_remaining"].as_u64();
                    Some(Effect {
                        id: e["effect"].as_str()?,
                        level: e["level"].as_u64().unwrap_or(0),
                        left: ticks
                            .filter(|_| e["infinite"] != true)
                            .map(|t| t / TICKS_PER_SECOND),
                        paused,
                    })
                })
        })
        .collect();

    let brewed: Vec<&Effect> = effects.iter().filter(|e| e.in_god_potion()).collect();
    let god_potion = brewed.len() >= GOD_POTION_EFFECTS;
    lines.push(if god_potion {
        // The median: single effects can be refreshed or run out on their own.
        let mut left: Vec<u64> = brewed.iter().filter_map(|e| e.left).collect();
        left.sort_unstable();
        let time = left
            .get(left.len() / 2)
            .map_or_else(String::new, |s| format!(", {} left", span(*s as i64)));
        let paused = if brewed.iter().all(|e| e.paused) {
            ", paused"
        } else {
            ""
        };
        format!("God Potion: yes{time}{paused}")
    } else {
        "God Potion: unknown, not visible in the API".to_string()
    });

    let mixins: Vec<String> = effects
        .iter()
        .filter(|e| e.is_mixin())
        .map(|e| format!("{} ({})", mixin_name(e.id), e.duration()))
        .collect();
    // Like the God Potion, mixins active in game can be missing.
    lines.push(if mixins.is_empty() {
        "Mixins: none visible in the API".to_string()
    } else {
        format!("Mixins: {}", mixins.join(", "))
    });

    let mut other: Vec<String> = effects
        .iter()
        .filter(|e| {
            !e.is_mixin()
                && !(god_potion && (e.in_god_potion() || GOD_POTION_EXTRA.contains(&e.id)))
        })
        .map(|e| format!("{} {} ({})", title(e.id), e.level, e.duration()))
        .collect();
    other.extend(stat_buffs(&data["temp_stat_buffs"], now_ms));
    lines.push(format!("Other buffs: {}", listed(&other)));
    if god_potion || !mixins.is_empty() || !other.is_empty() {
        lines.push(
            "Buff times are as of the last game save; God Potion is inferred from its effects."
                .into(),
        );
    }
    lines
}

fn mixin_name(id: &str) -> String {
    match id {
        "MUSH_MUSH" => "Glowing Mush".to_string(),
        other => title(other),
    }
}

/// Timed stat buffs still running. The many slices of Century Cake share one entry.
fn stat_buffs(buffs: &Value, now_ms: u64) -> Vec<String> {
    let running: Vec<(&str, u64)> = buffs
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| {
            let left = b["expire_at"].as_u64()?.checked_sub(now_ms)?;
            Some((b["key"].as_str()?, left / 1000))
        })
        .collect();
    let (cakes, others): (Vec<_>, Vec<_>) = running
        .into_iter()
        .partition(|(key, _)| key.starts_with("cake_"));
    let mut found: Vec<String> = others
        .iter()
        .map(|(key, left)| format!("{} ({})", title(key), span(*left as i64)))
        .collect();
    if let Some(soonest) = cakes.iter().map(|(_, left)| *left).min() {
        found.push(format!(
            "Century Cake x{} (first ends in {})",
            cakes.len(),
            span(soonest as i64)
        ));
    }
    found
}

fn listed(items: &[String]) -> String {
    if items.is_empty() {
        "none".to_string()
    } else {
        items.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn effect(id: &str, level: u64, ticks: u64) -> Value {
        json!({"effect": id, "level": level, "ticks_remaining": ticks, "infinite": false})
    }

    #[test]
    fn recognizes_god_potion_and_separates_mixins_and_others() {
        let mut effects: Vec<Value> = GOD_POTION
            .iter()
            .take(GOD_POTION_EFFECTS)
            .map(|(id, level)| effect(id, *level, 72_000))
            .collect();
        effects.extend([
            effect("night_vision", 1, 72_000),
            effect("WOLF_FUR", 1, 72_000),
            effect("MUSH_MUSH", 1, 1200),
            effect("wisp_ice", 1, 1200),
        ]);
        let member = json!({
            "profile": {"cookie_buff_active": true},
            "player_data": {
                "active_effects": effects,
                "temp_stat_buffs": [
                    {"key": "cake_strength", "expire_at": 7_200_000},
                    {"key": "cake_health", "expire_at": 3_600_000},
                    {"key": "old_buff", "expire_at": 1},
                ],
            },
        });
        assert_eq!(
            lines(&member, 1000)[..4],
            [
                "Booster Cookie: yes",
                "God Potion: yes, 1h 0m left",
                "Mixins: Wolf Fur (1h 0m), Glowing Mush (1m)",
                "Other buffs: Wisp Ice 1 (1m), Century Cake x2 (first ends in 59m)",
            ]
        );
    }

    #[test]
    fn splash_potions_do_not_show_a_god_potion() {
        let member = json!({"player_data": {
            "active_effects": [effect("strength", 6, 1200)],
            "paused_effects": [effect("critical", 4, 2400)],
        }});
        assert_eq!(
            lines(&member, 0)[..4],
            [
                "Booster Cookie: no data",
                "God Potion: unknown, not visible in the API",
                "Mixins: none visible in the API",
                "Other buffs: Strength 6 (1m), Critical 4 (2m, paused)",
            ]
        );
        assert_eq!(
            lines(&json!({}), 0)[1],
            "God Potion, mixins, other buffs: no data"
        );
    }
}
