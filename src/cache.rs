use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::Result;

type Slot<T> = Arc<tokio::sync::Mutex<Option<(Instant, Arc<T>)>>>;

/// Keyed in-memory TTL cache. Concurrent requests for one key share a single fetch.
pub struct Cache<T> {
    ttl: Duration,
    slots: Mutex<HashMap<String, Slot<T>>>,
}

impl<T> Cache<T> {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            slots: Mutex::new(HashMap::new()),
        }
    }

    /// Returns the cached value, or runs `fetch`. With `force`, only a value fetched after this
    /// call started is accepted. Failed fetches are not cached.
    pub async fn get<F, Fut>(&self, key: &str, force: bool, fetch: F) -> Result<Arc<T>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let started = Instant::now();
        let slot = {
            let mut slots = self.slots.lock().expect("cache lock poisoned");
            // Drop expired entries nobody is using, so looked-up players do not pile up.
            slots.retain(|k, slot| {
                k == key
                    || Arc::strong_count(slot) > 1
                    || slot.try_lock().is_ok_and(|entry| {
                        entry
                            .as_ref()
                            .is_some_and(|(at, _)| at.elapsed() < self.ttl)
                    })
            });
            slots.entry(key.to_string()).or_default().clone()
        };
        let mut entry = slot.lock().await;
        if let Some((at, value)) = entry.as_ref() {
            let fresh = if force {
                *at >= started
            } else {
                at.elapsed() < self.ttl
            };
            if fresh {
                return Ok(value.clone());
            }
        }
        // Freed first: two copies of a large value at once would double the memory held.
        *entry = None;
        let value = Arc::new(fetch().await?);
        *entry = Some((Instant::now(), value.clone()));
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn caches_until_forced() {
        let cache = Cache::new(Duration::from_secs(60));
        let first = cache.get("k", false, || async { Ok(1) }).await.unwrap();
        let cached = cache.get("k", false, || async { Ok(2) }).await.unwrap();
        let forced = cache.get("k", true, || async { Ok(3) }).await.unwrap();
        assert_eq!((*first, *cached, *forced), (1, 1, 3));
    }

    #[tokio::test]
    async fn failures_are_not_cached() {
        let cache = Cache::<u8>::new(Duration::from_secs(60));
        let failed = cache
            .get("k", false, || async { Err(anyhow::anyhow!("boom")) })
            .await;
        assert!(failed.is_err());
        assert_eq!(*cache.get("k", false, || async { Ok(1) }).await.unwrap(), 1);
    }
}
