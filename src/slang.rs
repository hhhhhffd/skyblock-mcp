//! Player slang: a built-in glossary, the owner's additions in `DATA_DIR/slang.txt`, and the
//! wiki's redirects (players add those for their abbreviations).

use std::{collections::HashSet, path::PathBuf};

use anyhow::{Context, Result};

use crate::format::squash;

const BUILT_IN: &str = include_str!("guide/slang.txt");
const USER_FILE: &str = "slang.txt";
/// Longest term, in words.
const MAX_TERM_WORDS: usize = 3;
/// Shorter words have too many neighbours to suggest anything.
const MIN_SUGGEST_LEN: usize = 4;
const MAX_TYPOS: usize = 2;
const SUGGESTIONS: usize = 3;
/// Longest item name, in words, looked for inside a query.
const MAX_NAME_WORDS: usize = 6;
/// Words too common to count as a repetition of a meaning.
const FILLER_WORDS: [&str; 2] = ["of", "the"];

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub term: String,
    pub meaning: String,
    /// The meaning is an item name that can replace the term in a search.
    pub item: bool,
}

pub struct Glossary {
    /// The owner's entries come first and so win over built-in ones.
    entries: Vec<Entry>,
    /// Real item names, squashed: written out, they are never read as slang.
    item_names: HashSet<String>,
}

impl Glossary {
    /// Reads the owner's file on every call, so that edits apply without a restart.
    pub async fn load(data_dir: &std::path::Path) -> Result<Self> {
        let path: PathBuf = data_dir.join(USER_FILE);
        let own = match tokio::fs::read_to_string(&path).await {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        Ok(Self::parse(&own))
    }

    fn parse(own: &str) -> Self {
        let entries = own
            .lines()
            .chain(BUILT_IN.lines())
            .flat_map(parse_line)
            .collect();
        Self {
            entries,
            item_names: HashSet::new(),
        }
    }

    pub fn with_item_names<'a>(mut self, names: impl Iterator<Item = &'a str>) -> Self {
        self.item_names = names.map(squash).collect();
        self
    }

    pub fn is_item_name(&self, text: &str) -> bool {
        self.item_names.contains(&squash(text))
    }

    pub fn find(&self, term: &str) -> Option<&Entry> {
        let term = normalize(term);
        self.entries.iter().find(|e| e.term == term)
    }

