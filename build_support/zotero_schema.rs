//! Offline native-catalog normalization and the one curated projection registry.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{BuildResult, output};

#[derive(Clone, Debug)]
pub(crate) struct Field {
    pub(crate) wire: String,
    pub(crate) rust: String,
    pub(crate) shape: String,
    pub(crate) source: String,
}

#[derive(Debug)]
pub(crate) struct Registry {
    pub(crate) roots: BTreeMap<String, Vec<Field>>,
    records: BTreeMap<String, Value>,
    /// Native base-field concepts need not be actual item fields (e.g. medium).
    /// Preserve these associations without using them to rename source values.
    pub(crate) base_fields: BTreeMap<(String, String), String>,
}

pub(crate) struct Catalog {
    pub(crate) fields: BTreeSet<String>,
    pub(crate) base_fields: BTreeMap<(String, String), String>,
}

fn text<'a>(value: &'a Value, key: &str) -> BuildResult<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing string {key}").into())
}

/// Native field identities are retained; base-field aliases never rename wire keys.
pub(crate) fn catalog_fields(catalog: &Value) -> BuildResult<Catalog> {
    if !catalog.get("version").and_then(Value::as_u64).is_some_and(|version| version > 0) {
        return Err("Zotero catalog has no unsigned version".into());
    }
    let items = catalog["itemTypes"].as_array().ok_or("Zotero catalog has no itemTypes array")?;
    if items.is_empty() {
        return Err("Zotero catalog itemTypes is empty".into());
    }
    let mut fields = BTreeSet::new();
    let mut types = BTreeSet::new();
    let mut aliases = BTreeMap::new();
    for item in items {
        let kind = text(item, "itemType")?;
        if !types.insert(kind) {
            return Err(format!("duplicate Zotero itemType {kind}").into());
        }
        let mut local = BTreeSet::new();
        for field in item["fields"].as_array().ok_or_else(|| format!("{kind} has no fields array"))? {
            let name = text(field, "field")?;
            if !local.insert(name) {
                return Err(format!("duplicate Zotero field {kind}.{name}").into());
            }
            fields.insert(name.to_owned());
            if let Some(base) = field.get("baseField") {
                let base =
                    base.as_str().filter(|value| !value.is_empty()).ok_or("baseField is not a nonempty string")?;
                aliases.insert((kind.to_owned(), name.to_owned()), base.to_owned());
            }
        }
        let mut creators = BTreeSet::new();
        for role in item["creatorTypes"].as_array().ok_or_else(|| format!("{kind} has no creatorTypes array"))? {
            if !creators.insert(text(role, "creatorType")?) {
                return Err(format!("duplicate Zotero creator role in {kind}").into());
            }
        }
    }
    Ok(Catalog {
        fields,
        base_fields: aliases,
    })
}

