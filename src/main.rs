mod args;
mod cache;
mod config;
mod consumed;
mod discord;
mod format;
mod goals;
mod html;
mod hypixel;
mod inventory;
mod neu;
mod profile;
mod server;
mod slang;
mod tools;
mod watch;

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use axum::{Router, extract::Query, http::HeaderMap, response::Redirect, routing::get};
use config::Webhook;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;

pub struct App {
    pub config: config::Config,
    pub http: reqwest::Client,
    pub hypixel: hypixel::Hypixel,
    pub neu: neu::Neu,
    pub auctions: tools::auctions::Index,
    pub forum: tools::forum::Forum,
    pub watches: Arc<watch::Watches>,
    pub goals: goals::Goals,
    pub consumed: consumed::Consumed,
}

/// glibc gives busy threads separate memory arenas and rarely returns them: with the auction
/// download this doubles the memory held. Must run before other threads start.
fn limit_allocator_arenas() {
    #[cfg(target_env = "gnu")]
    // SAFETY: mallopt only changes allocator settings; no other thread exists yet.
    if std::env::var_os("MALLOC_ARENA_MAX").is_none()
        && unsafe { libc::mallopt(libc::M_ARENA_MAX, 2) } == 0
    {
        eprintln!("warning: cannot limit allocator arenas");
    }
}

fn main() -> Result<()> {
    limit_allocator_arenas();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("cannot start the async runtime")?
        .block_on(serve())
}

async fn serve() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,rmcp=warn")),
        )
        .with_ansi(false)
        .init();

    let config = config::Config::from_env()?;
    let http = reqwest::Client::builder()
        .user_agent(concat!("skyblock-mcp/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        .build()
        .context("cannot build HTTP client")?;
    let app = Arc::new(App {
        hypixel: hypixel::Hypixel::new(http.clone(), config.api_key.clone()),
        neu: neu::Neu::new(http.clone(), config.data_dir.clone()),
        auctions: tools::auctions::Index::new(),
        forum: tools::forum::Forum::new(),
        watches: Arc::new(
            watch::Watches::load(config.data_dir.clone()).context("cannot load watches")?,
        ),
        goals: goals::Goals::load(config.data_dir.clone()).context("cannot load goals")?,
        consumed: consumed::Consumed::load(config.data_dir.clone())
            .context("cannot load consumed items")?,
        http,
        config,
    });
    tokio::spawn(watch::run(app.clone()));
    let discord_url = match &app.config.webhook {
        Webhook::Discord(url) => Some(url.clone()),
        Webhook::Sse { .. } => None,
    };
    app.watches
        .sync_discord(discord_url.is_some())
        .context("cannot save watch state")?;
    if let Some(url) = discord_url {
        tokio::spawn(discord::run(app.watches.clone(), app.http.clone(), url));
    }

    // Stateless: restarts do not break connected clients.
    let mut mcp_config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true);
    mcp_config
        .allowed_hosts
        .extend(app.config.allowed_hosts.iter().cloned());

    let handler_app = app.clone();
    let mcp = StreamableHttpService::new(
        move || Ok(server::SkyblockServer::new(handler_app.clone())),
        Arc::new(LocalSessionManager::default()),
        mcp_config,
    );
    // The secret path is the only authentication; it must never be logged.
    // A wrong path is redirected to the player's public stats page instead of answering 404.
    let stats_url = format!("https://sky.shiiyu.moe/stats/{}", app.config.ign);
    let mut router = Router::new().nest_service(&format!("/{}/mcp", app.config.secret), mcp);
    if let Webhook::Sse {
        webhook_secret: Some(webhook_secret),
    } = &app.config.webhook
    {
        let watches_app = app.clone();
        router = router.route(
            &format!("/{webhook_secret}/webhook"),
            get(move |headers: HeaderMap, query: Query<watch::Replay>| {
                let watches = watches_app.watches.clone();
                async move { watch::webhook(watches, &headers, query.0) }
            }),
        );
    }
    let router = router.fallback(move || {
        let stats_url = stats_url.clone();
        async move { Redirect::temporary(&stats_url) }
    });

    let listener = tokio::net::TcpListener::bind(&app.config.bind_addr)
        .await
        .with_context(|| format!("cannot listen on {}", app.config.bind_addr))?;
    tracing::info!(address = %app.config.bind_addr, "listening, MCP path is /<MCP_SECRET_PATH>/mcp");
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown(app.watches.shutdown.clone()))
        .await
        .context("server failed")
}

/// Waits for SIGTERM or Ctrl-C, then ends the watch checks and the open SSE streams: axum waits
/// for every connection to close, and the streams never close on their own.
async fn shutdown(watches_shutdown: CancellationToken) {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::terminate()) {
        Ok(mut terminate) => {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
        }
        Err(error) => {
            tracing::warn!(%error, "cannot listen for SIGTERM");
            let _ = tokio::signal::ctrl_c().await;
        }
    }
    watches_shutdown.cancel();
}
