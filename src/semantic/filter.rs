//! Search filters: the filter-field table, the input grammar and its validation.
//!
//! A filter has Qdrant's structure (`must`, `should`, `must_not`, `min_should`, nested filters)
//! over the short field names of [`FIELDS`]. [`check`] walks the caller's JSON, rejects what does
//! not fit (unknown members or fields, conditions a field's type does not accept, too deep or too
//! large filters) with the position of the problem, and converts the rest into `qdrant_client`
//! conditions; only a [`CheckedFilter`] reaches Qdrant. The `*Schema` types describe the same
//! grammar to MCP clients. Pure functions, no I/O.

use std::str::FromStr as _;

use qdrant_client::qdrant::r#match::MatchValue;
use qdrant_client::qdrant::{
    Condition, DatetimeRange, Filter, MinShould, Range, RepeatedIntegers, RepeatedStrings, Timestamp,
};
use schemars::JsonSchema;
use serde_json::{Map, Value};

/// How deep filters may nest; the outer filter is level 1.
pub(crate) const MAX_DEPTH: usize = 3;
/// How many conditions (field conditions and nested filters) one filter may hold in all.
pub(crate) const MAX_CONDITIONS: usize = 32;

const FILTER_MEMBERS: [&str; 4] = ["must", "should", "must_not", "min_should"];
const MIN_SHOULD_MEMBERS: [&str; 2] = ["conditions", "min_count"];
const MATCH_MEMBERS: [&str; 4] = ["value", "any", "except", "text"];
const RANGE_MEMBERS: [&str; 4] = ["gt", "gte", "lt", "lte"];

/// The value type of a filter field, which decides the conditions it accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FieldType {
    Keyword,
    /// An array of keywords: a match holds when any element matches.
    KeywordList,
    Integer,
    /// RFC 3339 date-times.
    Datetime,
    /// Words, matched through Qdrant's full-text index.
    FullText,
}

impl FieldType {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Keyword => "keyword",
            Self::KeywordList => "keyword list",
            Self::Integer => "integer",
            Self::Datetime => "datetime",
            Self::FullText => "full-text",
        }
    }

    /// The label with its indefinite article: `an integer`.
    fn with_article(self) -> String {
        let article = if self == Self::Integer {
            "an"
        } else {
            "a"
        };
        format!("{article} {}", self.label())
    }

    /// The conditions the type accepts, in the order the documentation and errors name them.
    pub(crate) const fn accepts(self) -> &'static [&'static str] {
        match self {
            Self::Keyword | Self::KeywordList => &["match.value", "match.any", "match.except", "is_empty"],
            Self::Integer => &["range", "match.value", "match.any", "match.except", "is_empty"],
            Self::Datetime => &["range", "is_empty"],
            Self::FullText => &["match.text", "is_empty"],
        }
    }

    /// Whether Qdrant's facet API can count its values.
    pub(crate) const fn is_facetable(self) -> bool {
        matches!(self, Self::Keyword | Self::KeywordList | Self::Integer)
    }
}

/// The point levels that carry a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Levels {
    /// Every point: chunk, element and document points.
    All,
    /// Chunk and element points (passages of an attachment).
    Passages,
}

impl Levels {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Passages => "chunk, element",
        }
    }
}

/// One filter field: its name in filters, type, payload paths and the levels that carry it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FilterField {
    pub(crate) name: &'static str,
    pub(crate) kind: FieldType,
    /// Several paths: the condition holds when it holds on any of them.
    pub(crate) paths: &'static [&'static str],
    pub(crate) levels: Levels,
    /// Where the values come from, for the documentation.
    pub(crate) values: &'static str,
}

