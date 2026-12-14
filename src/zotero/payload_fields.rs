#![allow(
    dead_code,
    reason = "the generated payload projections have no consumer until the field allowlist replaces them (task 3.2)"
)]
//! Concrete curated records generated from the offline catalog and allowlist.
//! No SDK or Qdrant types cross this domain boundary.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

include!(concat!(env!("OUT_DIR"), "/zotero_payload_fields.rs"));

fn insert_value(object: &mut Map<String, Value>, key: &str, value: Value) {
    let keep = match &value {
        Value::Null => false,
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
        _ => true,
    };
    if keep {
        object.insert(key.into(), value);
    }
}

fn tag_values(tags: &[CuratedTag]) -> Value {
    let mut tags: Vec<_> = tags.iter().collect();
    tags.sort_by(|a, b| (&a.tag, a.tag_type).cmp(&(&b.tag, b.tag_type)));
    tags.dedup();
    Value::Array(tags.into_iter().filter_map(CuratedTag::payload_value).collect())
}

fn membership_values(memberships: &[CollectionMembership]) -> Value {
    let mut memberships: Vec<_> = memberships.iter().collect();
    memberships.sort_by(|a, b| (&a.path, &a.name).cmp(&(&b.path, &b.name)));
    memberships.dedup();
    Value::Array(memberships.into_iter().filter_map(CollectionMembership::payload_value).collect())
}

fn relation_values(relations: &[(String, Vec<String>)]) -> Value {
    let mut normalized: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (predicate, targets) in relations {
        if !predicate.is_empty() {
            normalized
                .entry(predicate)
                .or_default()
                .extend(targets.iter().map(String::as_str).filter(|v| !v.is_empty()));
        }
    }
    Value::Object(
        normalized
            .into_iter()
            .filter(|(_, targets)| !targets.is_empty())
            .map(|(key, targets)| {
                (key.into(), Value::Array(targets.into_iter().map(|value| Value::String(value.into())).collect()))
            })
            .collect(),
    )
}

fn link_values(this: Option<&CuratedLink>, alternate: Option<&CuratedLink>) -> Value {
    let mut object = Map::new();
    for (name, value) in [("self", this), ("alternate", alternate)] {
        if let Some(value) = value.and_then(CuratedLink::payload_value) {
            object.insert(name.into(), value);
        }
    }
    Value::Object(object)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn incomplete_optional_records_are_removed_whole() {
        assert_eq!(
            CuratedTag {
                tag: String::new(),
                tag_type: Some(0)
            }
            .payload_value(),
            None
        );
        assert_eq!(
            CuratedTag {
                tag: "valid".into(),
                tag_type: Some(0)
            }
            .payload_value(),
            Some(json!({"tag":"valid","type":0}))
        );
        assert_eq!(
            CuratedCreator {
                creator_type: String::new(),
                first_name: Some("name".into()),
                last_name: None,
                name: None
            }
            .payload_value(),
            None
        );
        assert_eq!(
            CuratedCreator {
                creator_type: "author".into(),
                first_name: Some("".into()),
                last_name: None,
                name: None
            }
            .payload_value(),
            None
        );
        assert_eq!(
            CuratedCreator {
                creator_type: "author".into(),
                first_name: Some("A".into()),
                last_name: None,
                name: None
            }
            .payload_value(),
            Some(json!({"creatorType":"author","firstName":"A"}))
        );
        assert_eq!(
            CuratedLink {
                href: String::new(),
                link_type: Some("application/json".into())
            }
            .payload_value(),
            None
        );
        assert_eq!(
            CollectionMembership {
                name: "member".into(),
                path: String::new()
            }
            .payload_value(),
            None
        );
    }

    #[test]
    fn normalization_keeps_zero_whitespace_and_stable_lists() {
        let fields = ParentPayloadFields {
            title: Some("  ".into()),
            version: Some(0),
            tags: vec![
                CuratedTag {
                    tag: "b".into(),
                    tag_type: None,
                },
                CuratedTag {
                    tag: "a".into(),
                    tag_type: Some(0),
                },
                CuratedTag {
                    tag: "a".into(),
                    tag_type: Some(0),
                },
            ],
            relations: vec![
                ("related".into(), vec!["b".into(), "a".into(), "".into()]),
                ("related".into(), vec!["a".into()]),
            ],
            ..Default::default()
        };
        assert_eq!(
            fields.to_payload(),
            json!({"title":"  ","version":0,"tags":[{"tag":"a","type":0},{"tag":"b"}],"relations":{"related":["a","b"]}})
        );
    }
}
