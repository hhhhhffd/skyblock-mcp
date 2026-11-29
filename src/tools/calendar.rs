//! SkyBlock calendar: the current date and recurring events, computed from the clock. The mayor
//! comes from the election API.

use std::{
    fmt,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use serde_json::Value;

use crate::{
    App,
    args::{CalendarArgs, limit},
    format::{finish, squash},
    tools::overview::date,
};

/// Unix time of SkyBlock Year 1, Early Spring 1 00:00.
const EPOCH: i64 = 1_560_275_700;
/// Real seconds per SkyBlock day.
const DAY_SECS: i64 = 1200;
const DAYS_PER_MONTH: i64 = 31;
const DAYS_PER_YEAR: i64 = 12 * DAYS_PER_MONTH;
const MONTHS: [&str; 12] = [
    "Early Spring",
    "Spring",
    "Late Spring",
    "Early Summer",
    "Summer",
    "Late Summer",
    "Early Autumn",
    "Autumn",
    "Late Autumn",
    "Early Winter",
    "Winter",
    "Late Winter",
];

/// A SkyBlock calendar date. `month` indexes `MONTHS`; `day` is 1-based.
pub struct SkyDate {
    year: i64,
    month: usize,
    day: i64,
}

impl SkyDate {
    fn of(unix: i64) -> Self {
        let days = (unix - EPOCH).div_euclid(DAY_SECS);
        let day_of_year = days.rem_euclid(DAYS_PER_YEAR);
        Self {
            year: days.div_euclid(DAYS_PER_YEAR) + 1,
            month: (day_of_year / DAYS_PER_MONTH) as usize,
            day: day_of_year % DAYS_PER_MONTH + 1,
        }
    }
}

impl fmt::Display for SkyDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}, Year {}", MONTHS[self.month], self.day, self.year)
    }
}

/// Day index within a SkyBlock year, 0 for Early Spring 1.
const fn day_of(month: i64, day: i64) -> i64 {
    month * DAYS_PER_MONTH + day - 1
}

/// Days from `first` to `last` inclusive, as a `[start, end)` range of day indices. Months are
/// 0-based here: 0 is Early Spring, 11 is Late Winter.
const fn window(first: (i64, i64), last: (i64, i64)) -> (i64, i64) {
    (day_of(first.0, first.1), day_of(last.0, last.1) + 1)
}

enum Schedule {
    /// Starts `minute` past every real hour and lasts `minutes` (0 for a point in time).
    Hourly { minute: i64, minutes: i64 },
    /// Day-index windows repeating every SkyBlock year.
    Yearly(&'static [(i64, i64)]),
}

struct Event {
    name: &'static str,
    schedule: Schedule,
}

/// An occurrence of an event, as Unix seconds `[start, end)`.
#[derive(Debug, PartialEq)]
pub struct Occurrence {
    pub name: &'static str,
    pub start: i64,
    pub end: i64,
}

const EVENTS: &[Event] = &[
    Event {
        name: "Dark Auction",
        schedule: Schedule::Hourly {
            minute: 55,
            minutes: 0,
        },
    },
    Event {
        name: "Jacob's Farming Contest",
        schedule: Schedule::Hourly {
            minute: 15,
            minutes: 20,
        },
    },
    Event {
        name: "Spooky Festival",
        schedule: Schedule::Yearly(&[window((7, 29), (7, 31))]),
    },
    Event {
        name: "Season of Jerry",
        schedule: Schedule::Yearly(&[window((11, 24), (11, 26))]),
    },
    Event {
        name: "Jerry's Workshop",
        schedule: Schedule::Yearly(&[window((11, 1), (11, 31))]),
    },
    Event {
        name: "New Year Celebration",
        schedule: Schedule::Yearly(&[window((11, 29), (11, 31))]),
    },
    Event {
        name: "Traveling Zoo",
        schedule: Schedule::Yearly(&[window((3, 1), (3, 3)), window((9, 1), (9, 3))]),
    },
    Event {
        name: "Hoppity's Hunt",
        schedule: Schedule::Yearly(&[window((0, 1), (2, 31))]),
    },
    Event {
        name: "Election booth opens",
        schedule: Schedule::Yearly(&[window((5, 27), (5, 27))]),
    },
    Event {
        name: "Election closes",
        schedule: Schedule::Yearly(&[window((2, 27), (2, 27))]),
    },
];

/// Unix time at the start of day `day` of SkyBlock year `year`.
fn at(year: i64, day: i64) -> i64 {
    EPOCH + ((year - 1) * DAYS_PER_YEAR + day) * DAY_SECS
}

/// Occurrences that have not ended by `now`, sorted by start. An hourly event gives only its
/// current or next occurrence.
fn upcoming(event: &Event, now: i64) -> Vec<Occurrence> {
    match event.schedule {
        Schedule::Hourly { minute, minutes } => {
            let hour = now - now.rem_euclid(3600);
            (-1..=1)
                .map(|hours| {
                    let start = hour + hours * 3600 + minute * 60;
                    Occurrence {
                        name: event.name,
                        start,
                        end: start + minutes * 60,
                    }
                })
                .find(|occurrence| occurrence.end > now)
                .into_iter()
                .collect()
        }
        Schedule::Yearly(windows) => {
            let year = SkyDate::of(now).year;
            let mut found: Vec<Occurrence> = (year..=year + 1)
                .flat_map(|y| windows.iter().map(move |&(first, after)| (y, first, after)))
                .map(|(y, first, after)| Occurrence {
                    name: event.name,
                    start: at(y, first),
                    end: at(y, after),
                })
                .filter(|occurrence| occurrence.end > now)
                .collect();
            found.sort_by_key(|occurrence| occurrence.start);
            found
        }
    }
}

/// The current or next occurrence of the event called `name` (case and spacing ignored), or
/// `None` for an unknown event. Occurrences that start after `now` come back when the current one
/// has ended; an occurrence that started before `now` and has not ended is still returned.
pub fn next_occurrence(name: &str, now: i64) -> Option<Occurrence> {
    let wanted = squash(name);
    let event = EVENTS.iter().find(|event| squash(event.name) == wanted)?;
    upcoming(event, now).into_iter().next()
}

/// Whether the event starts every hour.
pub fn is_hourly(name: &str) -> bool {
    EVENTS
        .iter()
        .any(|event| event.name == name && matches!(event.schedule, Schedule::Hourly { .. }))
}

pub fn event_names() -> impl Iterator<Item = &'static str> {
    EVENTS.iter().map(|event| event.name)
}

