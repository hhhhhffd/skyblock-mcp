//! Skill levels, plus the mining (Heart of the Mountain), farming and fishing sections.

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{
    App,
    args::SectionArgs,
    format::{finish, level_from_totals, matches, num, title},
    profile::Profile,
};

/// Cosmetic skills SkyCrypt leaves out of the average.
const AVERAGE_EXCLUDED: [&str; 2] = ["RUNECRAFTING", "SOCIAL"];
/// Jacob's medals from best to worst, as the claimed medal names them.
const MEDALS: [&str; 5] = ["diamond", "platinum", "gold", "silver", "bronze"];
/// Tokens of the Mountain granted by Heart of the Mountain levels 1..=10 (SkyCrypt constants/mining.go).
const HOTM_TOKENS: [usize; 10] = [1, 2, 2, 2, 2, 2, 3, 2, 2, 2];
/// Tokens granted by Core of the Mountain levels 1..=10 (SkyCrypt constants/mining.go).
const POTM_TOKENS: [usize; 10] = [1, 0, 0, 0, 1, 0, 1, 0, 0, 2];
/// Tokens of the Forest granted by Heart of the Forest levels 1..=8.
const HOTF_TOKENS: [usize; 8] = [1, 2, 2, 2, 2, 2, 2, 2];
/// Tokens granted by Center of the Forest levels 1..=5.
const COTF_TOKENS: [usize; 5] = [1, 0, 0, 0, 1];

pub struct Skill {
    /// Hypixel skill name without the `SKILL_` prefix, e.g. `FARMING`.
    pub name: String,
    pub xp: f64,
    pub level: usize,
    /// Fraction of the way to `level + 1`; 0 at the cap.
    pub progress: f64,
    pub cap: usize,
}

#[derive(Clone, Copy)]
enum Section {
    All,
    Mining,
    Foraging,
    Farming,
    Fishing,
}

pub async fn run(app: &App, args: &SectionArgs) -> Result<String> {
    let wanted = args.section();
    let section = match wanted.as_deref() {
        None => Section::All,
        Some("mining") => Section::Mining,
        Some("foraging") => Section::Foraging,
        Some("farming") => Section::Farming,
        Some("fishing") => Section::Fishing,
        Some(other) => bail!(
            "unknown skills section '{other}', valid: mining, foraging, farming, fishing (omit for all skills)"
        ),
    };
    match section {
        Section::All => args.reject("skills", &["limit", "offset"])?,
        _ => args.reject("a skills section", &["query", "limit", "offset"])?,
    }
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let tables = app.hypixel.skill_tables(args.force).await?;
    let member = profile.member();
    // The detailed views have more to show than the skill itself, so empty skills do not stop them.
    let no_experience = member["player_data"]["experience"]
        .as_object()
        .is_none_or(|experience| experience.is_empty());
    let skills = if no_experience && !matches!(section, Section::All) {
        Vec::new()
    } else {
        levels(member, &tables).with_context(|| profile.header())?
    };

    let mut lines = vec![profile.header()];
    match section {
        Section::All => match args.query() {
            None => lines.extend(summary(&skills)),
            Some(query) => {
                let found: Vec<String> = skills
                    .iter()
                    .filter(|s| matches(&s.name, query))
                    .map(describe)
                    .collect();
                if found.is_empty() {
                    bail!("no skill matches '{query}'");
                }
                lines.extend(found);
            }
        },
        Section::Mining => {
            let leveling = app.neu.constants("leveling.json").await?;
            lines.push(describe_named(&skills, "MINING"));
            let layout = app.neu.constants("hotmlayout.json").await?;
            lines.extend(mining(member, &leveling, &layout["hotm"]["perks"])?);
        }
        Section::Foraging => {
            let leveling = app.neu.constants("leveling.json").await?;
            let layout = app.neu.constants("hotflayout.json").await?;
            lines.push(describe_named(&skills, "FORAGING"));
            lines.extend(foraging(member, &leveling, &layout["hotf"]["perks"])?);
        }
        Section::Farming => {
            let garden = app.hypixel.garden(profile.id(), args.force).await?;
            let garden_table = app.neu.constants("garden.json").await?;
            lines.push(describe_named(&skills, "FARMING"));
            lines.extend(farming(member, &garden, &garden_table)?);
        }
        Section::Fishing => {
            lines.push(describe_named(&skills, "FISHING"));
            lines.extend(fishing(member));
        }
    }
    Ok(finish(lines))
}