pub(crate) fn normalize(catalog: &Value, overlay: &Value) -> BuildResult<Registry> {
    let Catalog {
        fields: catalog_fields,
        base_fields,
    } = catalog_fields(catalog)?;
    if overlay["version"] != 1 {
        return Err("unsupported Zotero payload overlay version".into());
    }
    let mut roots = BTreeMap::new();
    let input = overlay["roots"].as_object().ok_or("payload overlay roots missing")?;
    if input.len() != 2 || !input.contains_key("parent_item") || !input.contains_key("attachment") {
        return Err("payload overlay must have exactly parent_item and attachment roots".into());
    }
    for (root, entries) in input {
        let mut fields = Vec::new();
        let mut wires = BTreeSet::new();
        let mut members = BTreeSet::new();
        for entry in entries.as_array().ok_or("overlay root is not an array")? {
            let field = Field {
                wire: text(entry, "wire")?.into(),
                rust: text(entry, "rust")?.into(),
                shape: text(entry, "shape")?.into(),
                source: text(entry, "source")?.into(),
            };
            syn::parse_str::<syn::Ident>(&field.rust).map_err(|e| format!("invalid member {}: {e}", field.rust))?;
            if !wires.insert(field.wire.clone()) || !members.insert(field.rust.clone()) {
                return Err(format!("duplicate payload member {root}.{}", field.wire).into());
            }
            if !matches!(
                field.shape.as_str(),
                "string" | "datetime" | "u64" | "creators" | "tags" | "memberships" | "relations" | "links"
            ) {
                return Err(format!("unsupported payload shape {}", field.shape).into());
            }
            if !matches!(field.source.as_str(), "catalog" | "protocol" | "envelope" | "aggregate" | "resolved") {
                return Err(format!("unsupported payload source {}", field.source).into());
            }
            let compatible = match field.source.as_str() {
                "catalog" => field.shape == "string",
                "protocol" => matches!(field.shape.as_str(), "string" | "datetime"),
                "envelope" => matches!(
                    (field.wire.as_str(), field.shape.as_str()),
                    ("key", "string") | ("version", "u64") | ("links", "links")
                ),
                "aggregate" => matches!(field.shape.as_str(), "creators" | "tags" | "relations"),
                "resolved" => field.shape == "memberships",
                _ => false,
            };
            if !compatible {
                return Err(format!("incompatible source/shape for {root}.{}", field.wire).into());
            }
            if field.source == "catalog" && !catalog_fields.contains(&field.wire) {
                return Err(format!("approved Zotero catalog field {} is missing", field.wire).into());
            }
            fields.push(field);
        }
        roots.insert(root.clone(), fields);
    }
    let record_input = overlay["records"].as_object().ok_or("overlay records missing")?;
    if record_input.keys().map(String::as_str).collect::<BTreeSet<_>>()
        != ["CollectionMembership", "CuratedCreator", "CuratedLink", "CuratedTag"].into_iter().collect()
    {
        return Err("overlay must define exactly the four curated nested record shapes".into());
    }
    for (name, record) in record_input {
        let fields = record["fields"].as_array().ok_or_else(|| format!("{name} fields missing"))?;
        let mut wires = BTreeSet::new();
        let mut members = BTreeSet::new();
        for field in fields {
            let parts = field
                .as_array()
                .filter(|parts| parts.len() == 3)
                .ok_or_else(|| format!("{name} field must have wire/member/type"))?;
            let wire = parts[0].as_str().filter(|v| !v.is_empty()).ok_or("nested wire missing")?;
            let member = parts[1].as_str().ok_or("nested Rust member missing")?;
            syn::parse_str::<syn::Ident>(member)?;
            if !wires.insert(wire) || !members.insert(member) {
                return Err(format!("duplicate nested field in {name}").into());
            }
            if !matches!(parts[2].as_str(), Some("String" | "Option<String>" | "Option<i64>")) {
                return Err(format!("unsupported nested type in {name}.{wire}").into());
            }
        }
        for rule in ["required", "any_of"] {
            if rule == "any_of" && record.get(rule).is_none() {
                continue;
            }
            let values = record[rule]
                .as_array()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| format!("{name}.{rule} must be a nonempty field list"))?;
            for value in values {
                if !value.as_str().is_some_and(|value| wires.contains(value)) {
                    return Err(format!("unknown {name}.{rule} field {value}").into());
                }
            }
        }
    }
    let records = record_input.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    Ok(Registry {
        roots,
        records,
        base_fields,
    })
}

