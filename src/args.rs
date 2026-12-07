//! Tool arguments. Doc comments become the parameter descriptions the model sees.

use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de::Error};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlayerArgs {
    /// Minecraft name or UUID. Omit for the server owner.
    pub player: Option<String>,
    /// Profile cute name (e.g. "Peach"). Omit for the default profile.
    pub profile: Option<String>,
    /// Bypass the cache and fetch fresh data.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SectionArgs {
    /// Minecraft name or UUID. Omit for the server owner.
    pub player: Option<String>,
    /// Profile cute name (e.g. "Peach"). Omit for the default profile.
    pub profile: Option<String>,
    /// Part of the data to show, see the tool description. Omit for the summary.
    pub section: Option<String>,
    /// Case-insensitive filter on names.
    pub query: Option<String>,
    /// Maximum list entries, 1 to 50 (default depends on the tool).
    #[serde(default, deserialize_with = "list_limit")]
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<usize>,
    /// List entries to skip.
    #[serde(default)]
    pub offset: usize,
    /// Bypass the cache and fetch fresh data.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BuffsArgs {
    /// Minecraft name or UUID. Omit for the server owner.
    pub player: Option<String>,
    /// Profile cute name (e.g. "Peach"). Omit for the default profile.
    pub profile: Option<String>,
    /// consumables, perks or shards. Omit for the summary.
    pub section: Option<String>,
    /// Order of section shards: level (default), rarity, name, id (Attribute Menu order) or remaining (closest to max first).
    pub sort: Option<String>,
    /// Case-insensitive filter on names, within a section.
    pub query: Option<String>,
    /// Records consumables the API does not report: item name -> total consumed so far, e.g. {"festering maggot": 5, "bee saliva": 2}. 0 means none.
    pub set: Option<std::collections::BTreeMap<String, u32>>,
    /// Maximum list entries, 1 to 50 (default 50).
    #[serde(default, deserialize_with = "list_limit")]
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<usize>,
    /// List entries to skip.
    #[serde(default)]
    pub offset: usize,
    /// Bypass the cache and fetch fresh data.
    #[serde(default)]
    pub force: bool,
}

impl BuffsArgs {
    /// `section` trimmed and lowercased; `None` when blank.
    pub fn section(&self) -> Option<String> {
        non_blank(&self.section).map(str::to_lowercase)
    }

    /// `sort` trimmed and lowercased; `None` when blank.
    pub fn sort(&self) -> Option<String> {
        non_blank(&self.sort).map(str::to_lowercase)
    }

    /// `query` trimmed; `None` when blank.
    pub fn query(&self) -> Option<&str> {
        non_blank(&self.query)
    }
}

/// Arguments of the tools that have no sections: only the filter and the list window.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    /// Minecraft name or UUID. Omit for the server owner.
    pub player: Option<String>,
    /// Profile cute name (e.g. "Peach"). Omit for the default profile.
    pub profile: Option<String>,
    /// Case-insensitive filter on names.
    pub query: Option<String>,
    /// Maximum list entries, 1 to 50 (default depends on the tool).
    #[serde(default, deserialize_with = "list_limit")]
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<usize>,
    /// List entries to skip.
    #[serde(default)]
    pub offset: usize,
    /// Bypass the cache and fetch fresh data.
    #[serde(default)]
    pub force: bool,
}