/// Levels of every skill in the profile, capped the way SkyCrypt caps them.
/// `tables` is the Hypixel `/resources/skyblock/skills` response.
pub fn levels(member: &Value, tables: &Value) -> Result<Vec<Skill>> {
    let experience = member["player_data"]["experience"]
        .as_object()
        .context("this profile has no skill experience data")?;
    if experience.is_empty() {
        bail!("no skill experience data: Skills API disabled or nothing earned");
    }
    let known = tables["skills"]
        .as_object()
        .context("skill tables have no skills")?;
    // The API omits a skill without XP; it still counts as level 0 in the average.
    known
        .keys()
        .map(|name| {
            let xp = match experience.get(&format!("SKILL_{name}")) {
                Some(xp) => xp
                    .as_f64()
                    .with_context(|| format!("experience of {name} is not a number"))?,
                None => 0.0,
            };
            let thresholds = hypixel_thresholds(tables, name)?;
            let cap = skill_cap(name, member, thresholds.len());
            Ok(from_xp(name, xp, &thresholds, cap))
        })
        .collect()
}

/// Skill state for `xp` given its per-level totals and cap; also used for dungeon classes.
pub fn from_xp(name: &str, xp: f64, thresholds: &[f64], cap: usize) -> Skill {
    let (level, progress) = skill_level(xp, thresholds, cap);
    Skill {
        name: name.to_string(),
        xp,
        level,
        progress,
        cap,
    }
}

/// Level for `xp` given total XP per level (`thresholds[i]` is the XP for level `i + 1`),
/// never above `cap`. Returns the level and the progress toward the next one.
pub fn skill_level(xp: f64, thresholds: &[f64], cap: usize) -> (usize, f64) {
    let (level, progress) = level_from_totals(xp, thresholds);
    if level >= cap {
        (cap, 0.0)
    } else {
        (level, progress)
    }
}

/// Average level over the non-cosmetic skills, progress included; `None` without skills.
pub fn average(skills: &[Skill]) -> Option<f64> {
    let levels: Vec<f64> = skills
        .iter()
        .filter(|s| !AVERAGE_EXCLUDED.contains(&s.name.as_str()))
        .map(|s| s.level as f64 + s.progress)
        .collect();
    (!levels.is_empty()).then(|| levels.iter().sum::<f64>() / levels.len() as f64)
}

/// Total XP per level from the per-level XP costs stored in NEU and SkyCrypt tables.
pub fn cumulative(costs: &Value) -> Result<Vec<f64>> {
    let costs = costs.as_array().context("XP table is not an array")?;
    let mut total = 0.0;
    let mut totals = Vec::with_capacity(costs.len());
    for cost in costs {
        total += cost.as_f64().context("XP table entry is not a number")?;
        totals.push(total);
    }
    Ok(totals)
}

/// Total XP per level from the Hypixel skill table (`totalExpRequired`).
fn hypixel_thresholds(tables: &Value, name: &str) -> Result<Vec<f64>> {
    let levels = tables["skills"][name]["levels"]
        .as_array()
        .with_context(|| format!("no level table for {name}"))?;
    levels
        .iter()
        .map(|level| {
            level["totalExpRequired"]
                .as_f64()
                .with_context(|| format!("bad level table entry for {name}"))
        })
        .collect()
}

/// Player-specific caps (Jacob's farming perk, sacrificed pet types) on top of the table maximum.
fn skill_cap(name: &str, member: &Value, table_max: usize) -> usize {
    let cap = match name {
        "FARMING" => 50 + amount(&member["jacobs_contest"]["perks"]["farming_level_cap"]) as usize,
        "TAMING" => {
            50 + member["pets_data"]["pet_care"]["pet_types_sacrificed"]
                .as_array()
                .map_or(0, Vec::len)
        }
        _ => table_max,
    };
    cap.min(table_max)
}