/// Every filter field: the table validation, payload indexes and documentation derive from.
pub(crate) const FIELDS: &[FilterField] = &[
    FilterField {
        name: "item_key",
        kind: FieldType::Keyword,
        paths: &["zotero.parent_item.key"],
        levels: Levels::All,
        values: "Zotero item keys: a hit's `item_key`, `zotero_search_items`.",
    },
    FilterField {
        name: "attachment_key",
        kind: FieldType::Keyword,
        paths: &["zotero.attachment.key"],
        levels: Levels::Passages,
        values: "Zotero keys of PDF attachments: a hit's `attachment_key`, `zotero_get_items`.",
    },
    FilterField {
        name: "item_type",
        kind: FieldType::Keyword,
        paths: &["zotero.parent_item.itemType"],
        levels: Levels::All,
        values: "Zotero's internal type names such as `journalArticle`: `laboro://docs/zotero/item-types`.",
    },
    FilterField {
        name: "tags",
        kind: FieldType::KeywordList,
        paths: &["zotero.parent_item.tags"],
        levels: Levels::All,
        values: "Tag names, exactly as in Zotero: `zotero_list_tags`, `laboro://search/facets/tags`.",
    },
    FilterField {
        name: "collections",
        kind: FieldType::KeywordList,
        paths: &["zotero.parent_item.collections"],
        levels: Levels::All,
        values: "Keys (not names) of the collections that directly contain the item: `zotero_list_collections`.",
    },
    FilterField {
        name: "creators",
        kind: FieldType::FullText,
        paths: &["zotero.parent_item.creators"],
        levels: Levels::All,
        values: "Creator names as `Last, First` or a single name; every word must occur in one name.",
    },
    FilterField {
        name: "year",
        kind: FieldType::Integer,
        paths: &["zotero.parent_item.year"],
        levels: Levels::All,
        values: "The first four-digit run of the item's `date`; absent when it has none.",
    },
    FilterField {
        name: "date_added",
        kind: FieldType::Datetime,
        paths: &["zotero.parent_item.dateAdded"],
        levels: Levels::All,
        values: "When the item was added to Zotero, RFC 3339 in UTC such as `2026-12-01T00:00:00Z`.",
    },
    FilterField {
        name: "title",
        kind: FieldType::FullText,
        paths: &["zotero.parent_item.title"],
        levels: Levels::All,
        values: "Words of the item's title.",
    },
    FilterField {
        name: "publication",
        kind: FieldType::FullText,
        paths: &[
            "zotero.parent_item.publicationTitle",
            "zotero.parent_item.proceedingsTitle",
            "zotero.parent_item.bookTitle",
            "zotero.parent_item.repository",
        ],
        levels: Levels::All,
        values: "Words of the journal, proceedings or book title, or of a preprint's repository.",
    },
    FilterField {
        name: "section",
        kind: FieldType::FullText,
        paths: &["chunk.heading_path", "element.heading_path"],
        levels: Levels::Passages,
        values: "Words of the headings above the passage, such as `Results`.",
    },
    FilterField {
        name: "page",
        kind: FieldType::Integer,
        paths: &["chunk.pages", "element.page"],
        levels: Levels::Passages,
        values: "1-based PDF pages; a passage matches through any page it spans.",
    },
];

/// The field named `name`.
pub(crate) fn field(name: &str) -> Option<&'static FilterField> {
    FIELDS.iter().find(|field| field.name == name)
}

/// The names of the fields that satisfy `keep`, comma-separated.
pub(crate) fn names(keep: impl Fn(&FilterField) -> bool) -> String {
    FIELDS.iter().filter(|field| keep(field)).map(|field| field.name).collect::<Vec<_>>().join(", ")
}

/// Why a filter was rejected, at a position such as `filter.must[1]`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{path}: {message}")]
pub(crate) struct FilterError {
    pub(crate) path: String,
    pub(crate) message: String,
}

fn error(path: &str, message: impl Into<String>) -> FilterError {
    FilterError {
        path: path.to_owned(),
        message: message.into(),
    }
}

/// `a, b or c`.
fn or_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [init @ .., last] => format!("{} or {last}", init.join(", ")),
    }
}

/// A caller's filter that passed [`check`], converted to Qdrant's; only this module makes one.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CheckedFilter(Filter);

impl CheckedFilter {
    pub(crate) fn filter(&self) -> &Filter {
        &self.0
    }
}

/// Validates the caller's filter JSON and converts it; the error names the first problem found.
pub(crate) fn check(value: &Value) -> Result<CheckedFilter, FilterError> {
    let mut walker = Walker {
        conditions: 0,
    };
    walker.filter(value, "filter", 1).map(CheckedFilter)
}

/// Counts conditions across the whole filter while walking it.
struct Walker {
    conditions: usize,
}