impl ListArgs {
    /// `query` trimmed; `None` when blank.
    pub fn query(&self) -> Option<&str> {
        non_blank(&self.query)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GearArgs {
    /// Minecraft name or UUID. Omit for the server owner.
    pub player: Option<String>,
    /// Profile cute name (e.g. "Peach"). Omit for the default profile.
    pub profile: Option<String>,
    /// Part of the data to show, see the tool description. Omit for the overview.
    pub section: Option<String>,
    /// Name or id filter, or `#` and the ref of one exact item (e.g. "#baba24cd").
    pub query: Option<String>,
    /// Minimum dungeon quality, 0 to 50. Lists matching items from every place, with place and slot.
    pub quality: Option<u32>,
    /// Dungeon floor the item dropped from: F1 to F7, M1 to M7 or E. Floors F4 to F7 and M1 to M4 share a tier with the other mode, so F4 also finds M1 items.
    pub floor: Option<String>,
    /// Maximum list entries, 1 to 50 (default 10).
    #[serde(default, deserialize_with = "list_limit")]
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<usize>,
    /// List entries to skip.
    #[serde(default)]
    pub offset: usize,
    /// Bypass the cache and fetch fresh data.
    #[serde(default)]
    pub force: bool,
}

impl GearArgs {
    /// `section` trimmed and lowercased; `None` when blank.
    pub fn section(&self) -> Option<String> {
        non_blank(&self.section).map(str::to_lowercase)
    }

    /// `query` trimmed; `None` when blank.
    pub fn query(&self) -> Option<&str> {
        non_blank(&self.query)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchArgs {
    /// Required. Item name or id, case-insensitive substring (e.g. "enchanted diamond").
    #[serde(default)]
    pub query: String,
    /// Maximum results, 1 to 50 (default 10).
    #[serde(default, deserialize_with = "list_limit")]
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<usize>,
    /// Results to skip.
    #[serde(default)]
    pub offset: usize,
    /// Bypass the cache and fetch fresh data.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BazaarArgs {
    /// Required. Item name or id, case-insensitive substring (e.g. "enchanted diamond"). An exact name or id, or a single match, also shows its order book.
    #[serde(default)]
    pub query: String,
    /// Order book levels per side, 1 to 30 (default 10). Needs one product.
    pub depth: Option<usize>,
    /// Price per item. Counts the items that can be instasold at this price or more, from the buy orders. Needs one product.
    pub min_sell: Option<f64>,
    /// Price per item. Counts the items that can be instabought at this price or less, from the sell offers. Needs one product.
    pub max_buy: Option<f64>,
    /// Maximum results, 1 to 50 (default 10).
    #[serde(default, deserialize_with = "list_limit")]
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<usize>,
    /// Results to skip.
    #[serde(default)]
    pub offset: usize,
    /// Bypass the cache and fetch fresh data.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WikiSearchArgs {
    /// Required. Words to search for.
    #[serde(default)]
    pub query: String,
    /// Maximum results, 1 to 50 (default 8).
    #[serde(default, deserialize_with = "list_limit")]
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<usize>,
    /// Results to skip.
    #[serde(default)]
    pub offset: usize,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WikiPageArgs {
    /// Required. Page title, as returned by wiki_search.
    #[serde(default)]
    pub title: String,
    /// Section heading to read. Omit for the page start and the section list.
    pub section: Option<String>,
    /// Lines to skip, to continue a cut-off answer.
    #[serde(default)]
    pub offset: usize,
    /// Render templates into text. Use when the wikitext shows a {{...}} template without its data.
    #[serde(default)]
    pub rendered: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForumSearchArgs {
    /// Required. A few English keywords, e.g. "lily pad farm".
    #[serde(default)]
    pub query: String,
    /// Search post texts too, not only thread titles. Broader but much noisier.
    #[serde(default)]
    pub full_text: bool,
    /// Newest first instead of by relevance.
    #[serde(default)]
    pub newest: bool,
    /// Result page, from 1.
    pub page: Option<u32>,
    /// Results to skip on this page.
    #[serde(default)]
    pub offset: usize,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForumThreadArgs {
    /// Required. Thread id or link, as returned by forum_search (a post link opens its page).
    #[serde(default)]
    pub thread: String,
    /// Thread page, from 1.
    pub page: Option<u32>,
    /// Lines to skip, to continue a cut-off page.
    #[serde(default)]
    pub offset: usize,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SlangArgs {
    /// Required. The word or phrase as the player wrote it, in Latin letters.
    #[serde(default)]
    pub query: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GuideArgs {
    /// "overview", "profile", "market", "wiki", "forum" or "context". Omit for the topic list and basics.
    pub topic: Option<String>,
}

impl SectionArgs {
    /// `section` trimmed and lowercased; `None` when blank.
    pub fn section(&self) -> Option<String> {
        non_blank(&self.section).map(str::to_lowercase)
    }

    /// `query` trimmed; `None` when blank.
    pub fn query(&self) -> Option<&str> {
        non_blank(&self.query)
    }

    /// Errors on list arguments the requested view cannot honor, instead of silently ignoring them.
    pub fn reject(&self, view: &str, names: &[&str]) -> Result<()> {
        for name in names {
            let given = match *name {
                "query" => self.query().is_some(),
                "limit" => self.limit.is_some(),
                "offset" => self.offset > 0,
                "section" => self.section().is_some(),
                other => bail!("unknown argument name {other}"),
            };
            if given {
                bail!("{view} does not take `{name}`");
            }
        }
        Ok(())
    }
}

fn non_blank(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CalendarArgs {
    /// Maximum events to show, 1 to 50 (default 10).
    #[serde(default, deserialize_with = "list_limit")]
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<usize>,
    /// Bypass the cache and fetch fresh mayor data.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuctionArgs {
    /// Required. Item name or id, e.g. "aspect of the void" or "GOLDEN_DRAGON" (pets match by pet type).
    #[serde(default)]
    pub query: String,
    /// Comma separated upgrades the item must all have, e.g. "ether transmission, sharpness 7, recomb".
    pub with: Option<String>,
    /// Item or pet rarity: common, uncommon, rare, epic, legendary, mythic, divine, special, very special.
    pub rarity: Option<String>,
    /// Minimum number of stars.
    pub min_stars: Option<u32>,
    /// Minimum dungeon quality, 0 to 50.
    pub quality: Option<u32>,
    /// Dungeon floor the item dropped on: F1 to F7, M1 to M7 or E. F4 to F7 are the same tiers as M1 to M4, so F7 also matches M4.
    pub floor: Option<String>,
    /// Maximum results, 1 to 50 (default 10).
    #[serde(default, deserialize_with = "list_limit")]
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<usize>,
    /// Results to skip.
    #[serde(default)]
    pub offset: usize,
    /// Bypass the cache and fetch fresh data.
    #[serde(default)]
    pub force: bool,
}

/// Checks a required text argument: it must be present and written in Latin letters.
pub fn check_text(field: &str, value: &str, example: &str) -> Result<()> {
    if value.trim().is_empty() {
        bail!("{field} is required, pass e.g. {example}");
    }
    latin(field, value)
}

/// Errors on text with letters outside the Latin alphabet. Item names, wiki pages and slang are in
/// English, so such text can only match nothing. Digits, symbols and accented Latin letters are fine.
pub fn latin(field: &str, text: &str) -> Result<()> {
    if text.chars().any(|c| c.is_alphabetic() && !is_latin(c)) {
        bail!(
            "{field} must be written in Latin letters: item names, wiki pages and slang are in English, other scripts are not understood"
        );
    }
    Ok(())
}

fn is_latin(c: char) -> bool {
    c.is_ascii_alphabetic()
        || matches!(
            c,
            '\u{00AA}' | '\u{00BA}' | '\u{00C0}'..='\u{024F}' | '\u{1E00}'..='\u{1EFF}'
        )
}

/// Most entries one list answer can be asked for.
const MAX_LIMIT: usize = 50;

/// Refuses a `limit` outside 1..=50 for every tool alike, instead of silently changing it.
fn list_limit<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<usize>, D::Error> {
    let limit = Option::<usize>::deserialize(deserializer)?;
    match limit {
        Some(n) if !(1..=MAX_LIMIT).contains(&n) => Err(D::Error::custom(format!(
            "limit must be from 1 to {MAX_LIMIT}, not {n}"
        ))),
        _ => Ok(limit),
    }
}

/// Result count for list tools: the `limit` asked for, already checked, or the tool's default.
pub fn limit(requested: Option<usize>, default: usize) -> usize {
    requested.unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use schemars::schema_for;
    use serde_json::json;

    const EXAMPLE: &str = r#"{"query": "enchanted diamond"}"#;

    #[test]
    fn rejects_letters_outside_the_latin_alphabet() {
        assert!(latin("query", "сахар").is_err());
        assert!(latin("query", "sugar, эдраг").is_err());
        assert!(latin("query", "エンダー").is_err());
        assert!(latin("query", "enchanted sugar").is_ok());
        assert!(latin("query", "Crème brûlée 3 ✪✪ & sugar!").is_ok());
        assert!(check_text("query", "сахар", EXAMPLE).is_err());
    }

    #[test]
    fn limit_outside_its_range_is_an_error() {
        for limit in [0, 51] {
            let error = serde_json::from_value::<SearchArgs>(json!({"limit": limit})).unwrap_err();
            assert!(
                error.to_string().contains("limit must be from 1 to 50"),
                "{error}"
            );
        }
        for args in [json!({"limit": 50}), json!({"limit": null}), json!({})] {
            assert!(serde_json::from_value::<SearchArgs>(args).is_ok());
        }
    }

    #[test]
    fn missing_or_blank_text_says_what_to_pass() {
        let args: SearchArgs = serde_json::from_value(json!({})).unwrap();
        let err = check_text("query", &args.query, EXAMPLE).unwrap_err();
        assert_eq!(
            err.to_string(),
            r#"query is required, pass e.g. {"query": "enchanted diamond"}"#
        );
        assert!(check_text("query", "   ", EXAMPLE).is_err());
        assert!(check_text("query", "sugar", EXAMPLE).is_ok());
    }

    #[test]
    fn text_arguments_are_not_required_in_the_schema() {
        let required_in = |schema| {
            let value = serde_json::to_value(schema).unwrap();
            value["required"].as_array().cloned().unwrap_or_default()
        };
        assert!(required_in(schema_for!(SearchArgs)).is_empty());
        assert!(required_in(schema_for!(BazaarArgs)).is_empty());
        assert!(required_in(schema_for!(AuctionArgs)).is_empty());
        assert!(required_in(schema_for!(WikiSearchArgs)).is_empty());
        assert!(required_in(schema_for!(WikiPageArgs)).is_empty());
        assert!(required_in(schema_for!(ForumSearchArgs)).is_empty());
        assert!(required_in(schema_for!(ForumThreadArgs)).is_empty());
        assert!(required_in(schema_for!(SlangArgs)).is_empty());
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WatchArgs {
    /// Required. create, list or cancel.
    #[serde(default)]
    pub action: String,
    /// create: bazaar, auction, forge, event or my_auctions.
    pub kind: Option<String>,
    /// cancel: the id of the watch, as listed.
    pub id: Option<u64>,
    /// bazaar and auction: item name or id, as for the bazaar and auctions tools.
    pub item: Option<String>,
    /// bazaar: fires when `amount` items can be instasold at this price per item or more, from the buy orders. Give this or max_buy.
    pub min_sell: Option<f64>,
    /// bazaar: fires when `amount` items can be instabought at this price per item or less, from the sell offers. Give this or min_sell.
    pub max_buy: Option<f64>,
    /// bazaar: items that must trade at the price, default 1.
    pub amount: Option<u64>,
    /// auction: upgrades the listing must have, as in the auctions tool.
    pub with: Option<String>,
    /// auction: rarity, as in the auctions tool.
    pub rarity: Option<String>,
    /// auction: minimum number of stars.
    pub min_stars: Option<u32>,
    /// auction: minimum dungeon quality, 0 to 50.
    pub quality: Option<u32>,
    /// auction: dungeon floor, F1 to F7, M1 to M7 or E.
    pub floor: Option<String>,
    /// auction: fires when a matching BIN costs this many coins or less.
    pub max_price: Option<f64>,
    /// forge: "any" (default) fires for each process that becomes ready, "all" once every process is ready.
    pub slots: Option<String>,
    /// event: calendar event name, e.g. "Dark Auction" or "Spooky Festival".
    pub event: Option<String>,
    /// event and forge: minutes before the start (event) or before ready (forge) to fire, 0 to 1440. Default 5 for event, 0 (when ready) for forge. Hourly events (Dark Auction): below 60.
    pub minutes_before: Option<i64>,
    /// forge and my_auctions: Minecraft name or UUID. Omit for the server owner.
    pub player: Option<String>,
    /// forge: profile cute name. Omit for the default profile.
    pub profile: Option<String>,
    /// Keeps the watch after it fires. By default it fires once and is removed.
    #[serde(default)]
    pub repeat: bool,
    /// Hours until the watch expires, 1 to 720, default 168.
    pub expires_hours: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GoalArgs {
    /// Required. add, list, edit or remove.
    #[serde(default)]
    pub action: String,
    /// edit and remove: the id of the goal, as listed.
    pub id: Option<u64>,
    /// add and edit: what to reach, in the player's words, e.g. "craft a Terminator".
    pub text: Option<String>,
    /// add and edit: purse, bank, networth, magical_power, item, skill, kuudra or dungeon. Omit on add for a goal the player marks done by hand. edit: none turns a tracked goal into a manual one.
    pub track: Option<String>,
    /// purse, bank, networth and magical_power: the value to reach, in coins or magical power, as a plain number (5 billion coins is 5000000000). skill: the level to reach. kuudra and dungeon: completions to reach, default 1.
    pub target: Option<f64>,
    /// item: the item or pet to own, by name or SkyBlock id, as the item tool reads them, e.g. "terminator" or "ender dragon".
    pub item: Option<String>,
    /// item: rarity of a pet, e.g. legendary. Required for a pet, since a pet of another rarity does not count.
    pub rarity: Option<String>,
    /// skill: the skill, e.g. combat. kuudra: the tier, basic, hot, burning, fiery or infernal. dungeon: the floor, F1 to F7 or M1 to M7.
    pub name: Option<String>,
    /// edit of a goal marked done by hand: true marks it done, false undoes it.
    pub done: Option<bool>,
}