fn summary(skills: &[Skill]) -> Vec<String> {
    let average = match average(skills) {
        Some(average) => {
            format!("Skill average {average:.2} (runecrafting and social not counted)")
        }
        None => "Skill average: no data".to_string(),
    };
    std::iter::once(average)
        .chain(skills.iter().map(describe))
        .collect()
}

fn describe_named(skills: &[Skill], name: &str) -> String {
    match skills.iter().find(|s| s.name == name) {
        Some(skill) => describe(skill),
        None => format!("{}: no skill data", title(name)),
    }
}

/// One line per skill: level, progress to the next level or cap, and XP.
pub fn describe(skill: &Skill) -> String {
    let progress = if skill.level >= skill.cap {
        format!("cap {}", skill.cap)
    } else {
        format!("{:.0}% to {}", skill.progress * 100.0, skill.level + 1)
    };
    format!(
        "{} {} ({progress}), {} XP",
        title(&skill.name),
        skill.level,
        num(skill.xp)
    )
}

fn mining(member: &Value, leveling: &Value, perks: &Value) -> Result<Vec<String>> {
    let tree = &member["skill_tree"];
    let Some(xp) = tree["experience"]["mining"].as_f64() else {
        return Ok(vec!["Heart of the Mountain: no data".to_string()]);
    };
    let thresholds = cumulative(&leveling["HOTM"]).context("NEU HOTM table is unusable")?;
    let (hotm, _) = skill_level(xp, &thresholds, thresholds.len());
    let potm = tree["nodes"]["mining"]["core_of_the_mountain"]
        .as_u64()
        .unwrap_or(0) as usize;
    let earned = tokens_earned(hotm, potm);
    let spent = tree["tokens_spent"]["mountain"].as_u64().unwrap_or(0) as usize;

    let core = &member["mining_core"];
    let powder = |kind: &str| {
        // The API's `powder_<kind>` is everything collected, spent powder included; its
        // `powder_<kind>_total` is a different, smaller counter. Powder spent on what a HotM
        // reset does not refund is gone for good, so it leaves the total too. The API also has a
        // `_2` copy of the gemstone counter with the same value: only one is subtracted.
        let total = amount(&core[format!("powder_{kind}")])
            - amount(&core[format!("powder_spent_non_refundable_{kind}")]);
        let spent = amount(&core[format!("powder_spent_{kind}")]);
        balance(&format!("powder_{kind}"), total, spent)
    };
    let mut lines = vec![format!(
        "Heart of the Mountain {hotm} ({} XP), tokens {} available ({spent} spent of {earned} earned)",
        num(xp),
        earned.saturating_sub(spent)
    )];
    if let Some(ability) = tree["selected_ability"]["mining"].as_str() {
        lines.push(format!("Pickaxe ability: {}", title(ability)));
    }
    lines.extend(["mithril", "gemstone", "glacite"].map(powder));
    let nodes = upgraded_nodes(&tree["nodes"][tree_key(tree, "mining")], perks);
    lines.push(if nodes.is_empty() {
        "Tree: no upgrades".to_string()
    } else {
        format!("Tree: {}", nodes.join(", "))
    });
    let found: Vec<String> = core["crystals"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, crystal)| crystal["state"] == "FOUND")
        .map(|(id, _)| title(id))
        .collect();
    lines.push(if found.is_empty() {
        "Crystals found: none".to_string()
    } else {
        format!("Crystals found: {}", found.join(", "))
    });
    Ok(lines)
}

/// Node key of the selected loadout: `mining` for slot 1, `mining_2` for slot 2 and so on.
fn tree_key(tree: &Value, skill: &str) -> String {
    match tree["selected_skill_tree_slot"][skill].as_u64() {
        Some(slot) if slot > 1 => format!("{skill}_{slot}"),
        _ => skill.to_string(),
    }
}

