//! Constants from the NotEnoughUpdates repository, refreshed every 6 hours with a disk fallback.

use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use serde_json::Value;

use crate::cache::Cache;

const BASE: &str =
    "https://raw.githubusercontent.com/NotEnoughUpdates/NotEnoughUpdates-REPO/master/constants";
const TTL: Duration = Duration::from_secs(6 * 3600);

pub struct Neu {
    http: reqwest::Client,
    dir: PathBuf,
    cache: Cache<Value>,
}

impl Neu {
    pub fn new(http: reqwest::Client, dir: PathBuf) -> Self {
        Self {
            http,
            dir,
            cache: Cache::new(TTL),
        }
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
