//! Laboro's tags on Zotero items: the exclusion tag that keeps items and attachments out of the
//! index, and the state tags (`<state>:<index>`) that show each item's state per index. Pure: the
//! states and tag sets are computed here; sync and status write them.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

/// Resolved `[tags]` settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TagsConfig {
    /// Items and attachments carrying it are not indexed.
    pub(crate) exclude: String,
    /// Whether sync and `index status --tag` write state tags.
    pub(crate) states: bool,
    pub(crate) names: StateNames,
}

impl Default for TagsConfig {
    fn default() -> Self {
        Self {
            exclude: "laboro-exclude".to_owned(),
            states: false,
            names: StateNames::default(),
        }
    }
}

/// The tag name of each state, without the `:<index>` suffix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StateNames {
    pub(crate) indexed: String,
    pub(crate) reindex: String,
    pub(crate) stale_metadata: String,
    pub(crate) not_indexed: String,
    pub(crate) failed: String,
}

impl Default for StateNames {
    fn default() -> Self {
        Self {
            indexed: "laboro-indexed".to_owned(),
            reindex: "laboro-reindex".to_owned(),
            stale_metadata: "laboro-stale-metadata".to_owned(),
            not_indexed: "laboro-not-indexed".to_owned(),
            failed: "laboro-failed".to_owned(),
        }
    }
}

impl StateNames {
    fn all(&self) -> [&str; 5] {
        [&self.indexed, &self.reindex, &self.stale_metadata, &self.not_indexed, &self.failed]
    }

    fn name(&self, state: State) -> &str {
        match state {
            State::Indexed => &self.indexed,
            State::StaleMetadata => &self.stale_metadata,
            State::Reindex => &self.reindex,
            State::NotIndexed => &self.not_indexed,
            State::Failed => &self.failed,
        }
    }

    /// The tag of `state` in `index`.
    pub(crate) fn tag(&self, state: State, index: &str) -> String {
        format!("{}:{index}", self.name(state))
    }

    /// The index a state tag names, or `None` for any other tag.
    pub(crate) fn index_of<'t>(&self, tag: &'t str) -> Option<&'t str> {
        self.all().into_iter().find_map(|name| tag.strip_prefix(name)?.strip_prefix(':'))
    }

    /// `data` with the state tags removed from its `tags`, for the point payload.
    pub(crate) fn without_state_tags(&self, data: &Value) -> Value {
        let mut data = data.clone();
        if let Some(tags) = data.get_mut("tags").and_then(Value::as_array_mut) {
            tags.retain(|tag| tag.get("tag").and_then(Value::as_str).is_none_or(|tag| self.index_of(tag).is_none()));
        }
        data
    }
}

/// An item's state in one index; the order runs from finished to least finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum State {
    Indexed,
    StaleMetadata,
    Reindex,
    NotIndexed,
    Failed,
}

/// Each item's state per index, by item key and index name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ItemStates(BTreeMap<String, BTreeMap<String, State>>);

impl ItemStates {
    /// Records a target's state; an item keeps its least finished one per index.
    pub(crate) fn note(&mut self, item: &str, index: &str, state: State) {
        let entry = self.0.entry(item.to_owned()).or_default().entry(index.to_owned()).or_insert(state);
        *entry = (*entry).max(state);
    }

    pub(crate) fn of(&self, item: &str) -> Option<&BTreeMap<String, State>> {
        self.0.get(item)
    }
}

/// The new `tags` of an item whose state tags for `indexes` differ from `states` (`None`: the
/// item should carry none, as an excluded item): its other tags kept with their types, the state
/// tags of the covered indexes replaced by automatic tags. `None` when nothing changes.
pub(crate) fn retag(
    names: &StateNames,
    data: &Value,
    indexes: &BTreeSet<&str>,
    states: Option<&BTreeMap<String, State>>,
) -> Option<Value> {
    let current = data.get("tags").and_then(Value::as_array).cloned().unwrap_or_default();
    let covered = |tag: &Value| {
        tag.get("tag")
            .and_then(Value::as_str)
            .and_then(|tag| names.index_of(tag))
            .is_some_and(|index| indexes.contains(index))
    };
    let have: BTreeSet<&str> =
        current.iter().filter(|tag| covered(tag)).filter_map(|tag| tag.get("tag")?.as_str()).collect();
    let want: BTreeSet<String> = states
        .into_iter()
        .flatten()
        .filter(|(index, _)| indexes.contains(index.as_str()))
        .map(|(index, state)| names.tag(*state, index))
        .collect();
    if have.len() == want.len() && want.iter().all(|tag| have.contains(tag.as_str())) {
        return None;
    }
    let mut tags: Vec<Value> = current.iter().filter(|tag| !covered(tag)).cloned().collect();
    tags.extend(want.into_iter().map(|tag| json!({"tag": tag, "type": 1})));
    Some(Value::Array(tags))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn indexes<'a>(names: &[&'a str]) -> BTreeSet<&'a str> {
        names.iter().copied().collect()
    }

    #[test]
    fn an_item_keeps_its_least_finished_state_per_index() {
        let mut states = ItemStates::default();
        states.note("ITEM", "main", State::Indexed);
        states.note("ITEM", "main", State::Failed);
        states.note("ITEM", "main", State::Reindex);
        states.note("ITEM", "hier", State::StaleMetadata);
        let of = states.of("ITEM").expect("noted");
        assert_eq!((of["main"], of["hier"]), (State::Failed, State::StaleMetadata));
    }

    #[test]
    fn retagging_replaces_only_the_covered_state_tags() {
        let names = StateNames::default();
        let data = json!({"tags": [
            {"tag": "transformers", "type": 0},
            {"tag": "auto", "type": 1},
            {"tag": "laboro-reindex:main", "type": 1},
            {"tag": "laboro-indexed:other", "type": 1},
        ]});
        let states = BTreeMap::from([("main".to_owned(), State::Indexed), ("hier".to_owned(), State::Failed)]);
        let tags = retag(&names, &data, &indexes(&["main", "hier"]), Some(&states)).expect("changed");
        assert_eq!(
            tags,
            json!([
                {"tag": "transformers", "type": 0},
                {"tag": "auto", "type": 1},
                {"tag": "laboro-indexed:other", "type": 1},
                {"tag": "laboro-failed:hier", "type": 1},
                {"tag": "laboro-indexed:main", "type": 1},
            ])
        );
        let unchanged = json!({"tags": tags});
        assert_eq!(retag(&names, &unchanged, &indexes(&["main", "hier"]), Some(&states)), None, "nothing to write");
        assert_eq!(
            retag(&names, &unchanged, &indexes(&["main", "hier"]), None),
            Some(
                json!([{"tag": "transformers", "type": 0}, {"tag": "auto", "type": 1}, {"tag": "laboro-indexed:other", "type": 1}])
            ),
            "an excluded item loses the covered state tags"
        );
    }

    #[test]
    fn state_tags_stay_out_of_the_payload_data() {
        let names = StateNames::default();
        let data =
            json!({"title": "T", "tags": [{"tag": "laboro-indexed:main"}, {"tag": "nlp"}, {"tag": "laboro-indexed"}]});
        assert_eq!(names.without_state_tags(&data)["tags"], json!([{"tag": "nlp"}, {"tag": "laboro-indexed"}]));
    }
}