/// `Name level/max` for every upgraded node of a skill tree, highest level first. `perks` is the
/// NEU layout (`name`, `maxLevel` per node id). Keys starting with `toggle_` are on/off switches.
fn upgraded_nodes(nodes: &Value, perks: &Value) -> Vec<String> {
    let mut upgraded: Vec<(&String, u64)> = nodes
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(id, _)| !id.starts_with("toggle_"))
        .filter_map(|(id, level)| level.as_u64().filter(|l| *l > 0).map(|l| (id, l)))
        .collect();
    upgraded.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    upgraded
        .into_iter()
        .map(|(id, level)| {
            let perk = &perks[id.as_str()];
            let name = perk["name"]
                .as_str()
                .map_or_else(|| title(id), str::to_string);
            match perk["maxLevel"].as_u64() {
                Some(max) => format!("{name} {level}/{max}"),
                None => format!("{name} {level}"),
            }
        })
        .collect()
}

/// Heart of the Forest: level, tokens, whispers and the upgraded tree of the selected loadout.
fn foraging(member: &Value, leveling: &Value, perks: &Value) -> Result<Vec<String>> {
    let tree = &member["skill_tree"];
    let Some(xp) = tree["experience"]["foraging"].as_f64() else {
        return Ok(vec!["Heart of the Forest: no data".to_string()]);
    };
    let thresholds = cumulative(&leveling["HOTF"]).context("NEU HOTF table is unusable")?;
    let (hotf, _) = skill_level(xp, &thresholds, thresholds.len());
    let key = tree_key(tree, "foraging");
    let nodes = &tree["nodes"][&key];
    let center = nodes["center_of_the_forest"].as_u64().unwrap_or(0) as usize;
    let earned = HOTF_TOKENS.iter().take(hotf).sum::<usize>()
        + COTF_TOKENS.iter().take(center).sum::<usize>();
    let token_key = key.replacen("foraging", "forest", 1);
    let spent = tree["tokens_spent"][&token_key].as_u64().unwrap_or(0) as usize;

    let whispers = |kind: &str| {
        let pool = &member["foraging_core"]["whispers"][kind];
        let total = amount(&pool["total"]);
        // Loadouts share one pool; each keeps its own spent counter under its slot number.
        let spent: f64 = pool
            .as_object()
            .into_iter()
            .flatten()
            .map(|(_, slot)| amount(&slot["spent"]))
            .sum();
        balance(&format!("whispers_{kind}"), total, spent)
    };
    let mut lines = vec![format!(
        "Heart of the Forest {hotf} ({} XP), tokens {} available ({spent} spent of {earned} earned)",
        num(xp),
        earned.saturating_sub(spent)
    )];
    lines.extend(["forest", "desert"].map(whispers));
    if let Some(ability) = tree["selected_ability"]["foraging"].as_str() {
        lines.push(format!("Axe ability: {}", title(ability)));
    }
    let nodes = upgraded_nodes(nodes, perks);
    lines.push(if nodes.is_empty() {
        "Tree: no upgrades".to_string()
    } else {
        format!("Tree: {}", nodes.join(", "))
    });
    Ok(lines)
}

/// Current amount and total (current plus spent) of a spendable resource.
fn balance(name: &str, total: f64, spent: f64) -> String {
    format!(
        "{name}: {}, {name}_total: {}",
        num((total - spent).max(0.0)),
        num(total)
    )
}

/// Tokens of the Mountain earned by Heart of the Mountain and Core of the Mountain levels.
fn tokens_earned(hotm_level: usize, potm_level: usize) -> usize {
    HOTM_TOKENS.iter().take(hotm_level).sum::<usize>()
        + POTM_TOKENS.iter().take(potm_level).sum::<usize>()
}

