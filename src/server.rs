//! MCP tool surface. Each tool delegates to a module in `tools`.

use std::sync::Arc;

use rmcp::{
    ServerHandler,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};

use crate::{
    App,
    args::{
        AuctionArgs, BazaarArgs, BuffsArgs, CalendarArgs, ForumSearchArgs, ForumThreadArgs,
        GearArgs, GoalArgs, GuideArgs, ListArgs, PlayerArgs, SearchArgs, SectionArgs, SlangArgs,
        WatchArgs, WikiPageArgs, WikiSearchArgs,
    },
    format, tools,
};

const INSTRUCTIONS: &str = include_str!("guide/instructions.md");

/// Runs a list tool with player slang in `query` spelled out, saying so in the answer.
macro_rules! section_tool {
    ($server:ident, $args:ident, $run:path) => {{
        let mut args = $args;
        match prepare_query(&$server.app, &mut args.query).await {
            Ok(note) => respond($run(&$server.app, &args).await.map(|out| match note {
                Some(slang) => slang.explain(&out),
                None => out,
            })),
            Err(error) => respond(Err(error)),
        }
    }};
}

/// Longest error text returned: errors may echo the input.
const MAX_ERROR_CHARS: usize = 1200;

pub struct SkyblockServer {
    app: Arc<App>,
}

#[tool_router]
impl SkyblockServer {
    pub fn new(app: Arc<App>) -> Self {
        Self { app }
    }

