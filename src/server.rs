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
        AuctionArgs, ForumSearchArgs, ForumThreadArgs, GuideArgs, PlayerArgs, SearchArgs,
        SectionArgs, WikiPageArgs, WikiSearchArgs,
    },
    tools,
};

const INSTRUCTIONS: &str = include_str!("guide/instructions.md");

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
        description = "Profile summary: mode, SkyBlock level, purse, bank, fairy souls, skill average, magical power, list of profiles.",
        annotations(read_only_hint = true)
    )]
    async fn overview(&self, Parameters(args): Parameters<PlayerArgs>) -> CallToolResult {
        respond(tools::overview::run(&self.app, &args).await)
    }

    #[tool(
        description = "Skill levels. section: omit for all skills, or mining (HotM, powder), farming, fishing.",
        annotations(read_only_hint = true)
    )]
    async fn skills(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        respond(tools::skills::run(&self.app, &args).await)
    }

    #[tool(
        description = "Equipped gear. section: armor, equipment, weapons, wardrobe. query filters by item name.",
        annotations(read_only_hint = true)
    )]
    async fn gear(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        respond(tools::gear::run(&self.app, &args).await)
    }

    #[tool(
        description = "Accessory bag and magical power. section: omit for summary, owned, missing, duplicates.",
        annotations(read_only_hint = true)
    )]
    async fn accessories(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        respond(tools::accessories::run(&self.app, &args).await)
    }

    #[tool(
        description = "Pets with rarity and level, active pet first. query filters by pet name.",
        annotations(read_only_hint = true)
    )]
    async fn pets(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        respond(tools::pets::run(&self.app, &args).await)
    }

    #[tool(
        description = "Stored items grouped by name. section: inventory, enderchest, backpacks, vault, sacks, potions, fishing, quiver, worn, wardrobe, accessories, other; omit to search all with query.",
        annotations(read_only_hint = true)
    )]
    async fn inventory(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        respond(tools::inventory::run(&self.app, &args).await)
    }

    #[tool(
        description = "Collection tiers. section: farming, mining, combat, foraging, fishing, rift; omit for totals.",
        annotations(read_only_hint = true)
    )]
    async fn collections(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        respond(tools::collections::run(&self.app, &args).await)
    }

    #[tool(
        description = "Crafted minions, highest tier of each, unique count. query filters by name.",
        annotations(read_only_hint = true)
    )]
    async fn minions(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        respond(tools::minions::run(&self.app, &args).await)
    }

    #[tool(
        description = "Slayer levels, XP and boss kills.",
        annotations(read_only_hint = true)
    )]
    async fn slayers(&self, Parameters(args): Parameters<PlayerArgs>) -> CallToolResult {
        respond(tools::slayers::run(&self.app, &args).await)
    }

    #[tool(
        description = "Catacombs and class levels. section: floors or master for per-floor stats.",
        annotations(read_only_hint = true)
    )]
    async fn dungeons(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        respond(tools::dungeons::run(&self.app, &args).await)
    }

    #[tool(
        description = "Other data. section: essence, kills, crimson, rift, bestiary; omit for the list.",
        annotations(read_only_hint = true)
    )]
    async fn misc(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        respond(tools::misc::run(&self.app, &args).await)
    }

    #[tool(
        description = "Estimated networth by category. section: a category (inventory, enderchest, storage, armor, equipment, wardrobe, accessories, pets, sacks, museum, essence, personal_vault, fishing_bag, potion_bag, quiver, sacks_bag, candy_inventory, carnival_mask_inventory, farming_toolkit, hunting_toolkit) to list its items by value.",
        annotations(read_only_hint = true)
    )]
    async fn networth(&self, Parameters(args): Parameters<SectionArgs>) -> CallToolResult {
        respond(tools::networth::run(&self.app, &args).await)
    }

    #[tool(
        description = "Bazaar prices: instant buy/sell, spread, weekly volume.",
        annotations(read_only_hint = true)
    )]
    async fn bazaar(&self, Parameters(args): Parameters<SearchArgs>) -> CallToolResult {
        respond(tools::bazaar::run(&self.app, &args).await)
    }

    #[tool(
        description = "Active BIN auctions by item name or id, cheapest first (lowest BIN). Shows stars, enchantments and upgrades; filter with `with` and `min_stars`.",
        annotations(read_only_hint = true)
    )]
    async fn auctions(&self, Parameters(args): Parameters<AuctionArgs>) -> CallToolResult {
        respond(tools::auctions::run(&self.app, &args).await)
    }

    #[tool(
        description = "Item reference: id, rarity, category, NPC sell price, stats.",
        annotations(read_only_hint = true)
    )]
    async fn item(&self, Parameters(args): Parameters<SearchArgs>) -> CallToolResult {
        respond(tools::item::run(&self.app, &args).await)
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
        description = "Read the posts of a Hypixel forum thread found with forum_search.",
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

/// Failures are reported inside the result so the model can read and react to them.
fn respond(result: anyhow::Result<String>) -> CallToolResult {
    match result {
        Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
        Err(error) => CallToolResult::error(vec![ContentBlock::text(format!("{error:#}"))]),
    }
}