fn farming(member: &Value, garden: &Value, garden_table: &Value) -> Result<Vec<String>> {
    let jacob = &member["jacobs_contest"];
    let mut counts = [0usize; MEDALS.len()];
    for contest in jacob["contests"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(_, c)| c)
    {
        if let Some(index) = medal_of(contest).and_then(|m| MEDALS.iter().position(|k| *k == m)) {
            counts[index] += 1;
        }
    }
    let medals: Vec<String> = MEDALS
        .iter()
        .zip(counts)
        .map(|(medal, count)| format!("{medal} {count}"))
        .collect();
    let inventory = &jacob["medals_inv"];
    let mut lines = if jacob.is_object() {
        vec![
            format!(
                "Jacob's contests {}: {}",
                jacob["contests"].as_object().map_or(0, |c| c.len()),
                medals.join(", ")
            ),
            format!(
                "Medals in inventory: gold {}, silver {}, bronze {}",
                num(amount(&inventory["gold"])),
                num(amount(&inventory["silver"])),
                num(amount(&inventory["bronze"]))
            ),
        ]
    } else {
        vec!["Jacob's contests: no data".to_string()]
    };
    let copper = member["garden_player_data"]["copper"]
        .as_f64()
        .map_or_else(|| "no data".to_string(), num);
    match garden["garden"]["garden_experience"].as_f64() {
        Some(xp) => {
            let thresholds =
                cumulative(&garden_table["garden_exp"]).context("NEU garden table is unusable")?;
            let (level, _) = skill_level(xp, &thresholds, thresholds.len());
            lines.push(format!(
                "Garden level {level} ({} XP), copper {copper}",
                num(xp)
            ));
        }
        None => lines.push(format!("Garden: no data (copper {copper})")),
    }
    Ok(lines)
}

/// The medal a Jacob's contest was won with: the claimed one, else the one its position earns.
fn medal_of(contest: &Value) -> Option<&str> {
    if let Some(medal) = contest["claimed_medal"].as_str() {
        return Some(medal);
    }
    let position = contest["claimed_position"].as_f64()?;
    let participants = contest["claimed_participants"].as_f64()?;
    let within = |share: f64| position <= (participants * share).trunc();
    if !within(0.60) {
        return None;
    }
    Some(if within(0.02) {
        "diamond"
    } else if within(0.05) {
        "platinum"
    } else if within(0.10) {
        "gold"
    } else if within(0.30) {
        "silver"
    } else {
        "bronze"
    })
}

fn fishing(member: &Value) -> Vec<String> {
    let stats = &member["player_stats"];
    let items = &stats["items_fished"];
    let trophy = &member["trophy_fish"];
    let by_grade = |grade: &str| {
        trophy
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(key, _)| key.ends_with(grade))
            .fold(0.0, |total, (_, count)| total + amount(count))
    };
    let sea_creatures = match stats["pets"]["milestone"]["sea_creatures_killed"].as_f64() {
        Some(kills) => format!("Sea creatures killed {}", num(kills)),
        None => "Sea creatures killed: no data".to_string(),
    };
    let fished = if items.is_object() {
        format!(
            "Items fished {}: treasure {}, large treasure {}, trophy {}",
            num(amount(&items["total"])),
            num(amount(&items["treasure"])),
            num(amount(&items["large_treasure"])),
            num(amount(&items["trophy_fish"]))
        )
    } else {
        "Items fished: no data".to_string()
    };
    let trophies = if trophy.is_object() {
        format!(
            "Trophy fish caught {}: bronze {}, silver {}, gold {}, diamond {}",
            num(amount(&trophy["total_caught"])),
            num(by_grade("_bronze")),
            num(by_grade("_silver")),
            num(by_grade("_gold")),
            num(by_grade("_diamond"))
        )
    } else {
        "Trophy fish: no data".to_string()
    };
    vec![fished, sea_creatures, trophies]
}