pub async fn run(app: &App, args: &CalendarArgs) -> Result<String> {
    let now = now_secs()?;
    let mut occurrences: Vec<Occurrence> = EVENTS
        .iter()
        .flat_map(|event| upcoming(event, now))
        .collect();
    occurrences.sort_by_key(|occurrence| occurrence.start);

    let mut lines = vec![format!("Now {}, {}", SkyDate::of(now), utc(now))];
    match app.hypixel.election(args.force).await {
        Ok(election) => lines.extend(mayor_lines(&election)),
        Err(error) => lines.push(format!("Mayor unavailable: {error:#}")),
    }
    lines.push("Events:".to_string());
    let shown = limit(args.limit, 10);
    lines.extend(
        occurrences
            .iter()
            .take(shown)
            .map(|occurrence| event_line(occurrence, now)),
    );
    lines.push(
        "Jacob's Farming Contest crops are not in the API, so they are not shown.".to_string(),
    );
    Ok(finish(lines))
}

pub fn now_secs() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before 1970")?;
    i64::try_from(elapsed.as_secs()).context("system clock is out of range")
}

/// Mayor, minister and the current election's candidates, from the election API response.
fn mayor_lines(election: &Value) -> Vec<String> {
    let mayor = &election["mayor"];
    let perks = names(&mayor["perks"]).join(", ");
    let minister = &mayor["minister"];
    let candidates: Vec<String> = election["current"]["candidates"]
        .as_array()
        .into_iter()
        .flatten()
        .map(candidate)
        .collect();
    vec![
        format!(
            "Mayor {} ({}), perks: {perks}",
            text(&mayor["name"]),
            text(&mayor["key"])
        ),
        format!(
            "Minister {} ({}), perk: {}",
            text(&minister["name"]),
            text(&minister["key"]),
            text(&minister["perk"]["name"])
        ),
        format!(
            "Election {}: {}",
            text(&election["current"]["year"]),
            if candidates.is_empty() {
                "no candidates".to_string()
            } else {
                candidates.join(", ")
            }
        ),
    ]
}

fn candidate(candidate: &Value) -> String {
    let votes = match candidate["votes"].as_u64() {
        Some(votes) => format!(", {votes} votes"),
        None => String::new(),
    };
    format!(
        "{} ({}{votes})",
        text(&candidate["name"]),
        text(&candidate["key"])
    )
}

fn names(list: &Value) -> Vec<&str> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["name"].as_str())
        .collect()
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => "unknown".to_string(),
    }
}

