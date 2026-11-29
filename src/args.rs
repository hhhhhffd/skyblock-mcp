//! Tool arguments. Doc comments become the parameter descriptions the model sees.

use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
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
pub struct SectionArgs {
    /// Minecraft name or UUID. Omit for the server owner.
    pub player: Option<String>,
    /// Profile cute name (e.g. "Peach"). Omit for the default profile.
    pub profile: Option<String>,
    /// Part of the data to show, see the tool description. Omit for the summary.
    pub section: Option<String>,
    /// Case-insensitive filter on names.
    pub query: Option<String>,
    /// Maximum list entries (default depends on the tool).
    pub limit: Option<usize>,
    /// List entries to skip.
    #[serde(default)]
    pub offset: usize,
    /// Bypass the cache and fetch fresh data.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchArgs {
    /// Item name or id, case-insensitive substring (e.g. "enchanted diamond").
    pub query: String,
    /// Maximum results (default 10, max 50).
    pub limit: Option<usize>,
    /// Results to skip.
    #[serde(default)]
    pub offset: usize,
    /// Bypass the cache and fetch fresh data.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WikiSearchArgs {
    /// Words to search for.
    pub query: String,
    /// Maximum results (default 8, max 50).
    pub limit: Option<usize>,
    /// Results to skip.
    #[serde(default)]
    pub offset: usize,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WikiPageArgs {
    /// Page title, as returned by wiki_search.
    pub title: String,
    /// Section heading to read. Omit for the page start and the section list.
    pub section: Option<String>,
    /// Lines to skip, to continue a cut-off answer.
    #[serde(default)]
    pub offset: usize,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GuideArgs {
    /// "overview", "profile", "market", "wiki" or "context". Omit for the topic list and basics.
    pub topic: Option<String>,
}

/// Result count for list tools: `limit` clamped to 1..=50.
pub fn limit(requested: Option<usize>, default: usize) -> usize {
    requested.unwrap_or(default).clamp(1, 50)
}