impl Walker {
    fn filter(&mut self, value: &Value, path: &str, depth: usize) -> Result<Filter, FilterError> {
        if depth > MAX_DEPTH {
            return Err(error(path, format!("filters nest at most {MAX_DEPTH} levels deep")));
        }
        let object = value
            .as_object()
            .ok_or_else(|| error(path, format!("a filter is an object with {}", or_list(&FILTER_MEMBERS))))?;
        let mut filter = Filter::default();
        for (member, value) in object {
            let at = format!("{path}.{member}");
            match member.as_str() {
                "must" => filter.must = self.conditions(value, &at, depth)?,
                "should" => filter.should = self.conditions(value, &at, depth)?,
                "must_not" => filter.must_not = self.conditions(value, &at, depth)?,
                "min_should" => filter.min_should = Some(self.min_should(value, &at, depth)?),
                other => {
                    return Err(error(
                        &at,
                        format!("unknown member {other:?}; a filter has {}", or_list(&FILTER_MEMBERS)),
                    ));
                }
            }
        }
        Ok(filter)
    }

    fn conditions(&mut self, value: &Value, path: &str, depth: usize) -> Result<Vec<Condition>, FilterError> {
        let items = value.as_array().ok_or_else(|| error(path, "expected an array of conditions"))?;
        items.iter().enumerate().map(|(at, item)| self.condition(item, &format!("{path}[{at}]"), depth)).collect()
    }

    fn min_should(&mut self, value: &Value, path: &str, depth: usize) -> Result<MinShould, FilterError> {
        let object =
            value.as_object().ok_or_else(|| error(path, "expected {\"conditions\": [...], \"min_count\": N}"))?;
        if let Some(other) = object.keys().find(|member| !MIN_SHOULD_MEMBERS.contains(&member.as_str())) {
            return Err(error(path, format!("unknown member {other:?}; min_should has conditions and min_count")));
        }
        let conditions = object.get("conditions").ok_or_else(|| error(path, "min_should needs conditions"))?;
        let conditions = self.conditions(conditions, &format!("{path}.conditions"), depth)?;
        let min_count = object
            .get("min_count")
            .and_then(Value::as_u64)
            .filter(|count| (1..=conditions.len() as u64).contains(count))
            .ok_or_else(|| {
                error(
                    &format!("{path}.min_count"),
                    format!("min_count must be an integer from 1 to the number of conditions ({})", conditions.len()),
                )
            })?;
        Ok(MinShould {
            conditions,
            min_count,
        })
    }

    fn condition(&mut self, value: &Value, path: &str, depth: usize) -> Result<Condition, FilterError> {
        self.conditions += 1;
        if self.conditions > MAX_CONDITIONS {
            return Err(error(path, format!("a filter holds at most {MAX_CONDITIONS} conditions in all")));
        }
        let object = value.as_object().ok_or_else(|| {
            error(
                path,
                "a condition is an object: {\"key\", \"match\" or \"range\"}, {\"is_empty\"} or a nested filter",
            )
        })?;
        if object.contains_key("key") {
            field_condition(object, path)
        } else if let Some(inner) = object.get("is_empty") {
            if let Some(other) = object.keys().find(|member| *member != "is_empty") {
                return Err(error(path, format!("unknown member {other:?} next to is_empty")));
            }
            is_empty(inner, &format!("{path}.is_empty"))
        } else {
            self.filter(value, path, depth + 1).map(Condition::from)
        }
    }
}

/// The field a condition's `key` names.
fn key_field(value: Option<&Value>, path: &str) -> Result<&'static FilterField, FilterError> {
    let key = value.and_then(Value::as_str).ok_or_else(|| error(path, "key must be a field name"))?;
    field(key).ok_or_else(|| error(path, format!("unknown field {key:?}; fields: {}", names(|_| true))))
}

/// `filter.must[1]: "year" is an integer field; use range, ...`.
fn not_accepted(field: &FilterField, path: &str) -> FilterError {
    error(
        path,
        format!("{:?} is {} field; use {}", field.name, field.kind.with_article(), or_list(field.kind.accepts())),
    )
}

