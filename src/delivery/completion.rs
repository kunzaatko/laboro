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
    config().map_or_else(Vec::new, |config| names(config.profiles().indexes.keys(), current))
}

pub(crate) fn profiles(current: &OsStr) -> Vec<CompletionCandidate> {
    config()
        .and_then(|config| config.profiles().retrieval.as_ref().map(|r| names(r.profiles.keys(), current)))
        .unwrap_or_default()
}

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

fn names<'a>(names: impl IntoIterator<Item = &'a String>, current: &OsStr) -> Vec<CompletionCandidate> {
    let prefix = current.to_string_lossy();
    names.into_iter().filter(|name| name.starts_with(prefix.as_ref())).map(CompletionCandidate::new).collect()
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
    fn the_last_config_on_the_line_is_used() {
        let line = ["laboro", "--", "laboro", "--config", "a.toml", "index", "--config=b.toml", "sync"];
        assert_eq!(config_arg(line.map(OsString::from)), Some(PathBuf::from("b.toml")));
        assert_eq!(config_arg(["laboro", "index"].map(OsString::from)), None);
    }
}
