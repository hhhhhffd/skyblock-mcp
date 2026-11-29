//! Tool arguments. Doc comments become the parameter descriptions the model sees.

use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;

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
    pub limit: Option<usize>,
    /// List entries to skip.
    #[serde(default)]
    pub offset: usize,
    /// Bypass the cache and fetch fresh data.
    #[serde(default)]
    pub force: bool,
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
pub struct SearchArgs {
    /// Item name or id, case-insensitive substring (e.g. "enchanted diamond").
    pub query: String,
    /// Maximum results, 1 to 50 (default 10).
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
    /// Words to search for.
    pub query: String,
    /// Maximum results, 1 to 50 (default 8).
    pub limit: Option<usize>,
    /// Results to skip.
    #[serde(default)]
    pub offset: usize,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WikiPageArgs {
    /// Page title, as returned by wiki_search.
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
    /// A few English keywords, e.g. "lily pad farm".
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
    /// Thread id or link, as returned by forum_search (a post link opens its page).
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
    /// The word or phrase as the player wrote it, in Latin letters.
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
pub struct AuctionArgs {
    /// Item name or id, e.g. "aspect of the void" or "GOLDEN_DRAGON" (pets match by pet type).
    pub query: String,
    /// Comma separated upgrades the item must all have, e.g. "ether transmission, sharpness 7, recomb".
    pub with: Option<String>,
    /// Item or pet rarity: common, uncommon, rare, epic, legendary, mythic, divine, special, very special.
    pub rarity: Option<String>,
    /// Minimum number of stars.
    pub min_stars: Option<u32>,
    /// Maximum results, 1 to 50 (default 10).
    pub limit: Option<usize>,
    /// Results to skip.
    #[serde(default)]
    pub offset: usize,
    /// Bypass the cache and fetch fresh data.
    #[serde(default)]
    pub force: bool,
}

/// Result count for list tools: `limit` clamped to 1..=50.
pub fn limit(requested: Option<usize>, default: usize) -> usize {
    requested.unwrap_or(default).clamp(1, 50)
}
