//! Shell completion of argument values: items and collections from the
//! library map, indexes and retrieval profiles from the configuration.
//!
//! Completers run in the `COMPLETE=<shell>` process and never contact Zotero;
//! before a listing has written the library map they offer nothing. A value
//! started with a quote completes titles and collection names instead of keys.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use clap_complete::engine::CompletionCandidate;

use crate::config::{ConfigSource, ResolvedConfig};
use crate::zotero::library_map::{Entries, LibraryMap};

pub(crate) fn items(current: &OsStr) -> Vec<CompletionCandidate> {
    library().map_or_else(Vec::new, |entries| keys_or_names(&entries.items, current, |title| title))
}

/// Collections by key, or by their own name (the last part of the path).
pub(crate) fn collections(current: &OsStr) -> Vec<CompletionCandidate> {
    library().map_or_else(Vec::new, |entries| keys_or_names(&entries.collections, current, own_name))
}

fn own_name(path: &str) -> &str {
    path.rsplit(" / ").next().unwrap_or(path)
}

pub(crate) fn tags(current: &OsStr) -> Vec<CompletionCandidate> {
    let prefix = prefix(current);
    library().map_or_else(Vec::new, |entries| {
        let tags = entries.tags.into_iter().filter(|tag| tag.to_lowercase().starts_with(&prefix));
        tags.map(CompletionCandidate::new).collect()
    })
}

/// Collections for arguments that take keys only.
pub(crate) fn collection_keys(current: &OsStr) -> Vec<CompletionCandidate> {
    library().map_or_else(Vec::new, |entries| keys(&entries.collections, &prefix(current)))
}

pub(crate) fn indexes(current: &OsStr) -> Vec<CompletionCandidate> {
    config().map_or_else(Vec::new, |config| names(config.profiles().indexes.keys().map(|name| (name, "")), current))
}

/// Retrieval profiles, each with its description cut to [`HELP_CHARS`].
pub(crate) fn profiles(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(config) = config() else {
        return Vec::new();
    };
    let Some(retrieval) = config.profiles().retrieval.as_ref() else {
        return Vec::new();
    };
    let described = retrieval.profiles.iter().map(|(name, profile)| (name, profile.description.as_str()));
    names(described, current)
}

/// The longest completion description; shells show one line per candidate.
const HELP_CHARS: usize = 60;

/// Names after an opening quote, or when no key matches (bash 4 hides the quote); keys otherwise.
fn keys_or_names(
    entries: &BTreeMap<String, String>,
    current: &OsStr,
    name: impl Fn(&str) -> &str,
) -> Vec<CompletionCandidate> {
    let typed = current.to_string_lossy();
    let quoted = typed.starts_with(['"', '\'']);
    let prefix = prefix(current);
    let found = if quoted {
        Vec::new()
    } else {
        keys(entries, &prefix)
    };
    if !found.is_empty() {
        return found;
    }
    entries
        .iter()
        .filter(|(_, label)| name(label).to_lowercase().starts_with(&prefix))
        .map(|(key, label)| {
            let help = if name(label) == label.as_str() {
                key.clone()
            } else {
                label.clone()
            };
            CompletionCandidate::new(name(label)).help(Some(help.into()))
        })
        .collect()
}

/// Keys starting with the prefix, each with its title or path as help.
fn keys(entries: &BTreeMap<String, String>, prefix: &str) -> Vec<CompletionCandidate> {
    entries
        .iter()
        .filter(|(key, _)| key.to_lowercase().starts_with(prefix))
        .map(|(key, label)| CompletionCandidate::new(key).help(Some(label.clone().into())))
        .collect()
}

/// The typed value, lowercased, without an opening quote.
fn prefix(current: &OsStr) -> String {
    current.to_string_lossy().trim_start_matches(['"', '\'']).to_lowercase()
}