pub(crate) fn load(directory: &Path) -> BuildResult<Registry> {
    let body = std::fs::read(directory.join("api-schema.json"))?;
    let provenance: Value = serde_json::from_slice(&std::fs::read(directory.join("api-schema.provenance.json"))?)?;
    let catalog: Value = serde_json::from_slice(&body)?;
    if provenance["source_url"] != "https://api.zotero.org/schema"
        || provenance["schema_version"] != catalog["version"]
        || provenance["sha256"] != format!("{:x}", Sha256::digest(&body))
        || !provenance.as_object().is_some_and(|p| p.contains_key("etag"))
        || !(provenance["etag"].is_null() || provenance["etag"].as_str().is_some_and(valid_etag))
    {
        return Err("Zotero schema snapshot/provenance mismatch; run just refresh-zotero-schema".into());
    }
    let overlay: Value = serde_json::from_slice(&std::fs::read(directory.join("payload-overlay.json"))?)?;
    let registry = normalize(&catalog, &overlay)?;
    eprintln!(
        "[INFO] Validated Zotero catalog version {} ({} base-field associations)",
        catalog["version"],
        registry.base_fields.len()
    );
    Ok(registry)
}

fn valid_etag(value: &str) -> bool {
    let value = value.strip_prefix("W/").unwrap_or(value);
    value.strip_prefix('"').and_then(|value| value.strip_suffix('"')).is_some_and(|opaque| {
        opaque.chars().all(|character| {
            character == '!' || ('#'..='~').contains(&character) || ('\u{80}'..='\u{ff}').contains(&character)
        })
    })
}

/// Build a read-only item data model while leaving every write-side schema intact.
pub(crate) fn augment_openapi(spec: &mut Value, registry: &Registry) -> BuildResult<()> {
    let original = spec.clone();
    for fields in registry.roots.values() {
        for field in fields {
            let record = if field.source == "envelope" {
                "Item"
            } else {
                "ItemData"
            };
            let pointer = format!("/components/schemas/{record}/properties/{}", field.wire);
            let Some(property) = original.pointer(&pointer) else {
                if field.shape == "string" && matches!(field.source.as_str(), "catalog" | "protocol") {
                    continue;
                }
                return Err(format!("missing source {pointer} for approved payload field").into());
            };
            let expected = match field.shape.as_str() {
                "string" | "datetime" => "string",
                "u64" => "integer",
                "creators" | "tags" | "memberships" => "array",
                "relations" | "links" => "object",
                other => return Err(format!("unsupported source shape {other}").into()),
            };
            let resolved = resolve_source(property, &original).map_err(|error| format!("{pointer}: {error}"))?;
            if resolved.get("type").and_then(Value::as_str) != Some(expected)
                || (field.shape == "datetime" && resolved.get("format").and_then(Value::as_str) != Some("date-time"))
            {
                return Err(format!("source {pointer} conflicts with approved {} shape", field.shape).into());
            }
        }
    }

    let original_item_data =
        original.pointer("/components/schemas/ItemData").ok_or("OpenAPI ItemData schema missing")?.clone();
    if original.pointer("/components/schemas/Item/properties/data/$ref").and_then(Value::as_str)
        != Some("#/components/schemas/ItemData")
    {
        return Err("OpenAPI Item.data must reference the original ItemData schema before read augmentation".into());
    }
    for reserved in ["ReadItemData", "ReadTrashFlag", "ReadRelationValue", "ReadRelations"] {
        if original.pointer(&format!("/components/schemas/{reserved}")).is_some() {
            return Err(format!("OpenAPI schema {reserved} conflicts with the generated read-only Zotero model").into());
        }
    }

    // Keep ItemData as the canonical create/update input. Only this clone gets
    // the read-side source fields and operational flag.
    let mut read_item_data = original_item_data;
    let data = read_item_data
        .get_mut("properties")
        .and_then(Value::as_object_mut)
        .ok_or("OpenAPI ItemData.properties missing")?;
    for fields in registry.roots.values() {
        for field in fields.iter().filter(|f| f.source == "catalog" || (f.source == "protocol" && f.shape == "string"))
        {
            let expected = json!({"type":"string"});
            match data.get(&field.wire) {
                Some(existing) => {
                    let kind = underlying_type(existing, &original)
                        .map_err(|error| format!("OpenAPI ReadItemData.{}: {error}", field.wire))?;
                    if kind != "string" {
                        return Err(format!(
                            "OpenAPI /components/schemas/ReadItemData/properties/{} conflicts with payload string",
                            field.wire
                        )
                        .into());
                    }
                }
                None => {
                    data.insert(field.wire.clone(), expected);
                }
            }
        }
    }
    if data.get("relations") != Some(&json!({"$ref":"#/components/schemas/Relations"})) {
        return Err("unexpected cloned ItemData.relations definition".into());
    }
    data.insert("relations".into(), json!({"$ref":"#/components/schemas/ReadRelations"}));
    // Operational read metadata is deliberately not a curated payload field.
    // Current local Zotero uses booleans; accept the legacy binary integer
    // representation conservatively, without changing any write component.
    if data.contains_key("deleted") {
        return Err("ItemData.deleted now exists upstream; review the operational read projection".into());
    }
    data.insert("deleted".into(), json!({"$ref":"#/components/schemas/ReadTrashFlag"}));

    let schemas = spec
        .pointer_mut("/components/schemas")
        .and_then(Value::as_object_mut)
        .ok_or("OpenAPI components.schemas missing")?;
    schemas.insert("ReadItemData".into(), read_item_data);
    schemas.insert(
        "ReadTrashFlag".into(),
        json!({"oneOf":[{"type":"boolean"},{"type":"integer","minimum":0,"maximum":1}]}),
    );
    schemas.insert(
        "ReadRelationValue".into(),
        json!({"oneOf":[{"type":"string"},{"type":"array","items":{"type":"string"}}]}),
    );
    schemas.insert(
        "ReadRelations".into(),
        json!({"type":"object","additionalProperties":{"$ref":"#/components/schemas/ReadRelationValue"}}),
    );
    let item_data = schemas
        .get_mut("Item")
        .and_then(|item| item.get_mut("properties"))
        .and_then(|properties| properties.get_mut("data"))
        .ok_or("OpenAPI Item.data property missing")?;
    *item_data = json!({"$ref":"#/components/schemas/ReadItemData"});
    Ok(())
}

