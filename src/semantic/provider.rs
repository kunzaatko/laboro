//! The stable provider-identity contract.
//!
//! `provider-pipeline-selection` fixes one stable concrete [`ProviderId`] used
//! by configuration, extraction-cache keys, provider provenance, artifact
//! storage dispatch, provider-document identity, and point-identity inputs.
//! V1 defines exactly one supported value, [`ProviderId::Mineru`], with the
//! single stable serialized identity `"mineru"`, replacing the former separate
//! `ProviderKind` transport-mode discriminator and hand-written provider
//! strings.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Stable identity of a built-in extraction provider.
///
/// Serialized identity is stable lowercase ASCII (`"mineru"`) and is part of
/// durable contracts: extraction cache keys, provenance records, artifact
/// storage dispatch, and point-identity preimages. Never reshape these
/// serialized values without an explicit OpenSpec change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ProviderId {
    Mineru,
}

impl ProviderId {
    /// Stable serialized identity of this provider.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Mineru => "mineru",
        }
    }

    /// The closed set of V1 built-in providers (exercised by tests until the
    /// enum gains rehydration consumers beyond MinerU).
    #[cfg(test)]
    pub(crate) const fn all() -> [Self; 1] {
        [Self::Mineru]
    }

    /// Parses the stable serialized identity; the sole canonical inverse of
    /// [`ProviderId::as_str`].
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "mineru" => Some(Self::Mineru),
            _ => None,
        }
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_stable_mineru_identity() {
        assert_eq!(ProviderId::Mineru.as_str(), "mineru");
        assert_eq!(ProviderId::Mineru.to_string(), "mineru");
        assert_eq!(serde_json::to_string(&ProviderId::Mineru).expect("serialization"), "\"mineru\"");
        assert_eq!(ProviderId::parse("mineru"), Some(ProviderId::Mineru));
        assert_eq!(ProviderId::parse("Mineru"), None);
        assert_eq!(ProviderId::parse("ocr"), None);
        assert_eq!(ProviderId::all(), [ProviderId::Mineru]);
    }
}
