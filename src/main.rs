mod args;
mod cache;
mod config;
mod format;
mod html;
mod hypixel;
mod inventory;
mod neu;
mod profile;
mod server;
mod slang;
mod tools;

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use axum::{Router, http::StatusCode};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use tracing_subscriber::EnvFilter;

pub struct App {
    pub config: config::Config,
    pub http: reqwest::Client,
    pub hypixel: hypixel::Hypixel,
    pub neu: neu::Neu,
    pub auctions: tools::auctions::Index,
    pub forum: tools::forum::Forum,
}

#[tokio::main]
async fn main() -> Result<()> {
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
        http,
        config,
    });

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
    let router = Router::new()
        .nest_service(&format!("/{}/mcp", app.config.secret), mcp)
        .fallback(|| async { StatusCode::NOT_FOUND });

    let listener = tokio::net::TcpListener::bind(&app.config.bind_addr)
        .await
        .with_context(|| format!("cannot listen on {}", app.config.bind_addr))?;
    tracing::info!(address = %app.config.bind_addr, "listening, MCP path is /<MCP_SECRET_PATH>/mcp");
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown())
        .await
        .context("server failed")
}

async fn shutdown() {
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
}