    #[tool(
        description = "How to use these tools efficiently. Read once when unsure which tool or section to call.",
        annotations(read_only_hint = true)
    )]
    fn guide(&self, Parameters(args): Parameters<GuideArgs>) -> CallToolResult {
        respond(Ok(tools::guide::run(args.topic.as_deref())))
    }

    #[tool(
        description = "Profile summary: mode, SkyBlock level, purse, bank, fairy souls, skill average, magical power, list of profiles, whether a booster cookie is active.",
        annotations(read_only_hint = true)
    )]
    async fn overview(&self, Parameters(args): Parameters<PlayerArgs>) -> CallToolResult {
        respond(tools::overview::run(&self.app, &args).await)
    }

    #[tool(
        description = "Skill levels. section: omit for all skills, or mining (HotM tree, powder), foraging (HotF tree, whispers), farming, fishing. query filters only the summary; no limit or offset.",
        annotations(read_only_hint = true)
    )]
    async fn skills(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        section_tool!(self, args, tools::skills::run)
    }

    #[tool(
        description = "Gear. Without arguments: active pet, worn armor and equipment in full with stat totals, weapons in storage, other armor. Every row shows stars, books, recomb and dungeon quality, and ends with #ref when the item has one. section: armor, equipment, weapons, wardrobe (limit and offset for the last two and with a filter). query filters by name, or #ref for one exact item (every stat, upgrade and place shown). quality (minimum 0-50) and floor (F1-F7, M1-M7, E; F4 and M1 share a tier) list matching items from worn gear, storage, vault, accessory bag and saved sets, with place and slot.",
        annotations(read_only_hint = true)
    )]
    async fn gear(&self, Parameters(args): Parameters<GearArgs>) -> CallToolResult {
        section_tool!(self, args, tools::gear::run)
    }

    #[tool(
        description = "Permanent buffs. section: omit for the summary; consumables (items eaten for good: Reaper Pepper, Festering Maggot, Dwarven O's and so on, each with count, maximum and effect); perks (essence shop, Jacob's, community upgrades); shards (attributes levelled by syphoned shards; sort: level, rarity, name, id or remaining). The API does not report every consumable: save the unknown ones the player tells you or shows with set, a map of item name to total consumed."
    )]
    async fn buffs(&self, Parameters(args): Parameters<BuffsArgs>) -> CallToolResult {
        section_tool!(self, args, tools::buffs::run)
    }

    #[tool(
        description = "Accessory bag and magical power. section: omit for summary (takes no query, limit or offset), owned, missing, duplicates.",
        annotations(read_only_hint = true)
    )]
    async fn accessories(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        section_tool!(self, args, tools::accessories::run)
    }

    #[tool(
        description = "Pets with rarity and level, active pet first. query filters by pet name.",
        annotations(read_only_hint = true)
    )]
    async fn pets(&self, Parameters(args): Parameters<ListArgs>) -> CallToolResult {
        section_tool!(self, args, tools::pets::run)
    }

    #[tool(
        description = "Stored items grouped by name. section: inventory, enderchest, backpacks (or one as \"backpack 3\"), vault, sacks, potions, fishing, quiver, worn, wardrobe, accessories, other (includes toolkits); omit to search all with query (single items then show #ref, usable as gear query). Without section and query: a summary that takes no limit or offset.",
        annotations(read_only_hint = true)
    )]
    async fn inventory(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        section_tool!(self, args, tools::inventory::run)
    }

    #[tool(
        description = "Collection tiers. section: farming, mining, combat, foraging, fishing, rift; omit for totals (limit and offset need a section or query).",
        annotations(read_only_hint = true)
    )]
    async fn collections(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        section_tool!(self, args, tools::collections::run)
    }

    #[tool(
        description = "Crafted minions, highest tier of each, unique count. query filters by name.",
        annotations(read_only_hint = true)
    )]
    async fn minions(&self, Parameters(args): Parameters<ListArgs>) -> CallToolResult {
        section_tool!(self, args, tools::minions::run)
    }

    #[tool(
        description = "Forge: each forging item with its ready time (UTC) and time left, or READY. Uses NEU forge durations and Quick Forge; a Molten Forge perk is reported but not applied.",
        annotations(read_only_hint = true)
    )]
    async fn forge(&self, Parameters(args): Parameters<PlayerArgs>) -> CallToolResult {
        respond(tools::forge::run(&self.app, &args).await)
    }

    #[tool(
        description = "SkyBlock date, mayor and minister with the current election candidates, and the next events (Dark Auction, Jacob's Farming Contest, Spooky Festival, Traveling Zoo, Hoppity's Hunt, election dates...), in UTC. limit: events to show.",
        annotations(read_only_hint = true)
    )]
    async fn calendar(&self, Parameters(args): Parameters<CalendarArgs>) -> CallToolResult {
        respond(tools::calendar::run(&self.app, &args).await)
    }

    #[tool(
        description = "Slayer levels, XP and boss kills.",
        annotations(read_only_hint = true)
    )]
    async fn slayers(&self, Parameters(args): Parameters<PlayerArgs>) -> CallToolResult {
        respond(tools::slayers::run(&self.app, &args).await)
    }

    #[tool(
        description = "Catacombs and class levels. section: floors or master for per-floor stats (query filters floors; limit and offset page them).",
        annotations(read_only_hint = true)
    )]
    async fn dungeons(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        section_tool!(self, args, tools::dungeons::run)
    }

    #[tool(
        description = "Other data. section: essence, kills, crimson, rift, bestiary, museum (donated items and milestone); omit for the list. query, limit and offset work with essence, kills, bestiary and museum only.",
        annotations(read_only_hint = true)
    )]
    async fn misc(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        section_tool!(self, args, tools::misc::run)
    }

    #[tool(
        description = "Estimated networth by category. section: a category (inventory, enderchest, storage, armor, equipment, wardrobe, accessories, pets, sacks, museum, essence, personal_vault, fishing_bag, potion_bag, quiver, sacks_bag, candy_inventory, carnival_mask_inventory, farming_toolkit, hunting_toolkit) to list its items by value. query, limit and offset need a section.",
        annotations(read_only_hint = true)
    )]
    async fn networth(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        section_tool!(self, args, tools::networth::run)
    }

    #[tool(
        description = "Bazaar prices: instant buy/sell, spread, weekly volume. An exact name or id, or a single match, also shows its order book (buy orders and sell offers, with totals); `depth` sets its levels, `min_sell` and `max_buy` count the items that trade at a price.",
        annotations(read_only_hint = true)
    )]
    async fn bazaar(&self, Parameters(args): Parameters<BazaarArgs>) -> CallToolResult {
        respond(tools::bazaar::run(&self.app, &args).await)
    }

    #[tool(
        description = "Active BIN auctions by item name or id, cheapest first (lowest BIN). Shows stars, dungeon quality and floor, enchantments and upgrades, and a /viewauction command per listing; filter with `with` (enchantments, upgrades, reforge, held pet item), `rarity`, `min_stars`, `quality` and `floor`.",
        annotations(read_only_hint = true)
    )]
    async fn auctions(&self, Parameters(args): Parameters<AuctionArgs>) -> CallToolResult {
        respond(tools::auctions::run(&self.app, &args).await)
    }

    #[tool(
        description = "Watches, checked every 50 seconds and delivered as events to the server's webhook. action: create, list or cancel (id). kind: bazaar (instasell price or instabuy price with amount), auction (a BIN at or below max_price, same name rules as auctions), forge (processes ready, any or all, optionally minutes_before), event (a calendar event minutes_before its start), my_auctions (a sale of the player's auctions). One-shot unless repeat is true. At most 20 watches. Creating needs the server to deliver events: WEBHOOK_SECRET_PATH (SSE) or WEBHOOK_MODE=discord."
    )]
    async fn watch(&self, Parameters(args): Parameters<WatchArgs>) -> CallToolResult {
        respond(tools::watch::run(&self.app, &args).await)
    }

    #[tool(
        description = "Goals the player wants to reach, kept for later. action: add, list, edit (id) or remove (id). text is the goal in the player's words. Without track a goal is marked done by hand: edit with done true or false. track: purse, bank, networth or magical_power, reached at target (a plain number of coins or magical power), or item, owned (stored in any container, worn, or as a pet; item as for the item tool, e.g. terminator, ender dragon). list checks the tracked goals and marks the reached ones done for good. edit track none turns a tracked goal into a manual one."
    )]
    async fn goal(&self, Parameters(args): Parameters<GoalArgs>) -> CallToolResult {
        respond(tools::goal::run(&self.app, &args).await)
    }

    #[tool(
        description = "Item reference: id, rarity, category, NPC sell price, stats.",
        annotations(read_only_hint = true)
    )]
    async fn item(&self, Parameters(args): Parameters<SearchArgs>) -> CallToolResult {
        respond(tools::item::run(&self.app, &args).await)
    }

    #[tool(
        description = "What a player's slang or abbreviation means (edrag, aotv, hype, ...). Use for any word you do not know, before guessing or asking the user. bazaar, auctions and item understand slang by themselves.",
        annotations(read_only_hint = true)
    )]
    async fn slang(&self, Parameters(args): Parameters<SlangArgs>) -> CallToolResult {
        respond(tools::slang::run(&self.app, &args.query).await)
    }

    #[tool(
        description = "Search the SkyBlock wiki for pages: mechanics, items, mobs, recipes, updates.",
        annotations(read_only_hint = true)
    )]
    async fn wiki_search(&self, Parameters(args): Parameters<WikiSearchArgs>) -> CallToolResult {
        respond(tools::wiki::search(&self.app, &args).await)
    }

    #[tool(
        description = "Read a SkyBlock wiki page (wikitext). Long pages: pass section, or offset to continue.",
        annotations(read_only_hint = true)
    )]
    async fn wiki_page(&self, Parameters(args): Parameters<WikiPageArgs>) -> CallToolResult {
        respond(tools::wiki::page(&self.app, &args).await)
    }

    #[tool(
        description = "Search the SkyBlock sections of the official Hypixel forums: player advice such as where or how to farm, mine or make money. Player-written, check dates.",
        annotations(read_only_hint = true)
    )]
    async fn forum_search(&self, Parameters(args): Parameters<ForumSearchArgs>) -> CallToolResult {
        respond(tools::forum::search(&self.app, &args).await)
    }

    #[tool(
        description = "Read the posts of a Hypixel forum thread found with forum_search. A result such as 123/post-456 opens at that post.",
        annotations(read_only_hint = true)
    )]
    async fn forum_thread(&self, Parameters(args): Parameters<ForumThreadArgs>) -> CallToolResult {
        respond(tools::forum::thread(&self.app, &args).await)
    }
}