fn underlying_type<'a>(schema: &'a Value, root: &'a Value) -> BuildResult<&'a str> {
    text(resolve_source(schema, root)?, "type")
}

fn resolve_source<'a>(mut schema: &'a Value, root: &'a Value) -> BuildResult<&'a Value> {
    let mut visited = BTreeSet::new();
    loop {
        if schema.get("type").and_then(Value::as_str).is_some() {
            return Ok(schema);
        }
        let reference = text(schema, "$ref")?;
        if !visited.insert(reference) {
            return Err(format!("cyclic source schema reference {reference}").into());
        }
        let pointer =
            reference.strip_prefix('#').ok_or_else(|| format!("unsupported external source reference {reference}"))?;
        schema = root.pointer(pointer).ok_or_else(|| format!("unresolved source schema reference {reference}"))?;
    }
}

fn rust_type(shape: &str) -> BuildResult<&'static str> {
    Ok(match shape {
        "string" | "datetime" => "Option<String>",
        "u64" => "Option<u64>",
        "creators" => "Vec<CuratedCreator>",
        "tags" => "Vec<CuratedTag>",
        "memberships" => "Vec<CollectionMembership>",
        "relations" => "Vec<(String, Vec<String>)>",
        _ => return Err(format!("no Rust type for {shape}").into()),
    })
}