    /// `query` with every slang item name spelled out, or `None` when it holds none.
    /// Real item names of several words stay as written ("Overflux Capacitor"), and words around a
    /// term that already belong to its meaning are not repeated ("shortbow juju").
    /// The things a concept term names, split at " or ": "eman : Voidgloom Seraph slayer or
    /// Enderman". Empty for terms that are not concepts with several meanings.
    pub fn alternatives(&self, term: &str) -> Vec<&str> {
        match self.find(term) {
            Some(entry) if !entry.item => entry
                .meaning
                .split(" or ")
                .map(str::trim)
                .filter(|meaning| !meaning.is_empty())
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn expand(&self, query: &str) -> Option<String> {
        let normalized = normalize(query);
        let words: Vec<&str> = normalized.split(' ').filter(|w| !w.is_empty()).collect();
        let mut out: Vec<String> = Vec::new();
        let mut at = 0;
        while at < words.len() {
            let name = (2..=MAX_NAME_WORDS.min(words.len() - at))
                .rev()
                .find(|n| self.is_item_name(&words[at..at + n].join(" ")));
            if let Some(n) = name {
                out.extend(words[at..at + n].iter().map(|w| w.to_string()));
                at += n;
                continue;
            }
            let found = (1..=MAX_TERM_WORDS.min(words.len() - at))
                .rev()
                .find_map(|n| {
                    let entry = self.find(&words[at..at + n].join(" "))?;
                    entry.item.then_some((entry, n))
                });
            let Some((entry, n)) = found else {
                out.push(words[at].to_string());
                at += 1;
                continue;
            };
            let meaning = normalize(&entry.meaning);
            let repeats =
                |word: &str| !FILLER_WORDS.contains(&word) && meaning.split(' ').any(|m| m == word);
            while out.last().is_some_and(|word| repeats(word)) {
                out.pop();
            }
            out.push(entry.meaning.clone());
            at += n;
            while words.get(at).is_some_and(|word| repeats(word)) {
                at += 1;
            }
        }
        let expanded = out.join(" ");
        (squash(&expanded) != squash(query)).then_some(expanded)
    }

    /// A list filter that finds both the words as written and their slang reading, so that real
    /// names containing a term ("Overflux Capacitor") stay findable. `None` without slang.
    /// A query of one or two letters ("sa") only ever means the slang.
    pub fn filter(&self, query: &str) -> Option<String> {
        let expanded = self.expand(query)?;
        Some(if query.trim().chars().count() <= 2 {
            expanded
        } else {
            format!("{}|{expanded}", query.trim())
        })
    }

    /// Known terms a typo or two away from `word`, closest first.
    pub fn similar(&self, word: &str) -> Vec<&Entry> {
        let word = normalize(word);
        if word.chars().count() < MIN_SUGGEST_LEN {
            return Vec::new();
        }
        let mut close: Vec<(usize, &Entry)> = self
            .entries
            .iter()
            .filter(|e| e.term.chars().count() >= MIN_SUGGEST_LEN)
            .filter_map(|e| {
                let distance = distance(&word, &e.term);
                (distance <= MAX_TYPOS).then_some((distance, e))
            })
            .collect();
        close.sort_by_key(|(distance, _)| *distance);
        let mut seen = Vec::new();
        close
            .into_iter()
            .map(|(_, e)| e)
            .filter(|e| {
                let new = !seen.contains(&&e.meaning);
                seen.push(&e.meaning);
                new
            })
            .take(SUGGESTIONS)
            .collect()
    }
}

fn parse_line(line: &str) -> Vec<Entry> {
    let line = line.trim();
    if line.starts_with('#') {
        return Vec::new();
    }
    let Some(at) = line.find(['=', ':']) else {
        return Vec::new();
    };
    let item = line[at..].starts_with('=');
    let meaning = line[at + 1..].trim();
    if meaning.is_empty() {
        return Vec::new();
    }
    line[..at]
        .split(',')
        .map(normalize)
        .filter(|term| !term.is_empty())
        .map(|term| Entry {
            term,
            meaning: meaning.to_string(),
            item,
        })
        .collect()
}

/// Lowercase words separated by single spaces; `_` counts as a space.
fn normalize(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| c.is_whitespace() || c == '_')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Edit distance where swapping two neighbouring letters counts as one edit.
pub fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > MAX_TYPOS {
        return usize::MAX;
    }
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    rows[0] = (0..=b.len()).collect();
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (rows[i - 1][j] + 1)
                .min(rows[i][j - 1] + 1)
                .min(rows[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_whole_words_only() {
        let glossary = Glossary::parse("");
        assert_eq!(
            glossary.expand("Epic EDRAG").as_deref(),
            Some("epic Ender Dragon")
        );
        assert_eq!(glossary.expand("e drag").as_deref(), Some("Ender Dragon"));
        assert_eq!(glossary.expand("terminator"), None);
        // Concepts are explained, not substituted.
        assert_eq!(glossary.expand("mp"), None);
        assert!(!glossary.find("MP").unwrap().item);
    }

    #[test]
    fn leaves_real_item_names_alone() {
        let names = ["Overflux Capacitor", "Juju Shortbow", "Dark Claymore"];
        let glossary = Glossary::parse("").with_item_names(names.into_iter());
        assert_eq!(glossary.expand("Overflux Capacitor"), None);
        assert_eq!(glossary.expand("juju shortbow"), None);
        assert_eq!(glossary.expand("heroic Dark Claymore"), None);
        assert_eq!(
            glossary.expand("shortbow juju").as_deref(),
            Some("Juju Shortbow")
        );
        assert_eq!(
            glossary.expand("overflux").as_deref(),
            Some("Overflux Power Orb")
        );
    }

    #[test]
    fn filters_keep_the_written_words() {
        let glossary = Glossary::parse("");
        assert_eq!(
            glossary.filter("Overflux Capacitor").as_deref(),
            Some("Overflux Capacitor|Overflux Power Orb capacitor")
        );
        assert_eq!(glossary.filter("sa").as_deref(), Some("Shadow Assassin"));
        assert_eq!(glossary.filter("diamond"), None);
    }

    #[test]
    fn owner_entries_win() {
        let glossary = Glossary::parse("edgar = Ender Dragon\nterm = Terminus\n# x = y\nbroken");
        assert_eq!(glossary.expand("edgar").as_deref(), Some("Ender Dragon"));
        assert_eq!(glossary.expand("term").as_deref(), Some("Terminus"));
        assert_eq!(glossary.find("x"), None);
    }

    #[test]
    fn suggests_close_terms() {
        let glossary = Glossary::parse("");
        let close = glossary.similar("edgar");
        assert_eq!(close[0].meaning, "Ender Dragon");
        assert!(glossary.similar("xyzzyq").is_empty());
    }

    #[test]
    fn every_built_in_line_parses() {
        for line in BUILT_IN.lines() {
            let line = line.trim();
            assert!(
                line.is_empty() || line.starts_with('#') || !parse_line(line).is_empty(),
                "{line}"
            );
        }
    }
}