#[tool_handler]
impl ServerHandler for SkyblockServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(INSTRUCTIONS)
    }
}

/// A query whose slang was spelled out before the tool ran.
struct Reading {
    asked: String,
    /// The filter the tool searched with.
    filter: String,
}

impl Reading {
    /// Tells how the words were understood, showing them as asked instead of the filter.
    fn explain(&self, out: &str) -> String {
        let name = self.filter.rsplit('|').next().unwrap_or(&self.filter);
        let out = out.replace(&self.filter, &self.asked);
        tools::slang::read_as(&self.asked, name, &out)
    }
}

/// Rejects a query that cannot match anything and spells out slang in it.
async fn prepare_query(app: &App, args: &mut Option<String>) -> anyhow::Result<Option<Reading>> {
    let Some(query) = args
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(str::to_string)
    else {
        return Ok(None);
    };
    crate::args::latin("query", &query)?;
    if format::squash(&query).is_empty() {
        anyhow::bail!("query needs at least one letter or digit");
    }
    format::check_length("query", &query)?;
    // A #ref names one item exactly: slang must not rewrite it.
    if query.starts_with('#') {
        return Ok(None);
    }
    let glossary = tools::slang::glossary(app, &query).await?;
    Ok(glossary.filter(&query).map(|filter| {
        *args = Some(filter.clone());
        Reading {
            asked: query,
            filter,
        }
    }))
}

/// Keeps both ends of a long text: what went wrong and what is accepted instead.
fn shorten(text: String) -> String {
    let length = text.chars().count();
    if length <= MAX_ERROR_CHARS {
        return text;
    }
    let head: String = text.chars().take(MAX_ERROR_CHARS / 2).collect();
    let tail: String = text.chars().skip(length - MAX_ERROR_CHARS / 2).collect();
    format!("{head} … {tail}")
}

/// Failures are reported inside the result so the model can read and react to them.
fn respond(result: anyhow::Result<String>) -> CallToolResult {
    match result {
        Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
        Err(error) => {
            CallToolResult::error(vec![ContentBlock::text(shorten(format!("{error:#}")))])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explains_slang_without_showing_the_filter() {
        let reading = Reading {
            asked: "juju".into(),
            filter: "juju|Juju Shortbow".into(),
        };
        assert_eq!(
            reading.explain("1 item matching 'juju|Juju Shortbow'"),
            "read 'juju' as 'Juju Shortbow'\n1 item matching 'juju'"
        );
    }

    #[test]
    fn shortens_long_errors_keeping_both_ends() {
        let out = shorten(format!(
            "no profile '{}', available: Peach",
            "x".repeat(5000)
        ));
        assert!(out.chars().count() <= MAX_ERROR_CHARS + 3);
        assert!(out.starts_with("no profile 'xx") && out.ends_with("available: Peach"));
    }
}
