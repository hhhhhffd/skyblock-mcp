//! Hypixel and Mojang API access: caching, rate limiting, error messages.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::cache::Cache;

const API: &str = "https://api.hypixel.net/v2";
const PROFILE_TTL: Duration = Duration::from_secs(15);
const ITEMS_TTL: Duration = Duration::from_secs(15);
const STATIC_TTL: Duration = Duration::from_secs(3600);
const BAZAAR_TTL: Duration = Duration::from_secs(20);
const ELECTION_TTL: Duration = Duration::from_secs(300);
const RATE_WINDOW: Duration = Duration::from_secs(300);
/// Slightly under the key's 300 requests per 5 minutes.
const RATE_LIMIT: usize = 290;

pub struct Player {
    pub name: String,
    /// Without dashes, as Hypixel keys profile members.
    pub uuid: String,
}

pub struct Hypixel {
    http: reqwest::Client,
    api_key: String,
    sent: Mutex<VecDeque<Instant>>,
    players: Cache<Player>,
    profiles: Cache<Value>,
    museums: Cache<Value>,
    gardens: Cache<Value>,
    items: Cache<Value>,
    static_resources: Cache<Value>,
    bazaar: Cache<Value>,
    election: Cache<Value>,
}

impl Hypixel {
    pub fn new(http: reqwest::Client, api_key: String) -> Self {
        Self {
            http,
            api_key,
            sent: Mutex::default(),
            // Name/UUID pairs rarely change: keep them until restart.
            players: Cache::new(Duration::from_secs(u32::MAX.into())),
            profiles: Cache::new(PROFILE_TTL),
            museums: Cache::new(PROFILE_TTL),
            gardens: Cache::new(PROFILE_TTL),
            items: Cache::new(ITEMS_TTL),
            static_resources: Cache::new(STATIC_TTL),
            bazaar: Cache::new(BAZAAR_TTL),
            election: Cache::new(ELECTION_TTL),
        }
    }

    /// Resolves a Minecraft name or UUID.
    pub async fn player(&self, query: &str) -> Result<Arc<Player>> {
        let query = query.trim();
        let compact = query.replace('-', "");
        let is_uuid = compact.len() == 32 && compact.chars().all(|c| c.is_ascii_hexdigit());
        let is_name = !query.is_empty()
            && query.len() <= 16
            && query.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let url = if is_uuid {
            format!("https://sessionserver.mojang.com/session/minecraft/profile/{compact}")
        } else if is_name {
            format!("https://api.mojang.com/users/profiles/minecraft/{query}")
        } else {
            bail!("'{query}' is not a valid Minecraft name or UUID");
        };
        self.players
            .get(&query.to_ascii_lowercase(), false, || async {
                let response = self
                    .http
                    .get(url)
                    .send()
                    .await
                    .context("Mojang request failed")?;
                let status = response.status();
                if status == StatusCode::NOT_FOUND || status == StatusCode::NO_CONTENT {
                    bail!("no Minecraft player named '{query}'");
                }
                if !status.is_success() {
                    bail!("Mojang API returned {status}");
                }
                let body: Value = response.json().await.context("bad Mojang response")?;
                Ok(Player {
                    name: field(&body, "name")?,
                    uuid: field(&body, "id")?,
                })
            })
            .await
    }

    /// `/skyblock/profiles`: `{ "profiles": [...] }`.
    pub async fn profiles(&self, uuid: &str, force: bool) -> Result<Arc<Value>> {
        self.profiles
            .get(uuid, force, || {
                self.keyed(format!("{API}/skyblock/profiles?uuid={uuid}"))
            })
            .await
    }

    /// `/skyblock/museum`: `{ "members": { uuid: ... } }`.
    pub async fn museum(&self, profile_id: &str, force: bool) -> Result<Arc<Value>> {
        self.museums
            .get(profile_id, force, || {
                self.keyed(format!("{API}/skyblock/museum?profile={profile_id}"))
            })
            .await
    }

    /// `/skyblock/garden`: `{ "garden": ... }`, `null` for a profile without a Garden.
    pub async fn garden(&self, profile_id: &str, force: bool) -> Result<Arc<Value>> {
        self.gardens
            .get(profile_id, force, || async {
                let url = format!("{API}/skyblock/garden?profile={profile_id}");
                match self.keyed(url).await {
                    Err(error) if error.to_string().contains("Hypixel API error 404") => {
                        Ok(json!({ "garden": null }))
                    }
                    other => other,
                }
            })
            .await
    }