impl Registry {
    /// Generated concrete records have no SDK, semantic, or Qdrant dependency.
    pub(crate) fn records_source(&self) -> BuildResult<String> {
        let mut code = String::new();
        for (name, record) in &self.records {
            syn::parse_str::<syn::Ident>(name)?;
            code += &format!("#[derive(Debug,Clone,PartialEq,Eq)] pub(crate) struct {name} {{");
            let fields = record["fields"].as_array().ok_or("record fields missing")?;
            let mut insertion = String::new();
            for field in fields {
                let wire = field[0].as_str().ok_or("nested wire name missing")?;
                let member = field[1].as_str().ok_or("nested member missing")?;
                let ty = field[2].as_str().ok_or("nested type missing")?;
                syn::parse_str::<syn::Ident>(member)?;
                if !matches!(ty, "String" | "Option<String>" | "Option<i64>") {
                    return Err(format!("unsupported nested type {ty}").into());
                }
                code += &format!("pub(crate) {member}:{ty},");
                insertion += &format!("insert_value(&mut object, {wire:?}, serde_json::json!(&self.{member}));");
            }
            code += "}";
            code += &format!(
                "impl {name} {{ pub(crate) fn payload_value(&self)->Option<serde_json::Value> {{ let mut object=serde_json::Map::new(); {insertion}"
            );
            for required in record["required"].as_array().ok_or("nested required missing")? {
                let key = required.as_str().ok_or("required key invalid")?;
                code += &format!("if !object.contains_key({key:?}) {{return None;}}");
            }
            if let Some(any) = record["any_of"].as_array() {
                let conditions = any
                    .iter()
                    .map(|v| v.as_str().map(|key| format!("object.contains_key({key:?})")).ok_or("any_of key invalid"))
                    .collect::<Result<Vec<_>, _>>()?;
                code += &format!("if !({}) {{return None;}}", conditions.join("||"));
            }
            code += "Some(serde_json::Value::Object(object)) }}";
        }
        for (root, fields) in &self.roots {
            let name = if root == "parent_item" {
                "ParentPayloadFields"
            } else {
                "AttachmentPayloadFields"
            };
            code += &format!("#[derive(Debug,Clone,Default,PartialEq,Eq)] pub(crate) struct {name} {{");
            for field in fields {
                if field.shape == "links" {
                    code +=
                        "pub(crate) links_self:Option<CuratedLink>, pub(crate) links_alternate:Option<CuratedLink>,";
                } else {
                    code += &format!("pub(crate) {}:{},", field.rust, rust_type(&field.shape)?);
                }
            }
            code += "}";
            code += &format!(
                "impl {name} {{ pub(crate) fn to_payload(&self)->serde_json::Value {{ let mut object=serde_json::Map::new();"
            );
            for field in fields {
                let member = &field.rust;
                let expression = match field.shape.as_str() {
                    "string" | "datetime" | "u64" => format!("serde_json::json!(&self.{member})"),
                    "creators" => format!(
                        "serde_json::Value::Array(self.{member}.iter().filter_map(|v|v.payload_value()).collect())"
                    ),
                    "tags" => format!("tag_values(&self.{member})"),
                    "memberships" => format!("membership_values(&self.{member})"),
                    "relations" => format!("relation_values(&self.{member})"),
                    "links" => "link_values(self.links_self.as_ref(),self.links_alternate.as_ref())".into(),
                    other => return Err(format!("unsupported serialization shape {other}").into()),
                };
                code += &format!("insert_value(&mut object,{:?},{expression});", field.wire);
            }
            code += "serde_json::Value::Object(object) }}";
        }
        Ok(code)
    }

    pub(crate) fn write_records(&self, destination: &Path) -> BuildResult<()> {
        let source = self.records_source()?;
        output::write_generated_file(syn::parse_file(&source)?, destination, "curated Zotero records")
    }

