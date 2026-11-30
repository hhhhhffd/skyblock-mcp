//! Delivers watch events to a Discord webhook (`WEBHOOK_MODE=discord`): one message per event, in
//! order. The webhook URL is a secret, so neither logs nor errors repeat it.

use std::{sync::Arc, time::Duration};

use reqwest::{Client, StatusCode, Url};
use serde_json::{Value, json};

use crate::watch::{Event, Watches};

/// Discord refuses longer content.
const MAX_CONTENT: usize = 2000;
const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(300);

enum Outcome {
    Delivered,
    /// Any other 4xx: the message itself is refused, so retrying would not help.
    Rejected(StatusCode),
    /// Try again later: after the wait Discord asked for, or after the backoff when `None`.
    Retry(Option<Duration>),
}

/// Delivers the events after the Discord cursor until shutdown. A failed delivery is retried, and
/// the events after it wait, so the order holds. The cursor moves past an event only once it is
/// delivered or rejected, so an event not yet delivered survives a restart.
pub async fn run(watches: Arc<Watches>, http: Client, url: Url) {
    let mut backoff = MIN_BACKOFF;
    while let Some(event) = watches.next_for_discord().await {
        let message = message(&event);
        loop {
            match post(&http, &url, &message).await {
                Outcome::Delivered => break,
                Outcome::Rejected(status) => {
                    tracing::error!(event = event.id, %status, "Discord rejected an event, dropping it");
                    break;
                }
                Outcome::Retry(retry_after) => {
                    let wait = retry_after.unwrap_or(backoff);
                    if retry_after.is_none() {
                        backoff = (backoff * 2).min(MAX_BACKOFF);
                    }
                    tracing::warn!(
                        event = event.id,
                        wait_secs = wait.as_secs_f64(),
                        "Discord delivery failed, retrying"
                    );
                    tokio::select! {
                        () = tokio::time::sleep(wait) => {}
                        () = watches.shutdown.cancelled() => return,
                    }
                }
            }
        }
        backoff = MIN_BACKOFF;
        // Only the saving is retried: the event would otherwise be sent again and again.
        while let Err(error) = watches.mark_discord_delivered(event.id) {
            tracing::error!(
                event = event.id,
                error = format!("{error:#}"),
                "cannot save Discord delivery progress"
            );
            tokio::select! {
                () = tokio::time::sleep(backoff) => {}
                () = watches.shutdown.cancelled() => return,
            }
            backoff = (backoff * 2).min(MAX_BACKOFF);
        }
        backoff = MIN_BACKOFF;
    }
}

/// One message for an event. Mentions are not parsed, so item and player names cannot ping anyone.
fn message(event: &Event) -> Value {
    let content: String = format!("[{}] {}", event.kind, event.text)
        .chars()
        .take(MAX_CONTENT)
        .collect();
    json!({"content": content, "allowed_mentions": {"parse": []}})
}

async fn post(http: &Client, url: &Url, message: &Value) -> Outcome {
    let response = match http.post(url.clone()).json(message).send().await {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(error = %error.without_url(), "cannot reach Discord");
            return Outcome::Retry(None);
        }
    };
    let status = response.status();
    if status.is_success() {
        return Outcome::Delivered;
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        // Discord gives `retry_after` in seconds in the body. Without it the backoff applies.
        let retry_after = response
            .json::<Value>()
            .await
            .ok()
            .and_then(|body| body["retry_after"].as_f64())
            .filter(|seconds| seconds.is_finite())
            .map(|seconds| Duration::from_secs_f64(seconds.clamp(0.0, MAX_BACKOFF.as_secs_f64())));
        return Outcome::Retry(retry_after);
    }
    if status.is_server_error() {
        return Outcome::Retry(None);
    }
    Outcome::Rejected(status)
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, VecDeque},
        sync::Mutex,
    };

    use axum::{Json, Router, extract::State, routing::post};
    use serde_json::json;

    use super::*;
    use crate::watch::{Target, Watch};

    const NOW: i64 = 1_700_000_000;

    /// A local stand-in for Discord: answers each request with the next scripted reply and records
    /// the bodies it received.
    #[derive(Clone, Default)]
    struct Stub {
        replies: Arc<Mutex<VecDeque<(StatusCode, &'static str)>>>,
        bodies: Arc<Mutex<Vec<Value>>>,
    }

    async fn hook(State(stub): State<Stub>, Json(body): Json<Value>) -> (StatusCode, &'static str) {
        stub.bodies.lock().unwrap().push(body);
        stub.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or((StatusCode::NO_CONTENT, ""))
    }

    fn event_watch() -> Watch {
        Watch {
            id: 0,
            created: NOW,
            expires: NOW + 3600,
            repeat: true,
            target: Target::Event {
                name: "Dark Auction".into(),
                minutes_before: 5,
            },
            met: false,
            seen: Vec::new(),
            listed: BTreeMap::new(),
            pending: BTreeMap::new(),
            synced: false,
        }
    }

    #[tokio::test]
    async fn retries_a_failure_drops_a_rejected_event_and_keeps_the_order() {
        let dir = std::env::temp_dir().join(format!("skyblock-mcp-discord-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let watches = Arc::new(Watches::load(dir.clone()).unwrap());
        watches.sync_discord(true).unwrap();
        let id = watches.add(NOW, event_watch()).unwrap();
        watches
            .finish(
                Watch {
                    id,
                    ..event_watch()
                },
                &["one".into(), "two".into(), "three".into()],
                NOW,
            )
            .unwrap();

        let stub = Stub::default();
        stub.replies.lock().unwrap().extend([
            (StatusCode::INTERNAL_SERVER_ERROR, ""),
            (StatusCode::TOO_MANY_REQUESTS, r#"{"retry_after": 0.01}"#),
            (StatusCode::NO_CONTENT, ""),
            (StatusCode::BAD_REQUEST, ""),
            (StatusCode::NO_CONTENT, ""),
        ]);
        let router = Router::new()
            .route("/hook", post(hook))
            .with_state(stub.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url: Url = format!("http://{}/hook", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        tokio::spawn(axum::serve(listener, router).into_future());

        let worker = tokio::spawn(run(watches.clone(), Client::new(), url));
        tokio::time::timeout(Duration::from_secs(20), async {
            while stub.bodies.lock().unwrap().len() < 5 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the stub received five requests");
        watches.shutdown.cancel();
        worker.await.unwrap();

        let bodies = stub.bodies.lock().unwrap().clone();
        let contents: Vec<&str> = bodies
            .iter()
            .map(|body| body["content"].as_str().unwrap())
            .collect();
        assert_eq!(
            contents,
            [
                "[event] one",
                "[event] one",
                "[event] one",
                "[event] two",
                "[event] three"
            ]
        );
        assert!(
            bodies
                .iter()
                .all(|body| body["allowed_mentions"] == json!({"parse": []}))
        );

        // Delivered or rejected, so nothing waits after a restart.
        drop(watches);
        let watches = Watches::load(dir.clone()).unwrap();
        watches.shutdown.cancel();
        assert!(watches.next_for_discord().await.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn long_content_is_cut_to_discords_limit() {
        let event = Event {
            id: 1,
            time: NOW,
            watch_id: 1,
            kind: "bazaar".into(),
            text: "ы".repeat(MAX_CONTENT * 2),
        };
        let content = message(&event)["content"].as_str().unwrap().chars().count();
        assert_eq!(content, MAX_CONTENT);
    }
}