/// Names starting with the typed prefix, each with its description, if any, cut to one short line.
fn names<'a>(names: impl IntoIterator<Item = (&'a String, &'a str)>, current: &OsStr) -> Vec<CompletionCandidate> {
    let prefix = current.to_string_lossy();
    names
        .into_iter()
        .filter(|(name, _)| name.starts_with(prefix.as_ref()))
        .map(|(name, description)| {
            let line = description.lines().next().unwrap_or_default();
            let help = (!line.is_empty()).then(|| console::truncate_str(line, HELP_CHARS, "…").into_owned().into());
            CompletionCandidate::new(name).help(help)
        })
        .collect()
}

fn library() -> Option<Entries> {
    let config = config()?;
    LibraryMap::new(&config.storage().cache_dir, config.library_identity()).read()
}

/// The configuration the completed command would use: `--config` from the
/// command line being completed, else the default.
fn config() -> Option<ResolvedConfig> {
    let source = config_arg(std::env::args_os()).map_or(ConfigSource::Default, ConfigSource::Explicit);
    crate::config::load(source).ok()
}

fn config_arg(args: impl IntoIterator<Item = OsString>) -> Option<PathBuf> {
    let mut args = args.into_iter();
    let mut found = None;
    while let Some(arg) = args.next() {
        if arg == "--config" {
            found = args.next().map(PathBuf::from).or(found);
        } else if let Some(path) = arg.to_str().and_then(|a| a.strip_prefix("--config=")) {
            found = Some(PathBuf::from(path));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(found: &[CompletionCandidate]) -> Vec<String> {
        found.iter().map(|c| c.get_value().to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn keys_complete_by_prefix_in_any_case_with_their_titles() {
        let items = BTreeMap::from([
            ("ABCD1234".to_owned(), "First paper".to_owned()),
            ("ABXY5678".to_owned(), "Second paper".to_owned()),
            ("QRST9012".to_owned(), "Third paper".to_owned()),
        ]);
        let found = keys_or_names(&items, OsStr::new("ab"), |title| title);
        assert_eq!(values(&found), ["ABCD1234", "ABXY5678"]);
        assert_eq!(found[0].get_help().map(ToString::to_string).as_deref(), Some("First paper"));
        assert_eq!(keys_or_names(&items, OsStr::new(""), |title| title).len(), 3);
    }

    #[test]
    fn a_quoted_or_keyless_value_completes_names() {
        let collections = BTreeMap::from([
            ("ABCD1234".to_owned(), "Thesis".to_owned()),
            ("QRST9012".to_owned(), "Thesis / Theory".to_owned()),
        ]);
        let found = keys_or_names(&collections, OsStr::new("\"th"), own_name);
        assert_eq!(values(&found), ["Thesis", "Theory"]);
        assert_eq!(found[1].get_help().map(ToString::to_string).as_deref(), Some("Thesis / Theory"));
        let found = keys_or_names(&collections, OsStr::new("Thes"), own_name);
        assert_eq!(values(&found), ["Thesis"]);
    }

    #[test]
    fn names_carry_their_description_cut_to_one_short_line() {
        let (short, long) = ("short".to_owned(), "long".to_owned());
        let description = "Which papers are about a topic: one hit per paper, from title, abstract and tags.";
        let found = names([(&short, "Passages."), (&long, description), (&"other".to_owned(), "")], OsStr::new("s"));
        assert_eq!(values(&found), ["short"]);
        assert_eq!(found[0].get_help().map(ToString::to_string).as_deref(), Some("Passages."));
        let found = names([(&long, description)], OsStr::new(""));
        let help = found[0].get_help().map(ToString::to_string).unwrap_or_default();
        assert!(help.ends_with('…') && console::measure_text_width(&help) == HELP_CHARS, "{help}");
    }

    #[test]
    fn the_last_config_on_the_line_is_used() {
        let line = ["laboro", "--", "laboro", "--config", "a.toml", "index", "--config=b.toml", "sync"];
        assert_eq!(config_arg(line.map(OsString::from)), Some(PathBuf::from("b.toml")));
        assert_eq!(config_arg(["laboro", "index"].map(OsString::from)), None);
    }
}
