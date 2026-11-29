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
    /// Drop the old value before fetching the next one.
    free_first: bool,
    slots: Mutex<HashMap<String, Slot<T>>>,
}

impl<T> Cache<T> {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            free_first: false,
            slots: Mutex::new(HashMap::new()),
        }
    }

    /// For values so large that two copies at once matter: the old one is dropped before the next
    /// fetch, so a failed forced refresh leaves nothing cached.
    pub fn large(ttl: Duration) -> Self {
        Self {
            free_first: true,
            ..Self::new(ttl)
        }
    }

    /// The cached value, if there is a fresh one. Fetches nothing.
    pub async fn peek(&self, key: &str) -> Option<Arc<T>> {
        let slot = self
            .slots
            .lock()
            .expect("cache lock poisoned")
            .get(key)?
            .clone();
        let entry = slot.lock().await;
        let (at, value) = entry.as_ref()?;
        (at.elapsed() < self.ttl).then(|| value.clone())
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
        if self.free_first {
            *entry = None;
        }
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
    async fn failed_refresh_keeps_the_value_unless_large() {
        let fail = || async { Err(anyhow::anyhow!("boom")) };
        for (cache, kept) in [
            (Cache::new(Duration::from_secs(60)), Some(1)),
            (Cache::large(Duration::from_secs(60)), None),
        ] {
            cache.get("k", false, || async { Ok(1) }).await.unwrap();
            assert!(cache.get("k", true, fail).await.is_err());
            assert_eq!(cache.peek("k").await.as_deref().copied(), kept);
        }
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