    /// Resolve SDK identifiers from actual serde names, including acronyms and
    /// Rust keywords, rather than maintaining a second generator naming scheme.
    pub(crate) fn adapters_source(&self, sdk_source: &str) -> BuildResult<String> {
        let syntax = syn::parse_file(sdk_source)?;
        let item_data_type = sdk_member_type(&syntax.items, "Item", "data")?;
        let mut code = String::new();
        for (root, fields) in &self.roots {
            let (function, record) = if root == "parent_item" {
                ("project_parent_fields", "ParentPayloadFields")
            } else {
                ("project_attachment_fields", "AttachmentPayloadFields")
            };
            code += &format!(
                "pub(crate) fn {function}(item:&types::Item)->Result<{record},IndexingSourceError>{{ let version=validate_item(item)?; Ok({record}{{"
            );
            for field in fields {
                let expression = match field.shape.as_str() {
                    "string" => {
                        if field.source == "envelope" {
                            let (member, _) = sdk_member(&syntax.items, "Item", &field.wire)?;
                            format!("Some(item.{member}.clone())")
                        } else {
                            let (member, optional) = sdk_member(&syntax.items, &item_data_type, &field.wire)?;
                            if optional {
                                format!("item.data.{member}.clone()")
                            } else {
                                format!("Some(item.data.{member}.clone())")
                            }
                        }
                    }
                    "u64" => "Some(version)".into(),
                    "datetime" => {
                        let (member, _) = sdk_member(&syntax.items, &item_data_type, &field.wire)?;
                        format!("item.data.{member}.map(zotero_datetime)")
                    }
                    "creators" => {
                        let (member, _) = sdk_member(&syntax.items, &item_data_type, &field.wire)?;
                        let fields = self.record_adapter(&syntax, "CuratedCreator", "Creator")?;
                        format!("item.data.{member}.iter().map(|value|CuratedCreator{{{fields}}}).collect()")
                    }
                    "tags" => {
                        let (member, _) = sdk_member(&syntax.items, &item_data_type, &field.wire)?;
                        let fields = self.record_adapter(&syntax, "CuratedTag", "Tag")?;
                        format!("item.data.{member}.iter().map(|value|CuratedTag{{{fields}}}).collect()")
                    }
                    "memberships" => {
                        sdk_member(&syntax.items, &item_data_type, &field.wire)?;
                        "Vec::new()".into()
                    }
                    "relations" => {
                        let (member, _) = sdk_member(&syntax.items, &item_data_type, &field.wire)?;
                        format!(
                            "item.data.{member}.as_ref().map(|relations|relations.0.iter().map(|(key,value)|(key.clone(),read_relation_targets(value))).collect()).unwrap_or_default()"
                        )
                    }
                    "links" => {
                        let (member, _) = sdk_member(&syntax.items, "Item", "links")?;
                        let link_fields = self.record_adapter(&syntax, "CuratedLink", "Link")?;
                        for relation in ["self", "alternate"] {
                            // Resolve the links wrapper via the generated Item.links type.
                            let wrapper = sdk_member_type(&syntax.items, "Item", "links")?;
                            let (link_member, _) = sdk_member(&syntax.items, &wrapper, relation)?;
                            code += &format!(
                                "links_{relation}:item.{member}.as_ref().and_then(|links|links.{link_member}.as_ref()).map(|value|CuratedLink{{{link_fields}}}),"
                            );
                        }
                        continue;
                    }
                    other => return Err(format!("unsupported source shape {other}").into()),
                };
                code += &format!("{}:{expression},", field.rust);
            }
            code += "})}";
        }
        // The read-only union is generated, not assumed to share the write map.
        let enumeration =
            find_enum(&syntax.items, "ReadRelationValue").ok_or("generated ReadRelationValue enum missing")?;
        code += "fn read_relation_targets(value:&types::ReadRelationValue)->Vec<String>{match value{";
        for variant in &enumeration.variants {
            let syn::Fields::Unnamed(fields) = &variant.fields else {
                return Err("unsupported ReadRelationValue variant shape".into());
            };
            if fields.unnamed.len() != 1 {
                return Err("unsupported relation tuple width".into());
            }
            let ty = &fields.unnamed[0].ty;
            let result = if type_last_name(ty).as_deref() == Some("String") {
                "vec![value.clone()]"
            } else if type_last_name(ty).as_deref() == Some("Vec") {
                "value.clone()"
            } else {
                return Err("unsupported relation value type".into());
            };
            code += &format!("types::ReadRelationValue::{}(value)=>{result},", variant.ident);
        }
        code += "}}";
        Ok(code)
    }

