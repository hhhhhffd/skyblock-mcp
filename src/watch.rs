//! Watches: conditions checked in the background, once a minute. Each firing becomes an event that
//! is kept in DATA_DIR and delivered over SSE or to a Discord webhook. Network failures leave a
//! watch as it was.

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs::{self, File},
    future::Future,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use axum::{
    http::{HeaderMap, StatusCode},
    response::{
        IntoResponse, Response,
        sse::{Event as SseEvent, KeepAlive, Sse},
    },
};
use futures_util::{Stream, stream};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::{
    App,
    args::AuctionArgs,
    format::num,
    inventory::{self, starred, without_stars},
    tools::{
        auctions,
        bazaar::{self, Side},
        calendar::{self, now_secs, span, utc},
        forge::{self, Process},
    },
};

pub const MAX_ACTIVE: usize = 20;
const MAX_EVENTS: usize = 200;
/// Occurrence keys remembered per watch; the oldest are forgotten first.
const MAX_SEEN: usize = 200;
/// The ended feed covers about 60 seconds and lags a few seconds. Polls every 50 seconds overlap in
/// the feed, so a sale is in two consecutive snapshots and a lot claimed between polls is not lost.
const POLL: Duration = Duration::from_secs(50);
/// How long a lot that left the auction list is looked up in the ended feed.
const PENDING_FOR: i64 = 300;
/// A calendar occurrence still counts as due this many seconds after its start. One pass over many
/// watches can take minutes, and an event must not be skipped by a slow pass; event watches are
/// checked first, so a pass rarely delays them.
const LATE: i64 = 600;
const KEEP_ALIVE: Duration = Duration::from_secs(25);
/// Watches, their ids and the events, in one file so that a change is saved as a whole.
const STATE_FILE: &str = "watch_state.json";

/// A condition to watch and what it remembers between checks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Watch {
    pub id: u64,
    /// Unix seconds the watch was created at.
    pub created: i64,
    /// Unix seconds after which the watch is dropped.
    pub expires: i64,
    /// Keeps the watch after it fires; by default it fires once.
    pub repeat: bool,
    pub target: Target,
    /// Threshold watches: whether the condition held at the last successful check.
    #[serde(default)]
    pub met: bool,
    /// Discrete watches: keys of the occurrences already reported, oldest first.
    #[serde(default)]
    pub seen: Vec<String>,
    /// Sales watches: active auctions seen unsold, auction id -> item name.
    #[serde(default)]
    pub listed: BTreeMap<String, String>,
    /// Sales watches: lots that left the auction list, waiting for the ended feed to tell whether
    /// they sold.
    #[serde(default)]
    pub pending: BTreeMap<String, Pending>,
    /// Sales watches: whether the first check ran. That check records the lots already sold
    /// without reporting them.
    #[serde(default)]
    pub synced: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    /// Fires when `amount` items can be traded at `price` or better on `side`.
    Bazaar {
        product: String,
        name: String,
        side: Side,
        price: f64,
        amount: u64,
    },
    /// Fires when a BIN listing matching `args` costs `max_price` or less.
    Auction { args: AuctionArgs, max_price: f64 },
    /// Fires `minutes_before` minutes before forge processes become ready: for each one, or once
    /// for all of them.
    Forge {
        player: String,
        profile: String,
        all: bool,
        /// Absent from watches saved before leads existed: they fire when ready.
        #[serde(default)]
        minutes_before: i64,
    },
    /// Fires `minutes_before` minutes before each occurrence of the calendar event.
    Event { name: String, minutes_before: i64 },
    /// Fires when an auction of the player sells.
    Sales { player: String, name: String },
}

impl Target {
    pub fn kind(&self) -> &'static str {
        match self {
            Target::Bazaar { .. } => "bazaar",
            Target::Auction { .. } => "auction",
            Target::Forge { .. } => "forge",
            Target::Event { .. } => "event",
            Target::Sales { .. } => "my_auctions",
        }
    }

    /// One line for `watch list`.
    pub fn describe(&self) -> String {
        match self {
            Target::Bazaar {
                name,
                side,
                price,
                amount,
                ..
            } => {
                let (verb, bound) = trade_words(*side);
                format!("bazaar {name}: {amount} item(s) {verb} at {price} {bound}")
            }
            Target::Auction { args, max_price } => {
                format!("auction {}: BIN at most {max_price}", args.query)
            }
            Target::Forge {
                all,
                minutes_before,
                ..
            } => {
                let which = if *all { "all processes" } else { "any process" };
                match minutes_before {
                    0 => format!("forge: {which} ready"),
                    _ => format!("forge: {minutes_before} min before {which} ready"),
                }
            }
            Target::Event {
                name,
                minutes_before,
            } => {
                format!("event {name}: {minutes_before} min before the start")
            }
            Target::Sales { name, .. } => format!("my_auctions of {name}: sales"),
        }
    }
}

/// The verb and the bound of a trade at a threshold price.
fn trade_words(side: Side) -> (&'static str, &'static str) {
    match side {
        Side::InstaSell => ("instasold", "or more"),
        Side::InstaBuy => ("instabought", "or less"),
    }
}

/// A lot that left the auction list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pending {
    pub item: String,
    /// Unix seconds when the lot was first missing from the list.
    pub since: i64,
}

/// An event delivered to the webhook. The `data` of an SSE message is this object as JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub id: u64,
    /// Unix seconds.
    pub time: i64,
    pub watch_id: u64,
    pub kind: String,
    pub text: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct State {
    watches: Vec<Watch>,
    next_watch_id: u64,
    events: VecDeque<Event>,
    next_event_id: u64,
    /// Discord delivery: the id of the last event delivered or rejected. `None` while Discord
    /// delivery is off.
    #[serde(default)]
    discord_delivered: Option<u64>,
}

/// The events after the Discord cursor; without a cursor, the events after the last one.
fn discord_cursor(state: &State) -> u64 {
    state.discord_delivered.unwrap_or(state.next_event_id - 1)
}

/// The watches and the events they produced, persisted in DATA_DIR. Every change is written to
/// disk before it takes effect; a change that cannot be written is undone and reported.
pub struct Watches {
    dir: PathBuf,
    state: Mutex<State>,
    /// Wakes the SSE streams when an event is added.
    notify: Arc<Notify>,
    /// Cancelled at shutdown: ends the checks and the SSE streams.
    pub shutdown: CancellationToken,
}