/// Numeric field as a float; absent counters count as zero in the API.
fn amount(value: &Value) -> f64 {
    value.as_f64().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lists_upgraded_nodes_without_toggles() {
        let nodes = json!({"mining_speed": 50, "toggle_quick_forge": true, "quick_forge": 20, "daily_powder": 0, "mole": 70});
        let perks = json!({"mining_speed": {"name": "Mining Speed", "maxLevel": 50}});
        assert_eq!(
            upgraded_nodes(&nodes, &perks),
            ["Mole 70", "Mining Speed 50/50", "Quick Forge 20"]
        );
        assert!(upgraded_nodes(&Value::Null, &perks).is_empty());
    }

    #[test]
    fn subtracts_spent_powder_from_the_balance() {
        let member = json!({
            "skill_tree": {"experience": {"mining": 0}},
            "mining_core": {
                "powder_mithril": 7830960,
                "powder_spent_mithril": 7717687,
                "powder_gemstone": 10448016,
                "powder_spent_gemstone": 9035327,
                "powder_spent_non_refundable_gemstone": 1400000,
                "powder_spent_non_refundable_gemstone_2": 1400000,
            },
        });
        let lines = mining(&member, &json!({"HOTM": [0]}), &Value::Null).unwrap();
        let expected = format!(
            "powder_mithril: {}, powder_mithril_total: {}",
            num(113273.0),
            num(7830960.0)
        );
        assert!(lines.contains(&expected));
        let expected = format!(
            "powder_gemstone: {}, powder_gemstone_total: {}",
            num(12689.0),
            num(9048016.0)
        );
        assert!(lines.contains(&expected));
    }

    #[test]
    fn picks_the_selected_loadout_key() {
        let tree = json!({"selected_skill_tree_slot": {"mining": 3}});
        assert_eq!(tree_key(&tree, "mining"), "mining_3");
        assert_eq!(tree_key(&tree, "foraging"), "foraging");
    }

    #[test]
    fn caps_levels_and_averages() {
        let thresholds = [50.0, 175.0, 375.0];
        assert_eq!(skill_level(275.0, &thresholds, 10), (2, 0.5));
        assert_eq!(skill_level(9999.0, &thresholds, 2), (2, 0.0));

        let skills = vec![
            Skill {
                name: "FARMING".into(),
                xp: 0.0,
                level: 2,
                progress: 0.5,
                cap: 60,
            },
            Skill {
                name: "RUNECRAFTING".into(),
                xp: 0.0,
                level: 25,
                progress: 0.0,
                cap: 25,
            },
        ];
        assert_eq!(average(&skills), Some(2.5));
        assert_eq!(average(&skills[1..]), None);
    }

    #[test]
    fn builds_levels_from_hypixel_table() {
        let tables = json!({"skills": {
            "MINING": {"levels": [{"totalExpRequired": 50}, {"totalExpRequired": 175}, {"totalExpRequired": 375}]},
        }});
        let member = json!({"player_data": {"experience": {"SKILL_MINING": 275}}});
        let skills = levels(&member, &tables).unwrap();
        assert_eq!(describe(&skills[0]), "Mining 2 (50% to 3), 275 XP");
    }

    #[test]
    fn applies_player_caps_within_table_maximum() {
        let member = json!({
            "jacobs_contest": {"perks": {"farming_level_cap": 1}},
            "pets_data": {"pet_care": {"pet_types_sacrificed": ["SLUG", "BAL"]}},
        });
        assert_eq!(skill_cap("FARMING", &member, 60), 51);
        assert_eq!(skill_cap("TAMING", &member, 60), 52);
        assert_eq!(skill_cap("TAMING", &member, 50), 50);
        assert_eq!(skill_cap("MINING", &member, 60), 60);
    }

    #[test]
    fn derives_medals_from_position() {
        let contest = json!({"claimed_position": 9, "claimed_participants": 100});
        assert_eq!(medal_of(&contest), Some("gold"));
        assert_eq!(
            medal_of(&json!({"claimed_medal": "silver"})),
            Some("silver")
        );
        assert_eq!(medal_of(&json!({})), None);
    }

    #[test]
    fn accumulates_per_level_costs() {
        let totals = cumulative(&json!([50, 75, 110])).unwrap();
        assert_eq!(totals, vec![50.0, 125.0, 235.0]);
    }
}
