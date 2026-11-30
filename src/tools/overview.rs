//! Profile summary: level, money, fairy souls, skill average, magical power, profiles and booster cookie.

use anyhow::Result;
use serde_json::Value;

use crate::{
    App,
    args::PlayerArgs,
    format::{finish, num, title},
    profile::Profile,
    tools::skills,
};

/// SkyBlock level is XP divided by this, with no cap.
const XP_PER_SKYBLOCK_LEVEL: f64 = 100.0;

pub async fn run(app: &App, args: &PlayerArgs) -> Result<String> {
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let tables = app.hypixel.skill_tables(args.force).await?;
    let member = profile.member();

    let bank = match profile.data()["banking"]["balance"].as_f64() {
        Some(balance) => format!("bank {} coins", num(balance)),
        None => "bank unavailable (banking API disabled)".to_string(),
    };
    let average = match skills::levels(member, &tables) {
        Ok(levels) => match skills::average(&levels) {
            Some(average) => format!("{average:.2}"),
            None => "no data".to_string(),
        },
        Err(error) => format!("unavailable ({error:#})"),
    };
    let power = &member["accessory_bag_storage"];
    let first_join = match member["profile"]["first_join"].as_i64() {
        Some(ms) => date(ms),
        None => "unknown".to_string(),
    };

    let purse = member["currencies"]["coin_purse"].as_f64().map_or_else(
        || "no data".to_string(),
        |coins| format!("{} coins", num(coins)),
    );
    let magical_power = power["highest_magical_power"]
        .as_f64()
        .map_or_else(|| "no data".to_string(), num);

    let selected_power = match power["selected_power"].as_str() {
        Some(selected) => title(selected),
        // A bag that has had accessories shows its power; without that, nothing is known.
        None if power["highest_magical_power"].is_number() => "none".to_string(),
        None => "no data".to_string(),
    };

    let lines = vec![
        profile.header(),
        skyblock_level(member),
        format!("Purse {purse}, {bank}"),
        fairy_souls(member),
        booster_cookie(member),
        format!("Skill average {average}"),
        format!("Highest magical power {magical_power}, selected power {selected_power}"),
        format!("Profiles: {}", profile.all_names().join(", ")),
        format!("First join {first_join}"),
    ];
    Ok(finish(lines))
}

fn skyblock_level(member: &Value) -> String {
    match member["leveling"]["experience"].as_f64() {
        Some(xp) => format!(
            "SkyBlock level {:.2} ({} XP)",
            xp / XP_PER_SKYBLOCK_LEVEL,
            num(xp)
        ),
        None => "SkyBlock level: no data".to_string(),
    }
}

fn fairy_souls(member: &Value) -> String {
    let souls = &member["fairy_soul"];
    match souls["total_collected"].as_u64() {
        Some(collected) => {
            let unspent = souls["unspent_souls"]
                .as_u64()
                .map_or_else(|| "no data on".to_string(), |n| n.to_string());
            format!("Fairy souls {collected} collected, {unspent} unspent")
        }
        None => "Fairy souls: no data".to_string(),
    }
}

/// The API tells whether the buff is active, not when it ends.
fn booster_cookie(member: &Value) -> String {
    let active = match member["profile"]["cookie_buff_active"].as_bool() {
        Some(true) => "yes",
        Some(false) => "no",
        None => "no data",
    };
    format!("Booster Cookie: {active}")
}

/// `YYYY-MM-DD` in UTC for a Unix time in milliseconds (proleptic Gregorian calendar).
pub fn date(millis: i64) -> String {
    // Days since 0000-03-01, after Howard Hinnant's civil_from_days.
    let z = millis.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_based_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * march_based_month + 2) / 5 + 1;
    let month = if march_based_month < 10 {
        march_based_month + 3
    } else {
        march_based_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_dates_in_utc() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(951_782_400_000), "2000-02-29");
        assert_eq!(date(1_779_377_858_460), "2026-05-21");
    }

    #[test]
    fn describes_levels_and_souls() {
        let member = json!({
            "leveling": {"experience": 23116},
            "fairy_soul": {"total_collected": 261, "unspent_souls": 6},
        });
        assert_eq!(skyblock_level(&member), "SkyBlock level 231.16 (23.12k XP)");
        assert_eq!(fairy_souls(&member), "Fairy souls 261 collected, 6 unspent");
        assert_eq!(fairy_souls(&json!({})), "Fairy souls: no data");
        let cookie = json!({"profile": {"cookie_buff_active": true}});
        assert_eq!(booster_cookie(&cookie), "Booster Cookie: yes");
        assert_eq!(booster_cookie(&json!({})), "Booster Cookie: no data");
    }
}