impl Watches {
    /// Loads the saved watches and events. A file that cannot be parsed is an error, so that it is
    /// never overwritten by an empty state.
    pub fn load(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create DATA_DIR {}", dir.display()))?;
        let saved: State = read_json(&dir.join(STATE_FILE))?;
        // Ids start at 1 (`Last-Event-ID: 0` replays everything) and never go back, even if the
        // saved counter was behind the saved records.
        let next_watch_id = saved
            .watches
            .iter()
            .map(|w| w.id + 1)
            .max()
            .unwrap_or(1)
            .max(saved.next_watch_id)
            .max(1);
        let next_event_id = saved
            .events
            .iter()
            .map(|e| e.id + 1)
            .max()
            .unwrap_or(1)
            .max(saved.next_event_id)
            .max(1);
        Ok(Self {
            dir,
            state: Mutex::new(State {
                watches: saved.watches,
                next_watch_id,
                events: saved.events,
                next_event_id,
                discord_delivered: saved.discord_delivered,
            }),
            notify: Arc::new(Notify::new()),
            shutdown: CancellationToken::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("watch state lock poisoned")
    }

    /// Applies `change` and writes the result. If that fails, the state is restored.
    fn mutate<T>(&self, change: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let mut state = self.lock();
        let saved = state.clone();
        let result = change(&mut state).and_then(|out| {
            self.persist(&state)?;
            Ok(out)
        });
        if result.is_err() {
            *state = saved;
        }
        result
    }

    fn persist(&self, state: &State) -> Result<()> {
        write_json(&self.dir.join(STATE_FILE), state)
    }

    /// The watches that have not expired at `now`.
    pub fn active(&self, now: i64) -> Vec<Watch> {
        self.lock()
            .watches
            .iter()
            .filter(|w| w.expires > now)
            .cloned()
            .collect()
    }

    /// Drops the expired watches.
    pub fn prune(&self, now: i64) -> Result<()> {
        if !self.lock().watches.iter().any(|w| w.expires <= now) {
            return Ok(());
        }
        self.mutate(|state| {
            state.watches.retain(|w| w.expires > now);
            Ok(())
        })
    }

    /// Stores a new watch under the next id and returns it.
    pub fn add(&self, now: i64, mut watch: Watch) -> Result<u64> {
        self.mutate(|state| {
            let active = state.watches.iter().filter(|w| w.expires > now).count();
            if active >= MAX_ACTIVE {
                bail!("{MAX_ACTIVE} watches are active already: cancel one first (action cancel)");
            }
            watch.id = state.next_watch_id;
            state.next_watch_id += 1;
            let id = watch.id;
            state.watches.push(watch);
            Ok(id)
        })
    }

    pub fn cancel(&self, id: u64, now: i64) -> Result<()> {
        self.mutate(|state| {
            let position = state
                .watches
                .iter()
                .position(|w| w.id == id && w.expires > now)
                .with_context(|| format!("no active watch #{id}"))?;
            state.watches.remove(position);
            Ok(())
        })
    }

    /// Stores the state a check left in `watch` and publishes what it fired. A watch that was
    /// cancelled during the check stays cancelled. A one-shot watch that fired is removed.
    pub fn finish(&self, watch: Watch, fired: &[String], now: i64) -> Result<()> {
        self.mutate(|state| {
            let Some(position) = state.watches.iter().position(|w| w.id == watch.id) else {
                return Ok(());
            };
            for text in fired {
                publish(state, now, &watch, text);
            }
            if !fired.is_empty() && !watch.repeat {
                state.watches.remove(position);
            } else {
                state.watches[position] = watch;
            }
            Ok(())
        })?;
        self.notify.notify_waiters();
        Ok(())
    }

    /// The cursor to stream from. A cursor at or past the next event id comes from before the state
    /// was reset, so it replays everything instead of waiting for ids that will not come.
    pub fn cursor(&self, after: u64) -> u64 {
        if after >= self.lock().next_event_id {
            0
        } else {
            after
        }
    }

    /// The oldest retained event with an id above `after`.
    fn event_after(&self, after: u64) -> Option<Event> {
        self.lock().events.iter().find(|e| e.id > after).cloned()
    }

    /// Turns Discord delivery on or off for the mode the server runs in. Turning it on starts after
    /// the events already saved, so that old events are not sent to a channel. Turning it off
    /// forgets the cursor, so turning it on again starts after the events saved then.
    pub fn sync_discord(&self, enabled: bool) -> Result<()> {
        self.mutate(|state| {
            state.discord_delivered = match (enabled, state.discord_delivered) {
                (true, Some(delivered)) => Some(delivered),
                (true, None) => Some(state.next_event_id - 1),
                (false, _) => None,
            };
            Ok(())
        })
    }

    /// The oldest event not delivered to Discord, waiting for one. `None` at shutdown.
    pub async fn next_for_discord(&self) -> Option<Event> {
        loop {
            // Registered before the lookup, so an event added in between wakes this wait.
            let notify = self.notify.clone();
            let added = notify.notified();
            let cursor = discord_cursor(&self.lock());
            if let Some(event) = self.event_after(cursor) {
                return Some(event);
            }
            tokio::select! {
                () = added => {}
                () = self.shutdown.cancelled() => return None,
            }
        }
    }

    /// Records that the event `id` no longer waits for Discord, and saves it.
    pub fn mark_discord_delivered(&self, id: u64) -> Result<()> {
        self.mutate(|state| {
            state.discord_delivered = Some(id);
            Ok(())
        })
    }
}

fn publish(state: &mut State, now: i64, watch: &Watch, text: &str) {
    let id = state.next_event_id;
    state.next_event_id += 1;
    state.events.push_back(Event {
        id,
        time: now,
        watch_id: watch.id,
        kind: watch.target.kind().to_string(),
        text: text.to_string(),
    });
    while state.events.len() > MAX_EVENTS {
        state.events.pop_front();
    }
}

pub(crate) fn read_json<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| {
            format!(
                "{} is corrupt, move it away to start without saved state",
                path.display()
            )
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// Writes through a temporary file, so that a crash leaves the old file or the new one.
pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let bytes =
        serde_json::to_vec(value).with_context(|| format!("cannot encode {}", path.display()))?;
    let tmp = path.with_extension("json.tmp");
    let mut file = File::create(&tmp).with_context(|| format!("cannot write {}", tmp.display()))?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .with_context(|| format!("cannot write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("cannot replace {}", path.display()))
}

/// A request result shared by the checks of one tick: the error is kept as text.
type Shared<T> = std::result::Result<Arc<T>, String>;

/// What the checks of one tick share. Each source is requested at most once per tick, and a failure
/// is shared too, so that a down endpoint is not called again for every watch.
#[derive(Default)]
pub struct Tick {
    values: Mutex<HashMap<String, Shared<Value>>>,
    listings: Mutex<Option<Shared<auctions::Bin>>>,
}

impl Tick {
    /// The value under `key`. `fetch` runs only if no check of this tick has asked for it yet.
    async fn value(
        &self,
        key: String,
        fetch: impl Future<Output = Result<Arc<Value>>>,
    ) -> Result<Arc<Value>> {
        let known = self
            .values
            .lock()
            .expect("tick lock poisoned")
            .get(&key)
            .cloned();
        if let Some(known) = known {
            return known.map_err(|error| anyhow!(error));
        }
        let result = fetch.await.map_err(|error| format!("{error:#}"));
        self.values
            .lock()
            .expect("tick lock poisoned")
            .insert(key, result.clone());
        result.map_err(|error| anyhow!(error))
    }

    /// The auction index, downloaded at most once per tick.
    async fn listings(&self, app: &Arc<App>) -> Result<Arc<auctions::Bin>> {
        let known = self.listings.lock().expect("tick lock poisoned").clone();
        if let Some(known) = known {
            return known.map_err(|error| anyhow!(error));
        }
        let result = auctions::listings(app, false)
            .await
            .map_err(|error| format!("{error:#}"));
        *self.listings.lock().expect("tick lock poisoned") = Some(result.clone());
        result.map_err(|error| anyhow!(error))
    }
}

/// What a check found: the events it fired, and a line on the current state.
pub struct Checked {
    pub fired: Vec<String>,
    pub summary: String,
}

/// Checks every active watch once a minute until shutdown. A failed check is logged and retried at
/// the next tick. Without watches nothing is requested from Hypixel.
pub async fn run(app: Arc<App>) {
    let mut ticks = tokio::time::interval(POLL);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = ticks.tick() => {}
            () = app.watches.shutdown.cancelled() => return,
        }
        check_all(&app).await;
    }
}

async fn check_all(app: &Arc<App>) {
    let tick = Tick::default();
    let now = match now_secs() {
        Ok(now) => now,
        Err(error) => {
            tracing::error!(error = format!("{error:#}"), "watches not checked");
            return;
        }
    };
    if let Err(error) = app.watches.prune(now) {
        tracing::error!(error = format!("{error:#}"), "cannot drop expired watches");
    }
    let mut watches = app.watches.active(now);
    // Event watches make no request, so they go first and no slow request delays them.
    watches.sort_by_key(|watch| !matches!(watch.target, Target::Event { .. }));
    for watch in watches {
        let now = match now_secs() {
            Ok(now) => now,
            Err(error) => {
                tracing::error!(error = format!("{error:#}"), "watches not checked");
                return;
            }
        };
        // The check works on a copy: the stored watch changes only when the check succeeds.
        let id = watch.id;
        let mut next = watch.clone();
        match check(app, &tick, &mut next, now).await {
            Ok(checked) => {
                if let Err(error) = app.watches.finish(next, &checked.fired, now) {
                    tracing::error!(watch = id, error = format!("{error:#}"), "watch not saved");
                }
            }
            Err(error) => {
                tracing::warn!(
                    watch = id,
                    error = format!("{error:#}"),
                    "watch check failed"
                );
            }
        }
    }
}

/// Checks `watch` against live data at `now`, updating its state. Requests shared with other checks
/// of the same tick go through `tick`. On error the caller keeps the state it had: a failed request
/// is neither a true nor a false condition.
pub async fn check(app: &Arc<App>, tick: &Tick, watch: &mut Watch, now: i64) -> Result<Checked> {
    let target = watch.target.clone();
    match &target {
        Target::Bazaar {
            product,
            name,
            side,
            price,
            amount,
        } => {
            let data = tick
                .value("bazaar".into(), app.hypixel.bazaar(false))
                .await?;
            check_bazaar(&data, watch, product, name, *side, *price, *amount)
        }
        Target::Auction { args, max_price } => {
            check_auction(app, tick, watch, args, *max_price, now).await
        }
        Target::Forge {
            player,
            profile,
            all,
            minutes_before,
        } => {
            let member = forge_member(app, tick, player, profile).await?;
            let processes = forge::processes(app, &member).await?;
            forge_update(watch, *all, *minutes_before * 60, &processes, now)
        }
        Target::Event {
            name,
            minutes_before,
        } => Ok(check_event(watch, name, *minutes_before, now)),
        Target::Sales { player, .. } => check_sales(app, tick, watch, player, now).await,
    }
}

/// `data` is the bazaar response of this tick.
fn check_bazaar(
    data: &Value,
    watch: &mut Watch,
    product: &str,
    name: &str,
    side: Side,
    price: f64,
    amount: u64,
) -> Result<Checked> {
    let product_data = data["products"]
        .get(product)
        .with_context(|| format!("{name} is not in the bazaar response"))?;
    let reach = bazaar::liquidity(product_data, side, price)?;
    let (verb, bound) = trade_words(side);
    let more = if reach.all_levels { "at least " } else { "" };
    let summary = format!(
        "{name}: {more}{} items can be {verb} at {price} {bound}, needs {amount}",
        reach.items
    );
    let met = reach.items >= amount;
    let fired = if met && !watch.met {
        vec![summary.clone()]
    } else {
        Vec::new()
    };
    watch.met = met;
    Ok(Checked { fired, summary })
}

async fn check_auction(
    app: &Arc<App>,
    tick: &Tick,
    watch: &mut Watch,
    args: &AuctionArgs,
    max_price: f64,
    now: i64,
) -> Result<Checked> {
    let bin = tick.listings(app).await?;
    let lowest = auctions::cheapest(&bin.listings, args, now as u64 * 1000)?;
    let summary = match lowest {
        Some(listing) => format!(
            "lowest BIN {}; fires at {max_price} or less",
            auctions::announce(listing)
        ),
        None => format!("no matching BIN; fires at {max_price} or less"),
    };
    let best = lowest.filter(|listing| listing.price <= max_price);
    let met = met_after_check(watch.met, best.is_some(), bin.complete);
    let fired = match best {
        Some(listing) if !watch.met => {
            vec![format!(
                "{}: BIN at or below {max_price}",
                auctions::announce(listing)
            )]
        }
        _ => Vec::new(),
    };
    watch.met = met;
    Ok(Checked { fired, summary })
}

/// Whether an auction watch holds after a check. A download that skipped pages cannot show that a
/// listing is gone, so an earlier match is kept.
fn met_after_check(was_met: bool, found: bool, complete: bool) -> bool {
    found || (!complete && was_met)
}

/// The member object of a profile, read again on every check so that Quick Forge changes count.
async fn forge_member(app: &App, tick: &Tick, player: &str, profile: &str) -> Result<Value> {
    let response = tick
        .value(
            format!("profiles:{player}"),
            app.hypixel.profiles(player, false),
        )
        .await?;
    response["profiles"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["profile_id"].as_str() == Some(profile))
        .map(|p| p["members"][player].clone())
        .context("the profile of this watch no longer exists")
}

/// The forge processes that are ready within `lead` seconds of `now`. Each one fires once
/// (`any`), or the whole set fires once (`all`).
fn forge_update(
    watch: &mut Watch,
    all: bool,
    lead: i64,
    processes: &[Process],
    now: i64,
) -> Result<Checked> {
    let total = processes.len();
    let ready_by = |process: &Process, time| matches!(process.ready, Ok(at) if at <= time);
    let ready_count = processes.iter().filter(|p| ready_by(p, now)).count();
    let due = |process: &Process| ready_by(process, now + lead);
    let key = |process: &Process| format!("{}/{}/{}", process.forge, process.slot, process.started);
    let summary = format!("{ready_count} of {total} forge processes ready");
    if all {
        // Without every duration it is unknown whether all are ready: skip this check.
        if let Some(reason) = processes.iter().find_map(|p| p.ready.as_ref().err()) {
            bail!("forge durations unknown, cannot tell if all are ready: {reason}");
        }
        // Fires once the whole set is ready, and only if a process is in it that no earlier firing
        // covered: processes collected since then must not make it fire again.
        let fresh = processes.iter().any(|p| !watch.seen.contains(&key(p)));
        let fired = if total > 0 && processes.iter().all(due) && fresh {
            for process in processes {
                let known = key(process);
                if !watch.seen.contains(&known) {
                    remember(&mut watch.seen, known, &HashSet::new());
                }
            }
            let last = processes.iter().filter_map(|p| p.ready.clone().ok()).max();
            vec![format!(
                "all {total} forge processes are {}",
                readiness(last.unwrap_or(now), now)
            )]
        } else {
            Vec::new()
        };
        return Ok(Checked { fired, summary });
    }
    // A process with an unknown duration is not reported; it is still open for a later check.
    let mut fired = Vec::new();
    for process in processes.iter().filter(|p| due(p)) {
        let known = key(process);
        if !watch.seen.contains(&known) {
            remember(&mut watch.seen, known, &HashSet::new());
            fired.push(format!(
                "{} in {} slot {} is {}",
                process.item,
                process.forge,
                process.slot,
                readiness(process.ready.clone().unwrap_or(now), now)
            ));
        }
    }
    Ok(Checked { fired, summary })
}

/// `ready`, or how long until a process due at `at` is, with minutes rounded up so that a check
/// just inside a lead of 5 minutes says 5.
fn readiness(at: i64, now: i64) -> String {
    if at <= now {
        return "ready".to_string();
    }
    let minutes = (at - now + 59) / 60;
    format!("ready in {} ({})", span(minutes * 60), utc(at))
}

/// Fires for the next occurrence starting between `LATE` seconds ago and `minutes_before` from now.
/// An occurrence that started before the watch was created is not news and never fires. At most one occurrence fires per check, so a long lead does not announce many at once.
fn check_event(watch: &mut Watch, name: &str, minutes_before: i64, now: i64) -> Checked {
    let before = minutes_before * 60;
    let mut fired = Vec::new();
    let mut from = now - LATE;
    // Each call returns the first occurrence that has not ended by `from`, so later ones follow.
    while let Some(occurrence) = calendar::next_occurrence(name, from) {
        if occurrence.start > now + before {
            break;
        }
        if occurrence.start > now - LATE && occurrence.start >= watch.created {
            let key = occurrence.start.to_string();
            if !watch.seen.contains(&key) {
                remember(&mut watch.seen, key, &HashSet::new());
                fired.push(if occurrence.start > now {
                    format!(
                        "{name} starts in {} ({})",
                        span(occurrence.start - now),
                        utc(occurrence.start)
                    )
                } else {
                    format!("{name} started at {}", utc(occurrence.start))
                });
                break;
            }
        }
        from = occurrence.end.max(occurrence.start + 1);
    }
    let summary = match calendar::next_occurrence(name, now) {
        Some(next) if next.start > now => format!(
            "next starts {} (in {})",
            utc(next.start),
            span(next.start - now)
        ),
        Some(next) => format!("running, started {}", utc(next.start)),
        None => format!("{name} is not in the calendar"),
    };
    Checked { fired, summary }
}

async fn check_sales(
    app: &App,
    tick: &Tick,
    watch: &mut Watch,
    player: &str,
    now: i64,
) -> Result<Checked> {
    let response = tick
        .value(format!("player:{player}"), async {
            app.hypixel.player_auctions(player).await.map(Arc::new)
        })
        .await?;
    let auctions = response["auctions"]
        .as_array()
        .context("auction response has no auctions")?;
    // The ended feed is needed only when a lot left the list or is still waiting for it.
    let left = !watch.pending.is_empty()
        || watch
            .listed
            .keys()
            .any(|uuid| !auctions.iter().any(|a| a["uuid"].as_str() == Some(uuid)));
    let ended = if left {
        let response = tick
            .value("ended".into(), async {
                app.hypixel.ended_auctions().await.map(Arc::new)
            })
            .await?;
        response["auctions"]
            .as_array()
            .cloned()
            .context("ended auctions have no list")?
    } else {
        Vec::new()
    };
    let fired = apply_sales(watch, auctions, &ended, now)?;
    Ok(Checked {
        fired,
        summary: format!("{} active auctions watched", watch.listed.len()),
    })
}

/// Updates a sales watch from the player's auctions and, when lots left the list, the ended feed.
/// Returns the sales to report.
fn apply_sales(
    watch: &mut Watch,
    auctions: &[Value],
    ended: &[Value],
    now: i64,
) -> Result<Vec<String>> {
    let initial = !watch.synced;
    let now_ms = now * 1000;
    let mut fired = Vec::new();
    let mut listed = BTreeMap::new();
    let present = auctions
        .iter()
        .map(|auction| {
            Ok(auction["uuid"]
                .as_str()
                .context("auction without uuid")?
                .to_string())
        })
        .collect::<Result<HashSet<String>>>()?;
    for auction in auctions {
        let uuid = auction["uuid"].as_str().context("auction without uuid")?;
        let item = lot_name(auction);
        let item = item.as_str();
        let price = auction["highest_bid_amount"].as_f64().unwrap_or(0.0);
        let ended = auction["end"].as_i64().context("auction without end")? <= now_ms;
        let has_bids = auction["bids"]
            .as_array()
            .is_some_and(|bids| !bids.is_empty());
        if (auction["bin"] == true && price > 0.0) || (ended && has_bids) {
            record_sale(watch, uuid, item, price, initial, &present, &mut fired);
        } else if !ended {
            listed.insert(uuid.to_string(), item.to_string());
        }
    }
    // A lot that left the list was claimed or ended: it waits for the ended feed.
    for (uuid, item) in &watch.listed {
        if !present.contains(uuid) {
            watch
                .pending
                .entry(uuid.clone())
                .or_insert_with(|| Pending {
                    item: item.clone(),
                    since: now,
                });
        }
    }
    let sold: Vec<(String, Pending, f64)> = watch
        .pending
        .iter()
        .filter_map(|(uuid, lot)| {
            let entry = ended
                .iter()
                .find(|entry| entry["auction_id"].as_str() == Some(uuid.as_str()))?;
            Some((uuid.clone(), lot.clone(), entry["price"].as_f64()?))
        })
        .collect();
    for (uuid, lot, price) in sold {
        watch.pending.remove(&uuid);
        record_sale(watch, &uuid, &lot.item, price, false, &present, &mut fired);
    }
    // A lot the feed never shows within PENDING_FOR expired or was claimed without a sale.
    watch
        .pending
        .retain(|uuid, lot| !present.contains(uuid) && now - lot.since < PENDING_FOR);
    watch.listed = listed;
    watch.synced = true;
    Ok(fired)
}

/// The item of a player's auction, with its stars written as everywhere else.
fn lot_name(auction: &Value) -> String {
    let name = auction["item_name"].as_str().unwrap_or("item");
    // The name alone still tells the lot apart when its item data cannot be read.
    let item = match inventory::decode_container(&auction["item_bytes"]) {
        Ok(items) => items.and_then(|items| items.into_iter().next()),
        Err(error) => {
            tracing::warn!(error = format!("{error:#}"), "auction item data not read");
            None
        }
    };
    match item {
        Some(item) if item.stars > 0 => starred(&without_stars(name), item.stars),
        _ => name.to_string(),
    }
}

/// Records a sale once. Before the first check (`initial`) it is recorded silently.
fn record_sale(
    watch: &mut Watch,
    auction: &str,
    item: &str,
    price: f64,
    initial: bool,
    present: &HashSet<String>,
    fired: &mut Vec<String>,
) {
    if watch.seen.iter().any(|seen| seen == auction) {
        return;
    }
    remember(&mut watch.seen, auction.to_string(), present);
    if !initial {
        fired.push(format!("{item} sold for {} coins", num(price)));
    }
}

/// Remembers a reported key. Beyond `MAX_SEEN` the oldest keys are forgotten, except those in
/// `pinned`: a key still in the current data would otherwise be reported again.
fn remember(seen: &mut Vec<String>, key: String, pinned: &HashSet<String>) {
    seen.push(key);
    let mut excess = seen.len().saturating_sub(MAX_SEEN);
    seen.retain(|key| {
        if excess > 0 && !pinned.contains(key) {
            excess -= 1;
            false
        } else {
            true
        }
    });
}

/// `?after=N`: the events to replay when no `Last-Event-ID` header is sent.
#[derive(Debug, Deserialize)]
pub struct Replay {
    pub after: Option<u64>,
}

/// `GET /<WEBHOOK_SECRET_PATH>/webhook`. Replays the retained events after `Last-Event-ID` (or
/// `after`, or all of them), then streams new ones until shutdown.
pub fn webhook(watches: Arc<Watches>, headers: &HeaderMap, replay: Replay) -> Response {
    let after = match headers.get("last-event-id") {
        Some(value) => match value
            .to_str()
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
        {
            Some(id) => id,
            None => {
                return (StatusCode::BAD_REQUEST, "Last-Event-ID must be an event id")
                    .into_response();
            }
        },
        None => replay.after.unwrap_or(0),
    };
    let after = watches.cursor(after);
    Sse::new(feed(watches, after))
        .keep_alive(KeepAlive::new().interval(KEEP_ALIVE))
        .into_response()
}

/// The events with ids above a cursor, in order. The cursor only moves forward, so each event is
/// sent once, whether it was retained before the connection or added during it.
fn feed(watches: Arc<Watches>, after: u64) -> impl Stream<Item = Result<SseEvent, axum::Error>> {
    stream::unfold((watches, after), |(watches, cursor)| async move {
        let event = next_event(&watches, cursor).await?;
        let item = SseEvent::default()
            .id(event.id.to_string())
            .json_data(&event);
        Some((item, (watches, event.id)))
    })
}

/// Waits for the first event after `cursor`. `None` at shutdown.
async fn next_event(watches: &Watches, cursor: u64) -> Option<Event> {
    loop {
        // Registered before the lookup, so an event added in between wakes this wait.
        let notify = watches.notify.clone();
        let added = notify.notified();
        if let Some(event) = watches.event_after(cursor) {
            return Some(event);
        }
        tokio::select! {
            () = added => {}
            () = watches.shutdown.cancelled() => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_700_000_000;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("skyblock-mcp-watch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn event_watch(repeat: bool) -> Watch {
        Watch {
            id: 0,
            created: 0,
            expires: NOW + 3600,
            repeat,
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

    fn process(slot: i64, started: i64, ready: Result<i64, String>) -> Process {
        Process {
            forge: "forge_1".into(),
            slot,
            item: "Glacite Amalgamation".into(),
            started,
            ready,
        }
    }

    /// `end` in Unix seconds, as the other fields of the watches are.
    fn auction(uuid: &str, bin: bool, price: f64, end: i64, bids: usize) -> Value {
        json!({
            "uuid": uuid,
            "item_name": "Thing",
            "bin": bin,
            "highest_bid_amount": price,
            "end": end * 1000,
            "bids": vec![json!({}); bids],
        })
    }

    #[test]
    fn hourly_event_fires_before_each_start_once() {
        let mut watch = event_watch(true);
        let start = calendar::next_occurrence("Dark Auction", NOW)
            .unwrap()
            .start;
        assert!(
            check_event(&mut watch, "Dark Auction", 5, start - 600)
                .fired
                .is_empty()
        );
        let first = check_event(&mut watch, "Dark Auction", 5, start - 300);
        assert_eq!(first.fired.len(), 1, "{}", first.fired.join(";"));
        assert!(
            check_event(&mut watch, "Dark Auction", 5, start - 240)
                .fired
                .is_empty()
        );
        // The next occurrence is an hour later, and fires for its own start.
        let next = check_event(&mut watch, "Dark Auction", 5, start + 3600 - 300);
        assert_eq!(next.fired.len(), 1);
    }

    #[test]
    fn late_check_still_reports_a_just_started_event_once() {
        let mut watch = event_watch(false);
        let start = calendar::next_occurrence("Dark Auction", NOW)
            .unwrap()
            .start;
        let late = check_event(&mut watch, "Dark Auction", 0, start + 30);
        assert_eq!(
            late.fired,
            vec![format!("Dark Auction started at {}", utc(start))]
        );
        assert!(
            check_event(&mut watch, "Dark Auction", 0, start + 60)
                .fired
                .is_empty()
        );
    }

    #[test]
    fn an_event_that_started_before_the_watch_does_not_fire() {
        let start = calendar::next_occurrence("Dark Auction", NOW)
            .unwrap()
            .start;
        let mut watch = event_watch(false);
        watch.created = start + 60;
        assert!(
            check_event(&mut watch, "Dark Auction", 0, start + 90)
                .fired
                .is_empty()
        );
        let next = check_event(&mut watch, "Dark Auction", 0, start + 3600);
        assert_eq!(next.fired.len(), 1);
    }

    #[test]
    fn a_long_lead_announces_one_occurrence_per_check() {
        let mut watch = event_watch(true);
        let start = calendar::next_occurrence("Dark Auction", NOW)
            .unwrap()
            .start;
        let first = check_event(&mut watch, "Dark Auction", 1440, start - 60);
        assert_eq!(first.fired.len(), 1, "{:?}", first.fired);
        assert!(first.fired[0].starts_with("Dark Auction starts in"));
        // The next occurrence is announced by the next check, not by this one.
        let second = check_event(&mut watch, "Dark Auction", 1440, start - 60 + 3600);
        assert_eq!(second.fired.len(), 1);
        assert_eq!(watch.seen.len(), 2);
    }

    #[test]
    fn yearly_event_repeats_in_the_next_year() {
        let mut watch = event_watch(true);
        let first = calendar::next_occurrence("Spooky Festival", NOW).unwrap();
        let second = calendar::next_occurrence("Spooky Festival", first.end).unwrap();
        assert!(second.start > first.end);
        let one = check_event(&mut watch, "Spooky Festival", 1, first.start - 60);
        assert_eq!(one.fired.len(), 1);
        let two = check_event(&mut watch, "Spooky Festival", 1, second.start - 60);
        assert_eq!(two.fired.len(), 1, "{:?}", watch.seen);
    }

    #[test]
    fn any_forge_process_fires_once_when_ready() {
        let mut watch = event_watch(true);
        let processes = [process(1, 0, Ok(100)), process(2, 50, Ok(300))];
        let first = forge_update(&mut watch, false, 0, &processes, 200).unwrap();
        assert_eq!(first.fired.len(), 1);
        assert_eq!(first.summary, "1 of 2 forge processes ready");
        assert!(
            forge_update(&mut watch, false, 0, &processes, 250)
                .unwrap()
                .fired
                .is_empty()
        );
        let later = [process(1, 0, Ok(100)), process(2, 50, Ok(300))];
        assert_eq!(
            forge_update(&mut watch, false, 0, &later, 400)
                .unwrap()
                .fired
                .len(),
            1
        );
    }

    #[test]
    fn a_forge_lead_announces_a_process_once_before_it_is_ready() {
        let mut watch = event_watch(true);
        let processes = [process(1, 0, Ok(1000))];
        let early = forge_update(&mut watch, false, 300, &processes, 699).unwrap();
        assert!(early.fired.is_empty());
        let first = forge_update(&mut watch, false, 300, &processes, 710).unwrap();
        assert!(
            first.fired[0].contains("slot 1 is ready in 5m ("),
            "{:?}",
            first.fired
        );
        assert_eq!(first.summary, "0 of 1 forge processes ready");
        let ready = forge_update(&mut watch, false, 300, &processes, 1000).unwrap();
        assert!(ready.fired.is_empty());

        // For the whole set the lead counts from the last process.
        let mut watch = event_watch(true);
        let processes = [process(1, 0, Ok(100)), process(2, 50, Ok(1000))];
        let early = forge_update(&mut watch, true, 300, &processes, 699).unwrap();
        assert!(early.fired.is_empty());
        let fired = forge_update(&mut watch, true, 300, &processes, 700).unwrap();
        assert!(
            fired.fired[0].starts_with("all 2 forge processes are ready in 5m ("),
            "{:?}",
            fired.fired
        );
    }

    #[test]
    fn a_saved_forge_watch_without_a_lead_fires_when_ready() {
        let saved = r#"{"kind":"forge","player":"p","profile":"q","all":false}"#;
        assert!(matches!(
            serde_json::from_str::<Target>(saved).unwrap(),
            Target::Forge {
                minutes_before: 0,
                ..
            }
        ));
    }

    #[test]
    fn all_forge_does_not_fire_again_as_processes_are_collected() {
        let mut watch = event_watch(true);
        let ready = [process(1, 0, Ok(100)), process(2, 50, Ok(150))];
        assert_eq!(
            forge_update(&mut watch, true, 0, &ready, 200)
                .unwrap()
                .fired
                .len(),
            1
        );
        // The first process is collected: the rest is ready, but nothing new became ready.
        let rest = [process(2, 50, Ok(150))];
        assert!(
            forge_update(&mut watch, true, 0, &rest, 300)
                .unwrap()
                .fired
                .is_empty()
        );
        // A new process that becomes ready is a new set and fires.
        let newer = [process(2, 50, Ok(150)), process(3, 250, Ok(260))];
        assert_eq!(
            forge_update(&mut watch, true, 0, &newer, 300)
                .unwrap()
                .fired
                .len(),
            1
        );
    }

    #[test]
    fn all_forge_processes_fire_once_and_unknown_durations_skip_the_check() {
        let mut watch = event_watch(true);
        let ready = [process(1, 0, Ok(100)), process(2, 50, Ok(150))];
        assert_eq!(
            forge_update(&mut watch, true, 0, &ready, 200)
                .unwrap()
                .fired
                .len(),
            1
        );
        assert!(
            forge_update(&mut watch, true, 0, &ready, 210)
                .unwrap()
                .fired
                .is_empty()
        );
        let unknown = [process(1, 0, Ok(100)), process(2, 50, Err("no NEU".into()))];
        assert!(forge_update(&mut watch, true, 0, &unknown, 300).is_err());
    }

    #[test]
    fn lots_sold_before_the_first_check_are_not_reported() {
        let mut watch = event_watch(false);
        watch.target = Target::Sales {
            player: "p".into(),
            name: "Notch".into(),
        };
        let first = [
            auction("active", true, 0.0, NOW + 900, 0),
            auction("sold", true, 100.0, NOW + 900, 0),
        ];
        assert!(
            apply_sales(&mut watch, &first, &[], NOW)
                .unwrap()
                .is_empty()
        );
        assert!(watch.synced);
        assert_eq!(watch.listed.len(), 1);
        assert!(watch.seen.contains(&"sold".to_string()));

        // The active lot sells: reported once, even while it is still listed as sold.
        let sold = [auction("active", true, 500.0, NOW + 900, 0)];
        let fired = apply_sales(&mut watch, &sold, &[], NOW).unwrap();
        assert_eq!(fired.len(), 1, "{fired:?}");
        assert!(apply_sales(&mut watch, &sold, &[], NOW).unwrap().is_empty());
    }

    #[test]
    fn a_claimed_auction_is_checked_against_the_ended_feed() {
        let mut watch = event_watch(false);
        watch.synced = true;
        watch.listed.insert("claimed".into(), "Thing".into());
        watch.listed.insert("expired".into(), "Other".into());
        let ended = [json!({"auction_id": "claimed", "price": 900.0})];
        let fired = apply_sales(&mut watch, &[], &ended, NOW).unwrap();
        assert_eq!(fired.len(), 1, "{fired:?}");
        assert!(fired[0].starts_with("Thing sold for"));
        assert!(watch.listed.is_empty());
        assert_eq!(watch.pending.keys().collect::<Vec<_>>(), ["expired"]);
        assert!(
            apply_sales(&mut watch, &[], &ended, NOW)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_vanished_lot_waits_for_the_ended_feed_for_several_polls() {
        let mut watch = event_watch(false);
        watch.synced = true;
        watch.listed.insert("late".into(), "Thing".into());
        // Not in the feed yet, as the feed lags: no sale and no loss.
        assert!(apply_sales(&mut watch, &[], &[], NOW).unwrap().is_empty());
        assert!(watch.pending.contains_key("late"));
        let ended = [json!({"auction_id": "late", "price": 900.0})];
        let fired = apply_sales(&mut watch, &[], &ended, NOW + 100).unwrap();
        assert_eq!(fired.len(), 1, "{fired:?}");
        assert!(watch.pending.is_empty());
        assert!(
            apply_sales(&mut watch, &[], &ended, NOW + 150)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_pending_lot_is_dropped_after_the_wait() {
        let mut watch = event_watch(false);
        watch.synced = true;
        watch.listed.insert("gone".into(), "Thing".into());
        apply_sales(&mut watch, &[], &[], NOW).unwrap();
        apply_sales(&mut watch, &[], &[], NOW + PENDING_FOR - 1).unwrap();
        assert_eq!(watch.pending.len(), 1);
        assert!(
            apply_sales(&mut watch, &[], &[], NOW + PENDING_FOR)
                .unwrap()
                .is_empty()
        );
        assert!(watch.pending.is_empty());
    }

    #[test]
    fn sold_lots_still_listed_are_not_reported_again_when_old_ones_are_forgotten() {
        let mut watch = event_watch(false);
        watch.synced = true;
        let sold: Vec<Value> = (0..MAX_SEEN + 50)
            .map(|n| auction(&format!("lot{n}"), true, 100.0, NOW + 900, 0))
            .collect();
        assert_eq!(
            apply_sales(&mut watch, &sold, &[], NOW).unwrap().len(),
            MAX_SEEN + 50
        );
        assert!(apply_sales(&mut watch, &sold, &[], NOW).unwrap().is_empty());
        assert_eq!(watch.seen.len(), MAX_SEEN + 50);
    }

    #[test]
    fn ended_auction_with_bids_counts_as_a_sale() {
        let mut watch = event_watch(false);
        watch.synced = true;
        let ended_with_bid = [auction("bid", false, 700.0, NOW - 10_000, 2)];
        assert_eq!(
            apply_sales(&mut watch, &ended_with_bid, &[], NOW)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn saved_watches_keep_ids_and_events_across_a_restart() {
        let dir = scratch_dir("restart");
        let hub = Watches::load(dir.clone()).unwrap();
        let id = hub.add(NOW, event_watch(true)).unwrap();
        assert_eq!(id, 1);
        hub.finish(event_watch_with(id, true), &["first".into()], NOW)
            .unwrap();
        drop(hub);

        let hub = Watches::load(dir.clone()).unwrap();
        assert_eq!(hub.active(NOW).len(), 1);
        let event = hub.event_after(0).unwrap();
        assert_eq!(
            (event.id, event.watch_id, event.text.as_str()),
            (1, 1, "first")
        );
        assert_eq!(hub.add(NOW, event_watch(false)).unwrap(), 2);
        hub.finish(event_watch_with(2, false), &["second".into()], NOW)
            .unwrap();
        assert_eq!(hub.event_after(1).unwrap().id, 2);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_fired_one_shot_and_its_event_are_saved_together() {
        let dir = scratch_dir("one-shot");
        let hub = Watches::load(dir.clone()).unwrap();
        let id = hub.add(NOW, event_watch(false)).unwrap();
        hub.finish(event_watch_with(id, false), &["once".into()], NOW)
            .unwrap();
        drop(hub);

        let hub = Watches::load(dir.clone()).unwrap();
        assert!(hub.active(NOW).is_empty());
        assert_eq!(hub.event_after(0).unwrap().text, "once");
        let _ = fs::remove_dir_all(dir);
    }

    fn event_watch_with(id: u64, repeat: bool) -> Watch {
        Watch {
            id,
            ..event_watch(repeat)
        }
    }

    #[test]
    fn corrupt_state_is_an_error_naming_the_file() {
        let dir = scratch_dir("corrupt");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(STATE_FILE), b"{not json").unwrap();
        let error = Watches::load(dir.clone())
            .err()
            .expect("corrupt file must fail");
        assert!(format!("{error:#}").contains(STATE_FILE));
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_failed_request_is_not_repeated_within_a_tick() {
        let tick = Tick::default();
        let calls = std::cell::Cell::new(0);
        let first = tick
            .value("bazaar".into(), async {
                calls.set(calls.get() + 1);
                bail!("bazaar is down")
            })
            .await;
        let second = tick
            .value("bazaar".into(), async {
                calls.set(calls.get() + 1);
                Ok(Arc::new(json!({})))
            })
            .await;
        assert!(first.is_err() && second.is_err());
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn a_skipped_page_does_not_clear_a_met_auction_watch() {
        assert!(met_after_check(true, false, false));
        assert!(!met_after_check(true, false, true));
        assert!(met_after_check(false, true, false));
        assert!(!met_after_check(false, false, false));
    }

    #[test]
    fn at_most_twenty_active_watches() {
        let dir = scratch_dir("limit");
        let hub = Watches::load(dir.clone()).unwrap();
        for _ in 0..MAX_ACTIVE {
            hub.add(NOW, event_watch(true)).unwrap();
        }
        assert!(hub.add(NOW, event_watch(true)).is_err());
        assert_eq!(hub.active(NOW).len(), MAX_ACTIVE);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn keeps_only_the_last_events() {
        let dir = scratch_dir("events");
        let hub = Watches::load(dir.clone()).unwrap();
        let id = hub.add(NOW, event_watch(true)).unwrap();
        for n in 0..MAX_EVENTS + 5 {
            hub.finish(event_watch_with(id, true), &[format!("e{n}")], NOW)
                .unwrap();
        }
        assert_eq!(hub.event_after(0).unwrap().id, 6);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_cursor_from_before_a_reset_replays_from_the_start() {
        let dir = scratch_dir("cursor");
        let hub = Watches::load(dir.clone()).unwrap();
        let id = hub.add(NOW, event_watch(true)).unwrap();
        hub.finish(event_watch_with(id, true), &["a".into()], NOW)
            .unwrap();
        assert_eq!(hub.cursor(0), 0);
        assert_eq!(hub.cursor(1), 1);
        assert_eq!(hub.cursor(2), 0);
        assert_eq!(hub.cursor(500), 0);
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn waits_for_events_after_the_cursor_and_stops_at_shutdown() {
        let dir = scratch_dir("feed");
        let hub = Arc::new(Watches::load(dir.clone()).unwrap());
        let id = hub.add(NOW, event_watch(true)).unwrap();
        hub.finish(event_watch_with(id, true), &["a".into(), "b".into()], NOW)
            .unwrap();
        assert_eq!(next_event(&hub, 0).await.unwrap().text, "a");
        assert_eq!(next_event(&hub, 1).await.unwrap().text, "b");

        let writer = hub.clone();
        let later = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            writer
                .finish(event_watch_with(id, true), &["c".into()], NOW)
                .unwrap();
        });
        assert_eq!(next_event(&hub, 2).await.unwrap().text, "c");
        later.await.unwrap();

        hub.shutdown.cancel();
        assert!(next_event(&hub, 3).await.is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn discord_starts_after_the_saved_events_and_keeps_its_place_across_a_restart() {
        let dir = scratch_dir("discord");
        let hub = Watches::load(dir.clone()).unwrap();
        let id = hub.add(NOW, event_watch(true)).unwrap();
        hub.finish(event_watch_with(id, true), &["old".into()], NOW)
            .unwrap();
        hub.sync_discord(true).unwrap();
        hub.finish(event_watch_with(id, true), &["new".into()], NOW)
            .unwrap();
        assert_eq!(hub.next_for_discord().await.unwrap().text, "new");
        hub.mark_discord_delivered(2).unwrap();
        drop(hub);

        let hub = Watches::load(dir.clone()).unwrap();
        hub.shutdown.cancel();
        assert!(hub.next_for_discord().await.is_none());
        hub.sync_discord(true).unwrap();
        assert_eq!(hub.lock().discord_delivered, Some(2));
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn an_undelivered_event_survives_a_restart() {
        let dir = scratch_dir("discord-pending");
        let hub = Watches::load(dir.clone()).unwrap();
        hub.sync_discord(true).unwrap();
        let id = hub.add(NOW, event_watch(true)).unwrap();
        hub.finish(event_watch_with(id, true), &["pending".into()], NOW)
            .unwrap();
        drop(hub);

        let hub = Watches::load(dir.clone()).unwrap();
        assert_eq!(hub.next_for_discord().await.unwrap().text, "pending");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_state_file_without_discord_progress_loads() {
        let dir = scratch_dir("discord-legacy");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(STATE_FILE),
            br#"{"watches":[],"next_watch_id":1,"events":[],"next_event_id":1}"#,
        )
        .unwrap();
        let hub = Watches::load(dir.clone()).unwrap();
        assert_eq!(hub.lock().discord_delivered, None);
        let _ = fs::remove_dir_all(dir);
    }
}
