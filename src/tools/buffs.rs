//! Permanent buffs of the selected member: the attributes levelled by syphoning shards.

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{
    App,
    args::{BuffsArgs, limit},
    format::{finish, level_from_totals, matches, paged, title},
    profile::Profile,
    tools::pets::RARITIES,
};

const SORTS: [&str; 5] = ["level", "rarity", "name", "id", "remaining"];
const LIST_LIMIT: usize = 50;

pub async fn run(app: &App, args: &BuffsArgs) -> Result<String> {
    let profile = Profile::load(
        app,
        args.player.as_deref(),
        args.profile.as_deref(),
        args.force,
    )
    .await?;
    let constants = app.neu.constants("attribute_shards.json").await?;
    let sort = args.sort().unwrap_or_else(|| "level".to_string());
    if !SORTS.contains(&sort.as_str()) {
        bail!("sort must be one of: {}", SORTS.join(", "));
    }
    let attributes = attributes(profile.member(), &constants)?;
    let mut lines = vec![profile.header()];
    lines.extend(shards(
        attributes,
        &sort,
        args.query(),
        args.offset,
        limit(args.limit, LIST_LIMIT),
    ));
    Ok(finish(lines))
}

/// An attribute the member has syphoned shards into.
struct Attribute {
    name: String,
    /// Shard name and its number in the Attribute Menu, e.g. `Grove C1`.
    shard: String,
    /// Position in `RARITIES`, and the shard number: the order of the Attribute Menu.
    rarity: usize,
    number: u32,
    level: usize,
    max_level: usize,
    used: u64,
    needed: u64,
}

impl Attribute {
    fn row(&self) -> String {
        format!(
            "{} {}/{} ({}/{} shards) {}, {}",
            self.name,
            self.level,
            self.max_level,
            self.used,
            self.needed,
            title(RARITIES[self.rarity]),
            self.shard
        )
    }
}

/// `attributes.stacks` is the number of shards syphoned per attribute; NEU names the attributes and
/// gives the shards each level costs by rarity.
fn attributes(member: &Value, constants: &Value) -> Result<Vec<Attribute>> {
    let Some(stacks) = member["attributes"]["stacks"].as_object() else {
        return Ok(Vec::new());
    };
    let known = constants["attributes"]
        .as_array()
        .context("NEU attribute shards have no attributes")?;
    stacks
        .iter()
        .map(|(key, used)| {
            let internal = format!("ATTRIBUTE_SHARD_{};1", key.to_uppercase());
            let entry = known
                .iter()
                .find(|entry| entry["internalName"] == internal.as_str())
                .with_context(|| format!("NEU does not know the attribute {key}"))?;
            let rarity = entry["rarity"]
                .as_str()
                .and_then(|rarity| RARITIES.iter().position(|known| *known == rarity))
                .with_context(|| format!("NEU gives no rarity for the attribute {key}"))?;
            let totals: Vec<f64> = constants["attribute_levelling"][RARITIES[rarity]]
                .as_array()
                .with_context(|| format!("NEU has no levels for {}", RARITIES[rarity]))?
                .iter()
                .scan(0.0, |total, step| {
                    *total += step.as_f64().unwrap_or(0.0);
                    Some(*total)
                })
                .collect();
            let used = used.as_u64().unwrap_or(0);
            let shard_id = entry["shardId"].as_str().unwrap_or_default();
            Ok(Attribute {
                name: entry["abilityName"]
                    .as_str()
                    .map_or_else(|| title(key), str::to_string),
                shard: format!(
                    "{} {shard_id}",
                    entry["displayName"].as_str().unwrap_or("?")
                ),
                rarity,
                number: shard_id
                    .trim_start_matches(char::is_alphabetic)
                    .parse()
                    .unwrap_or(0),
                level: level_from_totals(used as f64, &totals).0,
                max_level: totals.len(),
                used,
                needed: totals.last().copied().unwrap_or(0.0) as u64,
            })
        })
        .collect()
}

fn sort_attributes(attributes: &mut [Attribute], sort: &str) {
    attributes.sort_by(|a, b| a.name.cmp(&b.name));
    match sort {
        "level" => attributes.sort_by_key(|a| std::cmp::Reverse((a.level, a.rarity))),
        "rarity" => attributes.sort_by_key(|a| std::cmp::Reverse((a.rarity, a.level))),
        "id" => attributes.sort_by_key(|a| (a.rarity, a.number)),
        // Closest to the maximum first, the maxed ones at the end.
        "remaining" => attributes.sort_by_key(|a| {
            let left = a.needed.saturating_sub(a.used);
            (left == 0, left)
        }),
        _ => {}
    }
}

fn shards(
    mut attributes: Vec<Attribute>,
    sort: &str,
    query: Option<&str>,
    offset: usize,
    count: usize,
) -> Vec<String> {
    if attributes.is_empty() {
        return vec!["Attributes: no syphoned shards in the API data".to_string()];
    }
    let maxed = attributes.iter().filter(|a| a.level == a.max_level).count();
    let used: u64 = attributes.iter().map(|a| a.used).sum();
    let mut lines = vec![format!(
        "Attributes: {} levelled, {maxed} maxed, {used} shards syphoned, sorted by {sort}",
        attributes.len()
    )];
    sort_attributes(&mut attributes, sort);
    let rows: Vec<String> = attributes
        .iter()
        .filter(|a| query.is_none_or(|q| matches(&a.name, q) || matches(&a.shard, q)))
        .map(Attribute::row)
        .collect();
    if let Some(query) = query.filter(|_| rows.is_empty()) {
        lines.push(format!("no syphoned attribute or shard matches '{query}'"));
    }
    paged(&mut lines, &rows, offset, count);
    lines
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn constants() -> Value {
        let entry = |key: &str, name: &str, rarity: &str, id: &str| {
            json!({
                "internalName": format!("ATTRIBUTE_SHARD_{key};1"),
                "abilityName": name,
                "displayName": "Shard",
                "rarity": rarity,
                "shardId": id,
            })
        };
        json!({
            "attribute_levelling": {"COMMON": [1, 3], "LEGENDARY": [1, 1]},
            "attributes": [
                entry("SPEED", "Speed", "COMMON", "C2"),
                entry("VEIL", "Veil", "LEGENDARY", "L1"),
                entry("ELITE", "Elite", "COMMON", "C10"),
            ],
        })
    }

    fn order(sort: &str) -> Vec<String> {
        let member = json!({"attributes": {"stacks": {"speed": 4, "veil": 1, "elite": 2}}});
        let mut attributes = attributes(&member, &constants()).unwrap();
        sort_attributes(&mut attributes, sort);
        attributes.into_iter().map(|a| a.name).collect()
    }

    #[test]
    fn attributes_are_levelled_by_the_shards_of_their_rarity() {
        let member = json!({"attributes": {"stacks": {"speed": 3}}});
        assert_eq!(
            attributes(&member, &constants()).unwrap()[0].row(),
            "Speed 1/2 (3/4 shards) Common, Shard C2"
        );
        assert!(attributes(&json!({}), &constants()).unwrap().is_empty());
    }

    #[test]
    fn attributes_sort_every_way() {
        assert_eq!(order("level"), ["Speed", "Veil", "Elite"]);
        assert_eq!(order("rarity"), ["Veil", "Speed", "Elite"]);
        assert_eq!(order("name"), ["Elite", "Speed", "Veil"]);
        assert_eq!(order("id"), ["Speed", "Elite", "Veil"]);
        assert_eq!(order("remaining"), ["Veil", "Elite", "Speed"]);
    }
}
