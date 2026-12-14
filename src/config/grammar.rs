//! Strict typed raw configuration grammar (V1 TOML namespaces).
//!
//! Every user-facing struct uses strict unknown-field handling and
//! case-sensitive namespaced keys. Fallible cross-field checks are validated
//! during resolution, not here.

use reqwest::Url;
use serde::Deserialize;

use crate::zotero::indexing_source::LibraryType;

/// Whole-root TOML view.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RootRaw {
    /// Always present: the built-in defaults supply the base URLs.
    pub(crate) zotero: ZoteroRaw,
    #[serde(default)]
    pub(crate) storage: Option<StorageRaw>,
    #[serde(default)]
    pub(crate) providers: Option<ProvidersRaw>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ZoteroRaw {
    #[serde(default = "default_library_type")]
    pub(crate) library_type: LibraryType,
    #[serde(default = "default_library_id", deserialize_with = "u64_or_decimal")]
    pub(crate) library_id: u64,
    #[serde(deserialize_with = "absolute_url")]
    pub(crate) local_base_url: Url,
    #[serde(deserialize_with = "absolute_url")]
    pub(crate) web_base_url: Url,
    #[serde(default = "default_api_key_env")]
    pub(crate) api_key_env: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StorageRaw {
    #[serde(default)]
    pub(crate) cache_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProvidersRaw {
    #[serde(default)]
    pub(crate) mineru: Option<MineruRaw>,
}

/// The pinned MinerU namespace never exposes an executable/program override;
/// the application-owned pinned `uvx` invocation is fixed.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MineruRaw {
    #[serde(default)]
    pub(crate) extra_args: Vec<String>,
    /// `0` (the default) means no application-imposed execution deadline.
    #[serde(default)]
    pub(crate) timeout_seconds: u64,
}

// --- built-in Zotero defaults (lowest precedence) ---

pub(crate) fn default_library_type() -> LibraryType {
    LibraryType::Users
}

pub(crate) fn default_library_id() -> u64 {
    0
}

pub(crate) fn default_api_key_env() -> String {
    "ZOTERO_API_KEY".to_owned()
}

/// Parses an absolute URL. The error never echoes the value: URLs may embed credentials.
/// (`url::Url` has no serde support enabled, so it is parsed from a string here.)
pub(crate) fn absolute_url<'de, D>(deserializer: D) -> Result<Url, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    String::deserialize(deserializer)?.parse().map_err(|_| Error::custom("must be an absolute URL"))
}

fn u64_or_decimal<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    let value = toml::Value::deserialize(deserializer)?;
    match value {
        toml::Value::Integer(int) if int >= 0 => {
            u64::try_from(int).map_err(|err| Error::custom(format!("library id out of range: {err}")))
        }
        toml::Value::String(text) => text
            .trim()
            .parse::<u64>()
            .map_err(|err| Error::custom(format!("library id must be a decimal number: {err}"))),
        other => Err(Error::custom(format!("library id must be a decimal string or integer, found {other:?}"))),
    }
}