    fn record_adapter(&self, syntax: &syn::File, record: &str, source: &str) -> BuildResult<String> {
        let fields = self.records.get(record).and_then(|v| v["fields"].as_array()).ok_or("nested record missing")?;
        let mut code = String::new();
        for field in fields {
            let wire = field[0].as_str().ok_or("nested wire missing")?;
            let member = field[1].as_str().ok_or("nested member missing")?;
            let (source_member, optional) = sdk_member(&syntax.items, source, wire)?;
            let scalar = sdk_member_type(&syntax.items, source, wire)?;
            let expected = field[2].as_str().ok_or("nested type missing")?;
            let actual = if optional {
                format!("Option<{scalar}>")
            } else {
                scalar
            };
            if actual != expected {
                return Err(format!("generated SDK {source}.{wire} type {actual} conflicts with curated {record}.{member} type {expected}").into());
            }
            let expression = if field[2] == "Option<i64>" {
                format!("value.{source_member}")
            } else {
                format!("value.{source_member}.clone()")
            };
            code += &format!("{member}:{expression},");
        }
        Ok(code)
    }

    pub(crate) fn write_adapters(&self, sdk: &Path, destination: &Path) -> BuildResult<()> {
        let source = self.adapters_source(&std::fs::read_to_string(sdk)?)?;
        output::write_generated_file(syn::parse_file(&source)?, destination, "curated Zotero adapters")
    }
}

fn find_struct<'a>(items: &'a [syn::Item], name: &str) -> Option<&'a syn::ItemStruct> {
    sdk_types(items)?.iter().find_map(|item| match item {
        syn::Item::Struct(value) if value.ident == name => Some(value),
        _ => None,
    })
}

fn find_enum<'a>(items: &'a [syn::Item], name: &str) -> Option<&'a syn::ItemEnum> {
    sdk_types(items)?.iter().find_map(|item| match item {
        syn::Item::Enum(value) if value.ident == name => Some(value),
        _ => None,
    })
}

/// Progenitor's public data namespace, not same-named builder records.
fn sdk_types(items: &[syn::Item]) -> Option<&[syn::Item]> {
    items.iter().find_map(|item| match item {
        syn::Item::Mod(module) if module.ident == "types" => module.content.as_ref().map(|(_, items)| items.as_slice()),
        _ => None,
    })
}

fn wire_name(field: &syn::Field) -> BuildResult<String> {
    for attribute in field.attrs.iter().filter(|a| a.path().is_ident("serde")) {
        let options =
            attribute.parse_args_with(syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated)?;
        for option in options {
            if let syn::Meta::NameValue(value) = option
                && value.path.is_ident("rename")
                && let syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(name),
                    ..
                }) = value.value
            {
                return Ok(name.value());
            }
        }
    }
    Ok(field.ident.as_ref().ok_or("unnamed SDK member")?.to_string().trim_start_matches("r#").into())
}

fn sdk_field<'a>(items: &'a [syn::Item], record: &str, wire: &str) -> BuildResult<&'a syn::Field> {
    let structure = find_struct(items, record).ok_or_else(|| format!("generated SDK struct {record} missing"))?;
    let mut matched = Vec::new();
    for field in &structure.fields {
        if wire_name(field)? == wire {
            matched.push(field);
        }
    }
    if matched.len() != 1 {
        return Err(format!("generated SDK {record}.{wire} missing or ambiguous").into());
    }
    Ok(matched[0])
}

fn sdk_member(items: &[syn::Item], record: &str, wire: &str) -> BuildResult<(String, bool)> {
    let field = sdk_field(items, record, wire)?;
    Ok((
        field.ident.as_ref().ok_or("unnamed SDK member")?.to_string(),
        type_last_name(&field.ty).as_deref() == Some("Option"),
    ))
}