/// The condition on each of the field's paths, combined: any path (`should`), or with `all` every path.
fn on_paths(field: &FilterField, all: bool, make: impl Fn(&'static str) -> Condition) -> Condition {
    match field.paths {
        [path] => make(path),
        paths => {
            let conditions = paths.iter().map(|path| make(path));
            if all {
                Filter::must(conditions).into()
            } else {
                Filter::should(conditions).into()
            }
        }
    }
}

fn is_empty(value: &Value, path: &str) -> Result<Condition, FilterError> {
    let object = value.as_object().ok_or_else(|| error(path, "expected {\"key\": FIELD}"))?;
    if let Some(other) = object.keys().find(|member| *member != "key") {
        return Err(error(path, format!("unknown member {other:?}; is_empty has key")));
    }
    let field = key_field(object.get("key"), &format!("{path}.key"))?;
    // A field is empty when it is empty on every path, which is what `must_not` of it negates.
    Ok(on_paths(field, true, Condition::is_empty))
}

fn field_condition(object: &Map<String, Value>, path: &str) -> Result<Condition, FilterError> {
    let field = key_field(object.get("key"), &format!("{path}.key"))?;
    let mut operations = object.iter().filter(|(member, _)| *member != "key");
    let (operation, value) = match (operations.next(), operations.next()) {
        (Some(one), None) => one,
        _ => {
            return Err(error(path, "a field condition has key and exactly one of match or range"));
        }
    };
    match operation.as_str() {
        "match" => match_condition(field, value, path),
        "range" => range_condition(field, value, path),
        "is_empty" => Err(error(path, "write is_empty as {\"is_empty\": {\"key\": FIELD}}")),
        other => Err(error(path, format!("unknown member {other:?}; a field condition has key and match or range"))),
    }
}

/// A `match.value` or a member of `match.any`/`match.except`.
enum Scalar {
    Keyword(String),
    Integer(i64),
}

fn scalar(field: &FilterField, value: &Value, path: &str) -> Result<Scalar, FilterError> {
    match (field.kind, value) {
        (FieldType::Keyword | FieldType::KeywordList, Value::String(text)) => Ok(Scalar::Keyword(text.clone())),
        (FieldType::Integer, value) => value
            .as_i64()
            .map(Scalar::Integer)
            .ok_or_else(|| error(path, format!("{:?} is an integer field; expected an integer", field.name))),
        _ => Err(error(path, format!("{:?} is {} field; expected a string", field.name, field.kind.with_article()))),
    }
}

fn scalars(field: &FilterField, value: &Value, path: &str) -> Result<Vec<Scalar>, FilterError> {
    let items =
        value.as_array().filter(|items| !items.is_empty()).ok_or_else(|| error(path, "expected a non-empty array"))?;
    items.iter().enumerate().map(|(at, item)| scalar(field, item, &format!("{path}[{at}]"))).collect()
}

/// The values as one Qdrant match: `strings` or `integers` (the field's type decides which).
fn values_match(
    values: Vec<Scalar>,
    strings: fn(RepeatedStrings) -> MatchValue,
    integers: fn(RepeatedIntegers) -> MatchValue,
) -> MatchValue {
    let mut keywords = RepeatedStrings::default();
    let mut numbers = RepeatedIntegers::default();
    for value in values {
        match value {
            Scalar::Keyword(text) => keywords.strings.push(text),
            Scalar::Integer(number) => numbers.integers.push(number),
        }
    }
    if numbers.integers.is_empty() {
        strings(keywords)
    } else {
        integers(numbers)
    }
}

fn match_condition(field: &'static FilterField, value: &Value, path: &str) -> Result<Condition, FilterError> {
    let at = format!("{path}.match");
    let object = value.as_object().ok_or_else(|| error(&at, format!("expected one of {}", or_list(&MATCH_MEMBERS))))?;
    let mut members = object.iter();
    let (operator, operand) = match (members.next(), members.next()) {
        (Some(one), None) => one,
        _ => return Err(error(&at, format!("match has exactly one of {}", or_list(&MATCH_MEMBERS)))),
    };
    if !MATCH_MEMBERS.contains(&operator.as_str()) {
        return Err(error(&at, format!("unknown member {operator:?}; match has {}", or_list(&MATCH_MEMBERS))));
    }
    if !field.kind.accepts().contains(&format!("match.{operator}").as_str()) {
        return Err(not_accepted(field, path));
    }
    let operand_path = format!("{at}.{operator}");
    // Explicit match values: `From<String>` would turn a keyword with a space into a text match.
    let matched = match operator.as_str() {
        "value" => match scalar(field, operand, &operand_path)? {
            Scalar::Keyword(text) => MatchValue::Keyword(text),
            Scalar::Integer(number) => MatchValue::Integer(number),
        },
        "any" => values_match(scalars(field, operand, &operand_path)?, MatchValue::Keywords, MatchValue::Integers),
        "except" => values_match(
            scalars(field, operand, &operand_path)?,
            MatchValue::ExceptKeywords,
            MatchValue::ExceptIntegers,
        ),
        _ => MatchValue::Text(
            operand
                .as_str()
                .filter(|text| !text.trim().is_empty())
                .ok_or_else(|| error(&operand_path, "expected non-empty text"))?
                .to_owned(),
        ),
    };
    Ok(on_paths(field, false, |path| Condition::matches(path, matched.clone())))
}

fn range_condition(field: &'static FilterField, value: &Value, path: &str) -> Result<Condition, FilterError> {
    if !field.kind.accepts().contains(&"range") {
        return Err(not_accepted(field, path));
    }
    let at = format!("{path}.range");
    let object = value
        .as_object()
        .filter(|object| !object.is_empty())
        .ok_or_else(|| error(&at, format!("expected some of {}", or_list(&RANGE_MEMBERS))))?;
    if let Some(other) = object.keys().find(|member| !RANGE_MEMBERS.contains(&member.as_str())) {
        return Err(error(&at, format!("unknown member {other:?}; range has {}", or_list(&RANGE_MEMBERS))));
    }
    let bound_path = |bound: &str| format!("{at}.{bound}");
    if field.kind == FieldType::Datetime {
        let time = |bound: &str| -> Result<Option<Timestamp>, FilterError> {
            object
                .get(bound)
                .map(|value| {
                    value.as_str().and_then(timestamp).ok_or_else(|| {
                        error(
                            &bound_path(bound),
                            "expected an RFC 3339 date-time such as 2026-12-01T00:00:00Z, or a date such as 2026-12-01",
                        )
                    })
                })
                .transpose()
        };
        let range = DatetimeRange {
            gt: time("gt")?,
            gte: time("gte")?,
            lt: time("lt")?,
            lte: time("lte")?,
        };
        return Ok(on_paths(field, false, |path| Condition::datetime_range(path, range)));
    }
    let number = |bound: &str| -> Result<Option<f64>, FilterError> {
        object
            .get(bound)
            .map(|value| value.as_f64().ok_or_else(|| error(&bound_path(bound), "expected a number")))
            .transpose()
    };
    let range = Range {
        gt: number("gt")?,
        gte: number("gte")?,
        lt: number("lt")?,
        lte: number("lte")?,
    };
    Ok(on_paths(field, false, |path| Condition::range(path, range)))
}

/// An RFC 3339 date-time, or a bare `YYYY-MM-DD` date read as midnight UTC, as Qdrant's own API accepts.
fn timestamp(text: &str) -> Option<Timestamp> {
    Timestamp::from_str(text).ok().or_else(|| {
        let is_date = text.len() == 10
            && text.bytes().enumerate().all(|(i, b)| {
                if i == 4 || i == 7 {
                    b == b'-'
                } else {
                    b.is_ascii_digit()
                }
            });
        is_date.then(|| Timestamp::from_str(&format!("{text}T00:00:00Z")).ok()).flatten()
    })
}

// --- The grammar as JSON Schema, for MCP clients ---

/// Restricts semantic search with Qdrant's filter structure over Laboro's field names; see
/// `laboro://docs/semantic/filtering` for the fields, the conditions each accepts and examples.
#[derive(JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "Filter")]
#[allow(dead_code)]
pub(crate) struct FilterSchema {
    /// Every condition must hold (AND).
    #[serde(default)]
    must: Vec<ConditionSchema>,
    /// At least one condition must hold (OR).
    #[serde(default)]
    should: Vec<ConditionSchema>,
    /// No condition may hold (NOT).
    #[serde(default)]
    must_not: Vec<ConditionSchema>,
    /// At least `min_count` of `conditions` must hold.
    #[serde(default)]
    #[schemars(with = "MinShouldSchema")]
    min_should: Option<MinShouldSchema>,
}

/// At least `min_count` of `conditions` must hold.
#[derive(JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "MinShould")]
#[allow(dead_code)]
struct MinShouldSchema {
    conditions: Vec<ConditionSchema>,
    #[schemars(range(min = 1))]
    min_count: u64,
}

/// A field condition (`key` with `match` or `range`), an emptiness test or a nested filter.
#[derive(JsonSchema)]
#[serde(untagged)]
#[schemars(rename = "Condition")]
#[allow(dead_code)]
enum ConditionSchema {
    Match(MatchConditionSchema),
    Range(RangeConditionSchema),
    IsEmpty(IsEmptyConditionSchema),
    Filter(FilterSchema),
}

/// The field equals a value, is one of several, none of several, or contains words.
#[derive(JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "MatchCondition")]
#[allow(dead_code)]
struct MatchConditionSchema {
    #[schemars(schema_with = "field_names")]
    key: String,
    r#match: MatchSchema,
}

/// The field lies in a range: numbers for integer fields, RFC 3339 date-times for datetime fields.
#[derive(JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "RangeCondition")]
#[allow(dead_code)]
struct RangeConditionSchema {
    #[schemars(schema_with = "field_names")]
    key: String,
    range: RangeSchema,
}

/// The field is absent or empty on the point.
#[derive(JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "IsEmptyCondition")]
#[allow(dead_code)]
struct IsEmptyConditionSchema {
    is_empty: KeySchema,
}

#[derive(JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "Key")]
#[allow(dead_code)]
struct KeySchema {
    #[schemars(schema_with = "field_names")]
    key: String,
}

#[derive(JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[schemars(rename = "Match")]
#[allow(dead_code)]
enum MatchSchema {
    /// Equals this value (a keyword list: contains it).
    Value(ScalarSchema),
    /// Equals any of these values.
    Any(Vec<ScalarSchema>),
    /// Equals none of these values.
    Except(Vec<ScalarSchema>),
    /// Full-text fields: contains every word of this text.
    Text(String),
}

#[derive(JsonSchema)]
#[serde(untagged)]
#[schemars(rename = "MatchValue")]
#[allow(dead_code)]
enum ScalarSchema {
    Keyword(String),
    Integer(i64),
    Boolean(bool),
}

#[derive(JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "Range")]
#[allow(dead_code)]
struct RangeSchema {
    #[serde(default)]
    #[schemars(with = "BoundSchema")]
    gt: Option<BoundSchema>,
    #[serde(default)]
    #[schemars(with = "BoundSchema")]
    gte: Option<BoundSchema>,
    #[serde(default)]
    #[schemars(with = "BoundSchema")]
    lt: Option<BoundSchema>,
    #[serde(default)]
    #[schemars(with = "BoundSchema")]
    lte: Option<BoundSchema>,
}

/// A number (integer fields) or an RFC 3339 date-time (datetime fields).
#[derive(JsonSchema)]
#[serde(untagged)]
#[schemars(rename = "Bound")]
#[allow(dead_code)]
enum BoundSchema {
    Number(f64),
    DateTime(String),
}

fn field_names(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let names: Vec<&str> = FIELDS.iter().map(|field| field.name).collect();
    schemars::json_schema!({"type": "string", "enum": names})
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::semantic::qdrant::{IndexKind, PAYLOAD_INDEXES};

    fn checked(value: Value) -> Filter {
        check(&value).map(|filter| filter.0).unwrap_or_else(|error| panic!("{error}"))
    }

    fn rejected(value: Value) -> FilterError {
        check(&value).expect_err("rejected")
    }

    #[test]
    fn every_field_path_is_indexed_with_the_field_type() {
        for field in FIELDS {
            for path in field.paths {
                let indexed = PAYLOAD_INDEXES.iter().find(|(indexed, _)| indexed == path).map(|(_, kind)| *kind);
                let kind = match field.kind {
                    FieldType::Keyword | FieldType::KeywordList => IndexKind::Keyword,
                    FieldType::Integer => IndexKind::Integer,
                    FieldType::Datetime => IndexKind::Datetime,
                    FieldType::FullText => IndexKind::FullText,
                };
                assert_eq!(indexed, Some(kind), "{} at {path}", field.name);
            }
        }
    }

    #[test]
    fn fields_map_to_their_payload_paths() {
        let filter = checked(json!({
            "must": [
                {"key": "collections", "match": {"value": "COLL0001"}},
                {"key": "year", "range": {"gte": 2020, "lt": 2025}},
                {"key": "creators", "match": {"text": "Lovelace"}},
                {"key": "item_type", "match": {"any": ["book", "journalArticle"]}},
                {"key": "date_added", "range": {"gte": "2026-12-01", "lt": "2027-01-01T00:00:00Z"}}
            ],
            "must_not": [{"key": "tags", "match": {"value": "survey"}}]
        }));
        let expected = Filter {
            must: vec![
                Condition::matches("zotero.parent_item.collections", "COLL0001".to_owned()),
                Condition::range(
                    "zotero.parent_item.year",
                    Range {
                        gte: Some(2020.0),
                        lt: Some(2025.0),
                        ..Range::default()
                    },
                ),
                Condition::matches_text("zotero.parent_item.creators", "Lovelace"),
                Condition::matches("zotero.parent_item.itemType", vec!["book".to_owned(), "journalArticle".to_owned()]),
                Condition::datetime_range(
                    "zotero.parent_item.dateAdded",
                    DatetimeRange {
                        gte: Some(Timestamp::date_time(2026, 12, 1, 0, 0, 0).expect("date")),
                        lt: Some(Timestamp::date_time(2027, 1, 1, 0, 0, 0).expect("date")),
                        ..DatetimeRange::default()
                    },
                ),
            ],
            must_not: vec![Condition::matches("zotero.parent_item.tags", "survey".to_owned())],
            ..Filter::default()
        };
        assert_eq!(filter, expected);
    }

    #[test]
    fn several_paths_match_on_any_and_are_empty_on_all() {
        let publication = checked(json!({"must": [{"key": "publication", "match": {"text": "vision"}}]}));
        let any = Filter::should([
            Condition::matches_text("zotero.parent_item.publicationTitle", "vision"),
            Condition::matches_text("zotero.parent_item.proceedingsTitle", "vision"),
            Condition::matches_text("zotero.parent_item.bookTitle", "vision"),
            Condition::matches_text("zotero.parent_item.repository", "vision"),
        ]);
        assert_eq!(publication.must, vec![Condition::from(any)]);
        let empty = checked(json!({"must_not": [{"is_empty": {"key": "page"}}]}));
        let all = Filter::must([Condition::is_empty("chunk.pages"), Condition::is_empty("element.page")]);
        assert_eq!(empty.must_not, vec![Condition::from(all)]);
        let except = checked(json!({"must": [{"key": "tags", "match": {"except": ["a", "b"]}}]}));
        let excepted = Condition::matches(
            "zotero.parent_item.tags",
            MatchValue::ExceptKeywords(RepeatedStrings {
                strings: vec!["a".into(), "b".into()],
            }),
        );
        assert_eq!(except.must, vec![excepted]);
        let spaced = checked(json!({"must": [{"key": "tags", "match": {"value": "machine learning"}}]}));
        let keyword = Condition::matches("zotero.parent_item.tags", MatchValue::Keyword("machine learning".into()));
        assert_eq!(spaced.must, vec![keyword], "a keyword with a space stays a keyword");
    }

    #[test]
    fn nested_filters_and_min_should_convert() {
        let filter = checked(json!({
            "should": [
                {"must": [{"key": "year", "match": {"value": 2020}}, {"key": "page", "match": {"any": [1, 2]}}]},
                {"key": "section", "match": {"text": "Results"}}
            ],
            "min_should": {"conditions": [{"key": "item_key", "match": {"value": "K"}},
                                          {"key": "title", "match": {"text": "loss"}}], "min_count": 1}
        }));
        assert_eq!(filter.should.len(), 2);
        let nested = Filter::must([
            Condition::matches("zotero.parent_item.year", 2020_i64),
            Filter::should([
                Condition::matches("chunk.pages", vec![1_i64, 2]),
                Condition::matches("element.page", vec![1_i64, 2]),
            ])
            .into(),
        ]);
        assert_eq!(filter.should[0], Condition::from(nested));
        assert_eq!(filter.min_should.map(|min| (min.conditions.len(), min.min_count)), Some((2, 1)));
        assert_eq!(checked(json!({})), Filter::default(), "an empty filter constrains nothing");
    }

    #[test]
    fn errors_name_the_position_the_field_and_what_it_accepts() {
        let text_on_year = rejected(
            json!({"must": [{"key": "tags", "match": {"value": "x"}}, {"key": "year", "match": {"text": "2020"}}]}),
        );
        assert_eq!(text_on_year.path, "filter.must[1]");
        for part in ["\"year\"", "integer", "range", "match.value"] {
            assert!(text_on_year.message.contains(part), "{text_on_year}");
        }
        let unknown = rejected(json!({"should": [{"key": "journal", "match": {"text": "x"}}]}));
        assert_eq!(unknown.path, "filter.should[0].key");
        assert!(unknown.message.contains("\"journal\"") && unknown.message.contains("publication"), "{unknown}");
        let payload_path = rejected(json!({"must": [{"key": "zotero.parent_item.year", "range": {"gte": 2020}}]}));
        assert!(payload_path.message.contains("year, date_added"), "{payload_path}");
        let bad_date = rejected(json!({"must": [{"key": "date_added", "range": {"gte": "last week"}}]}));
        assert_eq!(bad_date.path, "filter.must[0].range.gte");
        let impossible_date = rejected(json!({"must": [{"key": "date_added", "range": {"gte": "2026-13-01"}}]}));
        assert_eq!(impossible_date.path, "filter.must[0].range.gte");
        let range_on_text = rejected(json!({"must": [{"key": "title", "range": {"gte": 1}}]}));
        assert!(range_on_text.message.contains("match.text"), "{range_on_text}");
        let wrong_scalar = rejected(json!({"must": [{"key": "page", "match": {"any": [1, "2"]}}]}));
        assert_eq!(wrong_scalar.path, "filter.must[0].match.any[1]");
        let member = rejected(json!({"must": [{"key": "year", "match": {"valeu": 3}}]}));
        assert!(member.message.contains("\"valeu\""), "{member}");
        assert_eq!(rejected(json!({"filter": []})).path, "filter.filter");
        assert_eq!(rejected(json!({"must": {"key": "year"}})).path, "filter.must");
        let two = rejected(json!({"must": [{"key": "year", "match": {"value": 1}, "range": {"gte": 1}}]}));
        assert_eq!(two.path, "filter.must[0]");
        let count =
            rejected(json!({"min_should": {"conditions": [{"key": "year", "match": {"value": 1}}], "min_count": 2}}));
        assert_eq!(count.path, "filter.min_should.min_count");
    }

    #[test]
    fn depth_and_size_are_limited() {
        let leaf = json!({"key": "year", "match": {"value": 2020}});
        let three = json!({"must": [{"must": [{"must": [leaf]}]}]});
        assert!(check(&three).is_ok());
        let four = json!({"must": [{"must": [{"must": [{"must": [leaf]}]}]}]});
        let too_deep = check(&four).expect_err("four levels");
        assert_eq!(too_deep.path, "filter.must[0].must[0].must[0]");
        assert!(too_deep.message.contains(&MAX_DEPTH.to_string()), "{too_deep}");
        let many: Vec<Value> = (0..=MAX_CONDITIONS).map(|_| leaf.clone()).collect();
        let too_many = check(&json!({"should": many})).expect_err("too many");
        assert_eq!(too_many.path, format!("filter.should[{MAX_CONDITIONS}]"));
    }

    #[test]
    fn schema_members_are_the_ones_the_walker_accepts() {
        let schema = serde_json::to_value(schemars::schema_for!(FilterSchema)).expect("schema");
        let members = |definition: &Value| -> Vec<String> {
            let mut names: Vec<String> =
                definition["properties"].as_object().map(|map| map.keys().cloned().collect()).unwrap_or_default();
            names.sort();
            names
        };
        let sorted = |items: &[&str]| -> Vec<String> {
            let mut names: Vec<String> = items.iter().map(|item| (*item).to_owned()).collect();
            names.sort();
            names
        };
        assert_eq!(members(&schema), sorted(&FILTER_MEMBERS));
        assert_eq!(members(&schema["$defs"]["MinShould"]), sorted(&MIN_SHOULD_MEMBERS));
        assert_eq!(members(&schema["$defs"]["Range"]), sorted(&RANGE_MEMBERS));
        let mut matches: Vec<String> =
            schema["$defs"]["Match"]["oneOf"].as_array().into_iter().flatten().flat_map(members).collect();
        matches.sort();
        assert_eq!(matches, sorted(&MATCH_MEMBERS));
    }
}