    /// `/resources/skyblock/items`: `{ "items": [...] }`.
    pub async fn items(&self, force: bool) -> Result<Arc<Value>> {
        self.items
            .get("items", force, || {
                self.public(format!("{API}/resources/skyblock/items"))
            })
            .await
    }

    /// `/resources/skyblock/skills`: `{ "skills": { "FARMING": ... } }`.
    pub async fn skill_tables(&self, force: bool) -> Result<Arc<Value>> {
        self.static_resources
            .get("skills", force, || {
                self.public(format!("{API}/resources/skyblock/skills"))
            })
            .await
    }

    /// `/resources/skyblock/collections`: `{ "collections": { "FARMING": ... } }`.
    pub async fn collection_tables(&self, force: bool) -> Result<Arc<Value>> {
        self.static_resources
            .get("collections", force, || {
                self.public(format!("{API}/resources/skyblock/collections"))
            })
            .await
    }

    /// `/skyblock/bazaar`: `{ "products": { id: ... } }`.
    pub async fn bazaar(&self, force: bool) -> Result<Arc<Value>> {
        self.bazaar
            .get("bazaar", force, || {
                self.public(format!("{API}/skyblock/bazaar"))
            })
            .await
    }

    /// `/resources/skyblock/election`: `{ "mayor": ..., "current": ... }`.
    pub async fn election(&self, force: bool) -> Result<Arc<Value>> {
        self.election
            .get("election", force, || {
                self.public(format!("{API}/resources/skyblock/election"))
            })
            .await
    }

    /// One page of active auctions. Not cached here: the auction index caches the digest.
    pub async fn auction_page(&self, page: u64) -> Result<Value> {
        self.public(format!("{API}/skyblock/auctions?page={page}"))
            .await
    }

    /// `/skyblock/auction?player=`: the player's auctions, active and ended. Not cached: the
    /// watches poll it, and every call counts against the key's limit.
    pub async fn player_auctions(&self, player_uuid: &str) -> Result<Value> {
        self.keyed(format!("{API}/skyblock/auction?player={player_uuid}"))
            .await
    }

    /// `/skyblock/auctions_ended`: `{ "auctions": [{ "auction_id", "price", ... }] }` for the
    /// auctions that ended in the last minute.
    pub async fn ended_auctions(&self) -> Result<Value> {
        self.public(format!("{API}/skyblock/auctions_ended")).await
    }

    async fn keyed(&self, url: String) -> Result<Value> {
        self.reserve()?;
        let request = self.http.get(url).header("API-Key", &self.api_key);
        send(request).await
    }

    /// Endpoints that need no key and do not count against its limit.
    async fn public(&self, url: String) -> Result<Value> {
        send(self.http.get(url)).await
    }

    fn reserve(&self) -> Result<()> {
        let mut sent = self.sent.lock().expect("rate limiter lock poisoned");
        while sent.front().is_some_and(|at| at.elapsed() >= RATE_WINDOW) {
            sent.pop_front();
        }
        if sent.len() >= RATE_LIMIT {
            let wait = RATE_WINDOW.saturating_sub(sent[0].elapsed()).as_secs() + 1;
            bail!("Hypixel rate limit reached, retry in {wait}s (avoid force=true)");
        }
        sent.push_back(Instant::now());
        Ok(())
    }
}

async fn send(request: reqwest::RequestBuilder) -> Result<Value> {
    let response = request
        .send()
        .await
        .map_err(|e| anyhow!("Hypixel request failed: {}", e.without_url()))?;
    let status = response.status();
    if status == StatusCode::TOO_MANY_REQUESTS {
        let wait = response
            .headers()
            .get("retry-after")
            .or_else(|| response.headers().get("ratelimit-reset"))
            .and_then(|v| v.to_str().ok())
            .unwrap_or("60")
            .to_string();
        bail!("Hypixel rate limit reached, retry in {wait}s");
    }
    if status == StatusCode::FORBIDDEN {
        bail!("Hypixel rejected the API key (expired or invalid). Update HYPIXEL_API_KEY");
    }
    let body: Value = response
        .json()
        .await
        .map_err(|e| anyhow!("bad Hypixel response ({status}): {}", e.without_url()))?;
    if !status.is_success() || body["success"] == Value::Bool(false) {
        let cause = body["cause"].as_str().unwrap_or("unknown error");
        bail!("Hypixel API error {status}: {cause}");
    }
    Ok(body)
}

fn field(body: &Value, name: &str) -> Result<String> {
    body[name]
        .as_str()
        .map(str::to_string)
        .with_context(|| format!("Mojang response has no '{name}'"))
}
