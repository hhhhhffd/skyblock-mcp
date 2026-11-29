//! Constants from the NotEnoughUpdates repository, refreshed every 6 hours with a disk fallback.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::cache::Cache;

const BASE: &str =
    "https://raw.githubusercontent.com/NotEnoughUpdates/NotEnoughUpdates-REPO/master/constants";
const ITEMS: &str =
    "https://raw.githubusercontent.com/NotEnoughUpdates/NotEnoughUpdates-REPO/master/items";
const TTL: Duration = Duration::from_secs(6 * 3600);
/// A failed item request is not repeated for this long: a missing item would otherwise be requested
/// again for every process of every watch.
const MISSING_TTL: Duration = Duration::from_secs(300);

pub struct Neu {
    http: reqwest::Client,
    dir: PathBuf,
    cache: Cache<Value>,
    items: Cache<Value>,
    /// Item id -> when its last request failed.
    missing: Mutex<HashMap<String, Instant>>,
}

impl Neu {
    pub fn new(http: reqwest::Client, dir: PathBuf) -> Self {
        Self {
            http,
            dir,
            cache: Cache::new(TTL),
            items: Cache::new(TTL),
            missing: Mutex::new(HashMap::new()),
        }
    }

    /// NEU `items/<id>.json`, e.g. `GLACITE_AMALGAMATION` or a pet such as `AMMONITE;4`. Kept in
    /// memory only: item files are fetched on demand and there are many of them.
    pub async fn item(&self, id: &str) -> Result<Arc<Value>> {
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ';')
        {
            bail!("'{id}' is not a NEU item id");
        }
        if self.recently_failed(id) {
            bail!("NEU item {id} could not be loaded a moment ago");
        }
        let item = self
            .items
            .get(id, false, || async {
                let url = format!("{ITEMS}/{}.json", id.replace(';', "%3B"));
                let response = self.http.get(url).send().await?;
                let text = response.error_for_status()?.text().await?;
                serde_json::from_str(&text).with_context(|| format!("NEU item {id} is not JSON"))
            })
            .await;
        if item.is_err() {
            self.remember_failure(id);
        }
        item
    }

    fn recently_failed(&self, id: &str) -> bool {
        self.missing
            .lock()
            .expect("NEU lock poisoned")
            .get(id)
            .is_some_and(|at| at.elapsed() < MISSING_TTL)
    }

    fn remember_failure(&self, id: &str) {
        self.missing
            .lock()
            .expect("NEU lock poisoned")
            .insert(id.to_string(), Instant::now());
    }

    /// `name` is a file in NEU `constants/`, e.g. `pets.json`.
    pub async fn constants(&self, name: &'static str) -> Result<Arc<Value>> {
        self.cache
            .get(name, false, || async {
                let path = self.dir.join(name);
                let downloaded = self.download(name).await.and_then(|text| {
                    let value = serde_json::from_str(&text)
                        .with_context(|| format!("NEU {name} is not JSON"))?;
                    Ok((text, value))
                });
                match downloaded {
                    Ok((text, value)) => {
                        if let Err(error) = self.store(&path, &text).await {
                            tracing::warn!(%error, name, "cannot save NEU file");
                        }
                        Ok(value)
                    }
                    Err(error) => {
                        tracing::warn!(%error, name, "NEU download failed, using disk copy");
                        let text = tokio::fs::read_to_string(&path).await.with_context(|| {
                            format!("NEU {name} unavailable: {error:#}, no disk copy")
                        })?;
                        serde_json::from_str(&text)
                            .with_context(|| format!("disk copy of NEU {name} is corrupt"))
                    }
                }
            })
            .await
    }

    async fn download(&self, name: &str) -> Result<String> {
        let response = self.http.get(format!("{BASE}/{name}")).send().await?;
        Ok(response.error_for_status()?.text().await?)
    }

    async fn store(&self, path: &std::path::Path, text: &str) -> Result<()> {
        tokio::fs::create_dir_all(&self.dir).await?;
        tokio::fs::write(path, text).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_item_is_not_requested_again_for_a_while() {
        let neu = Neu::new(reqwest::Client::new(), PathBuf::from("unused"));
        assert!(!neu.recently_failed("AMMONITE;4"));
        neu.remember_failure("AMMONITE;4");
        assert!(neu.recently_failed("AMMONITE;4"));
        assert!(!neu.recently_failed("AMMONITE;5"));
    }
}