fn type_last_name(ty: &syn::Type) -> Option<String> {
    let syn::Type::Path(path) = ty else {
        return None;
    };
    path.path.segments.last().map(|s| s.ident.to_string())
}

fn sdk_member_type(items: &[syn::Item], record: &str, wire: &str) -> BuildResult<String> {
    let field = sdk_field(items, record, wire)?;
    let syn::Type::Path(path) = &field.ty else {
        return Err("SDK member not a path type".into());
    };
    let segment = path.path.segments.last().ok_or("SDK path empty")?;
    if segment.ident == "Option" {
        let syn::PathArguments::AngleBracketed(arguments) = &segment.arguments else {
            return Err("Option arguments missing".into());
        };
        if let Some(syn::GenericArgument::Type(inner)) = arguments.args.first() {
            return type_last_name(inner).ok_or_else(|| "SDK inner type missing".into());
        }
    }
    Ok(segment.ident.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_codegen_uses_serde_wire_names_not_identifier_guesses() {
        let syntax = syn::parse_file(
            r#"
            mod types {
                struct ItemData {
                    #[serde(rename="DOI", default)] arbitrary_acronym: Option<String>,
                    #[serde(rename="type")] type_: String,
                }
            }
        "#,
        )
        .expect("syntax");
        assert_eq!(sdk_member(&syntax.items, "ItemData", "DOI").expect("DOI"), ("arbitrary_acronym".into(), true));
        assert_eq!(sdk_member(&syntax.items, "ItemData", "type").expect("keyword"), ("type_".into(), false));
        assert!(
            sdk_member(&syntax.items, "ItemData", "missing")
                .expect_err("missing")
                .to_string()
                .contains("ItemData.missing")
        );
    }

    #[test]
    fn schema_codegen_read_adapter_uses_the_generated_item_data_type() {
        let registry = Registry {
            roots: BTreeMap::from([(
                "parent_item".to_owned(),
                vec![Field {
                    wire: "title".to_owned(),
                    rust: "title".to_owned(),
                    shape: "string".to_owned(),
                    source: "catalog".to_owned(),
                }],
            )]),
            records: BTreeMap::new(),
            base_fields: BTreeMap::new(),
        };
        let sdk = r#"
            mod types {
                struct Item { data: ReadItemData }
                struct ReadItemData { #[serde(rename = "title")] title: Option<String> }
                enum ReadRelationValue { Text(String), Texts(Vec<String>) }
            }
        "#;

        let generated = registry.adapters_source(sdk).expect("read adapter source");
        assert!(generated.contains("item.data.title.clone()"), "{generated}");
        assert!(!generated.contains("ItemData.title"), "read adapter must follow Item.data's generated type");
    }

    #[test]
    fn schema_codegen_resolves_source_types_and_rejects_bad_references() {
        let root = json!({"components":{"schemas":{"WireString":{"type":"string"},"Loop":{"$ref":"#/components/schemas/Loop"}}}});
        assert_eq!(
            underlying_type(&json!({"$ref":"#/components/schemas/WireString"}), &root).expect("string"),
            "string"
        );
        assert!(underlying_type(&json!({"$ref":"#/components/schemas/Loop"}), &root).is_err());
        assert!(underlying_type(&json!({"$ref":"#/components/schemas/Missing"}), &root).is_err());
    }

    #[test]
    fn schema_codegen_etags_match_http_wire_syntax() {
        for etag in ["\"value\"", "W/\"weak\"", "\"\"", "\"\u{e9}\""] {
            assert!(valid_etag(etag), "{etag:?}");
        }
        for etag in ["value", "", " \"value\"", "w/\"value\"", "\"a\"b\"", "\"\n\"", "\"\u{7f}\"", "\"\u{100}\""] {
            assert!(!valid_etag(etag), "{etag:?}");
        }
    }
}