fn event_line(occurrence: &Occurrence, now: i64) -> String {
    let when = if occurrence.start <= now {
        format!("ongoing, {} left", span(occurrence.end - now))
    } else {
        format!("in {}", span(occurrence.start - now))
    };
    format!(
        "- {}: {} ({}), {when}",
        occurrence.name,
        utc(occurrence.start),
        SkyDate::of(occurrence.start)
    )
}

/// `2d 3h`, `3h 5m` or `12m`, rounded down.
pub fn span(seconds: i64) -> String {
    let minutes = seconds.max(0) / 60;
    let (days, hours, minutes) = (minutes / 1440, minutes % 1440 / 60, minutes % 60);
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

/// `2026-11-29 19:03 UTC`.
pub fn utc(unix: i64) -> String {
    let day_seconds = unix.rem_euclid(86_400);
    format!(
        "{} {:02}:{:02} UTC",
        date(unix * 1000),
        day_seconds / 3600,
        day_seconds % 3600 / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 2019-06-11 20:20 UTC, Jacob's contest (:15 to :35) is running.
    const JACOB_NOW: i64 = EPOCH + 8700;

    #[test]
    fn dates_skyblock_days() {
        assert_eq!(SkyDate::of(EPOCH).to_string(), "Early Spring 1, Year 1");
        assert_eq!(
            SkyDate::of(EPOCH + 371 * DAY_SECS).to_string(),
            "Late Winter 31, Year 1"
        );
        assert_eq!(
            SkyDate::of(EPOCH + DAYS_PER_YEAR * DAY_SECS).to_string(),
            "Early Spring 1, Year 2"
        );
        assert_eq!(
            SkyDate::of(at(1, day_of(7, 29))).to_string(),
            "Autumn 29, Year 1"
        );
    }

    #[test]
    fn formats_utc_times() {
        assert_eq!(utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc(EPOCH), "2019-06-11 17:55 UTC");
    }

    #[test]
    fn hourly_event_is_its_next_occurrence_or_the_running_one() {
        // Dark Auction at :55 is due exactly at EPOCH; a point in time is never ongoing.
        assert_eq!(
            next_occurrence("dark auction", EPOCH - 600),
            Some(Occurrence {
                name: "Dark Auction",
                start: EPOCH,
                end: EPOCH
            })
        );
        assert_eq!(
            next_occurrence("Dark Auction", EPOCH),
            Some(Occurrence {
                name: "Dark Auction",
                start: EPOCH + 3600,
                end: EPOCH + 3600
            })
        );
        assert_eq!(
            next_occurrence("jacob's farming contest", JACOB_NOW),
            Some(Occurrence {
                name: "Jacob's Farming Contest",
                start: JACOB_NOW - 300,
                end: JACOB_NOW + 900
            })
        );
    }

    #[test]
    fn yearly_event_is_its_next_window() {
        let occurrence = next_occurrence("Spooky Festival", EPOCH).unwrap();
        assert_eq!(occurrence.start, at(1, day_of(7, 29)));
        assert_eq!(occurrence.end, at(1, day_of(7, 31) + 1));
        assert_eq!(next_occurrence("Nonexistent", EPOCH), None);
    }

    #[test]
    fn traveling_zoo_has_two_windows_a_year() {
        let zoo = EVENTS.iter().find(|e| e.name == "Traveling Zoo").unwrap();
        let starts: Vec<i64> = upcoming(zoo, EPOCH)
            .iter()
            .map(|o| SkyDate::of(o.start).month as i64)
            .collect();
        assert_eq!(starts, [3, 9, 3, 9]);
    }

    #[test]
    fn formats_spans() {
        assert_eq!(span(2 * 86_400 + 3 * 3600 + 59), "2d 3h");
        assert_eq!(span(3 * 3600 + 5 * 60), "3h 5m");
        assert_eq!(span(52 * 60), "52m");
    }

    #[test]
    fn reads_mayor_and_candidates() {
        let election = json!({
            "mayor": {
                "key": "economist",
                "name": "Diaz",
                "perks": [{"name": "Shopping Spree"}, {"name": "Stock Exchange"}],
                "minister": {"key": "pets", "name": "Diana", "perk": {"name": "Huntress' Intuition"}}
            },
            "current": {
                "year": 528,
                "candidates": [
                    {"key": "mining", "name": "Cole", "votes": 35536},
                    {"key": "farming", "name": "Finnegan"}
                ]
            }
        });
        assert_eq!(
            mayor_lines(&election),
            [
                "Mayor Diaz (economist), perks: Shopping Spree, Stock Exchange",
                "Minister Diana (pets), perk: Huntress' Intuition",
                "Election 528: Cole (mining, 35536 votes), Finnegan (farming)",
            ]
        );
    }
}
