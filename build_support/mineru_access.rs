//! Generate schema-aligned accessors for the Typify MinerU types.
//!
//! The composed schema determines the source members to visit. The `syn` tree
//! produced by Typify supplies the Rust enum/field names and Serde wire names;
//! there is deliberately no second table of MinerU variants or Rust names.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use syn::parse::Parse;
use syn::{Fields, Item, ItemEnum, ItemStruct, LitStr, Type};

use crate::build_support::BuildResult;

/// Generate provider-local accessors from the same composed schema and Typify
/// syntax tree used for the parser itself.
pub(crate) fn generate_access(schema: &Value, generated: &syn::File) -> BuildResult<syn::File> {
    let definitions = schema
        .get("definitions")
        .and_then(Value::as_object)
        .ok_or("composed MinerU schema has no definitions object")?;
    let root_ref = schema
        .get("items")
        .and_then(|pages| pages.get("items"))
        .and_then(|element| element.get("$ref"))
        .and_then(Value::as_str)
        .ok_or("composed MinerU schema has no page-item reference")?;
    let root_name = reference_name(root_ref, "#/items/items/$ref")?;
    let root_schema = definitions
        .get(root_name)
        .ok_or_else(|| format!("composed MinerU root reference {root_ref:?} is unresolved"))?;
    let variants = root_schema
        .get("oneOf")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("composed MinerU root {root_ref:?} is not a oneOf schema"))?;
    if variants.is_empty() {
        return Err(format!("composed MinerU root {root_ref:?} has no variants").into());
    }

    let mut schema_variants = BTreeMap::new();
    for (index, variant) in variants.iter().enumerate() {
        let schema_path = format!("{root_ref}/oneOf/{index}");
        let tag = outer_tag(variant, &schema_path)?;
        if schema_variants.insert(tag.clone(), (variant, schema_path.clone())).is_some() {
            return Err(format!("{schema_path}: duplicate outer discriminator {tag:?}").into());
        }
    }

    let root_enum = find_root_enum(generated, &schema_variants)?;
    let root_ident = root_enum.ident.to_string();
    let rust_variants = enum_variants(root_enum)?;
    let mut kinds = Vec::new();
    let mut bboxes = Vec::new();
    let mut content_views = Vec::new();
    let mut nested_visitors = Vec::new();
    let mut visitor_generator = VisitorGenerator::new(schema, generated);

    for (tag, (variant_schema, schema_path)) in &schema_variants {
        let rust_variant = rust_variants
            .get(tag)
            .ok_or_else(|| format!("{schema_path}: Typify enum has no Serde variant for {tag:?}"))?;
        let fields = named_fields(&rust_variant.fields, schema_path)?;
        let field_map = wire_named_fields(fields, schema_path)?;
        let bbox_field = field_map
            .get("bbox")
            .ok_or_else(|| format!("{schema_path}: generated variant has no Serde field named bbox"))?;
        let content_field = field_map
            .get("content")
            .ok_or_else(|| format!("{schema_path}: generated variant has no Serde field named content"))?;

        let properties = variant_schema
            .get("properties")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("{schema_path}: schema variant has no properties object"))?;
        let expected_fields: BTreeSet<&str> =
            properties.keys().map(String::as_str).filter(|name| *name != "type").collect();
        let actual_fields: BTreeSet<&str> = field_map.keys().map(String::as_str).collect();
        if expected_fields != actual_fields {
            return Err(format!(
                "{schema_path}: outer schema/Rust field coverage mismatch: schema={expected_fields:?}, Rust={actual_fields:?}"
            )
            .into());
        }
        let required = schema_required(variant_schema, schema_path)?;
        for (wire_name, field) in &field_map {
            let field_schema = properties
                .get(wire_name)
                .ok_or_else(|| format!("{schema_path}/properties/{wire_name}: schema field is missing"))?;
            let resolved = visitor_generator
                .resolve_schema(field_schema, &format!("{schema_path}/properties/{wire_name}"))?
                .clone();
            validate_optional_wrapper(
                &resolved,
                field_schema,
                field,
                required.contains(wire_name),
                &format!("{schema_path}/properties/{wire_name}"),
            )?;
        }
        let bbox_schema =
            properties.get("bbox").ok_or_else(|| format!("{schema_path}/properties: bbox schema is missing"))?;
        ensure_optional_bbox_schema(bbox_schema, schema_path)?;
        if variant_schema
            .get("required")
            .and_then(Value::as_array)
            .is_some_and(|required| required.iter().any(|name| name.as_str() == Some("bbox")))
        {
            return Err(format!("{schema_path}/required: bbox must be optional in the composed schema").into());
        }
        ensure_optional_vec_i64(&bbox_field.ty, &format!("{schema_path}/properties/bbox"))?;
        let content_schema =
            properties.get("content").ok_or_else(|| format!("{schema_path}/properties: content schema is missing"))?;

        let variant_ident = rust_variant.ident.to_string();
        let bbox_ident = bbox_field.ident.as_ref().ok_or_else(|| format!("{schema_path}: bbox field is not named"))?;
        let content_ident =
            content_field.ident.as_ref().ok_or_else(|| format!("{schema_path}: content field is not named"))?;
        kinds.push(format!("Self::{variant_ident} {{ .. }} => {tag:?}"));
        bboxes.push(format!("Self::{variant_ident} {{ {bbox_ident}, .. }} => {bbox_ident}.as_deref()"));
        content_views.push(format!("Self::{variant_ident} {{ {content_ident}, .. }} => {content_ident}"));

        let visit = visitor_generator.visit_schema(
            content_schema,
            &content_field.ty,
            "__content",
            None,
            &format!("{schema_path}/properties/content"),
        )?;
        nested_visitors.push(format!(
            "Self::{variant_ident} {{ {content_ident}: __content, .. }} => {{ let __types = &mut __types; {visit} }}"
        ));
    }

    let rust_tags: BTreeSet<&str> = rust_variants.keys().map(String::as_str).collect();
    let schema_tags: BTreeSet<&str> = schema_variants.keys().map(String::as_str).collect();
    if rust_tags != schema_tags {
        return Err(format!(
            "composed outer discriminator coverage mismatch: schema={schema_tags:?}, Typify={rust_tags:?}"
        )
        .into());
    }

    let mut source = format!(
        "impl {root_ident} {{\n\
         pub(crate) fn kind(&self) -> &'static str {{ match self {{ {} }} }}\n\
         pub(crate) fn bbox_coords(&self) -> ::std::option::Option<&[i64]> {{ match self {{ {} }} }}\n\
         pub(crate) fn content_view(&self) -> &dyn super::elements::MineruElement {{ match self {{ {} }} }}\n\
         pub(crate) fn nested_types(&self) -> ::std::vec::Vec<::std::string::String> {{\n\
             let mut __types = ::std::vec::Vec::new();\n\
             match self {{ {} }}\n\
             __types\n\
         }}\n\
         }}\n",
        kinds.join(", "),
        bboxes.join(", "),
        content_views.join(", "),
        nested_visitors.join(", "),
    );
    source.push_str(
        "fn __push_mineru_content_type(types: &mut ::std::vec::Vec<::std::string::String>, value: &str) {\n\
             if !types.iter().any(|seen| seen.as_str() == value) { types.push(value.to_owned()); }\n\
         }\n\
         fn __visit_unconstrained_mineru_value(value: &::serde_json::Value, types: &mut ::std::vec::Vec<::std::string::String>) {\n\
             match value {\n\
                 ::serde_json::Value::Object(object) => {\n\
                     if let Some(::serde_json::Value::String(value)) = object.get(\"type\") { __push_mineru_content_type(types, value); }\n\
                     let mut keys: ::std::vec::Vec<&::std::string::String> = object.keys().collect();\n\
                      keys.sort();\n\
                     for key in keys { if key != \"type\" { if let Some(child) = object.get(key) { __visit_unconstrained_mineru_value(child, types); } } }\n\
                 }\n\
                 ::serde_json::Value::Array(values) => for child in values { __visit_unconstrained_mineru_value(child, types); },\n\
                 _ => {}\n\
             }\n\
         }\n",
    );
    for helper in visitor_generator.helpers.values() {
        source.push_str(helper);
        source.push('\n');
    }
    syn::parse_file(&source).map_err(|error| format!("generated MinerU access source is invalid Rust: {error}").into())
}

fn find_root_enum<'a>(
    generated: &'a syn::File,
    schema_variants: &BTreeMap<String, (&Value, String)>,
) -> BuildResult<&'a ItemEnum> {
    let wanted: BTreeSet<&str> = schema_variants.keys().map(String::as_str).collect();
    let mut matches = Vec::new();
    for item in &generated.items {
        let Item::Enum(item_enum) = item else {
            continue;
        };
        if serde_tag(&item_enum.attrs)?.as_deref() != Some("type") {
            continue;
        }
        let names = enum_variants(item_enum)?;
        let actual: BTreeSet<&str> = names.keys().map(String::as_str).collect();
        if actual == wanted {
            matches.push(item_enum);
        }
    }
    match matches.as_slice() {
        [item_enum] => Ok(*item_enum),
        [] => Err(format!("Typify syntax has no internally tagged enum covering outer values {wanted:?}").into()),
        _ => Err(format!("Typify syntax has ambiguous internally tagged enums for outer values {wanted:?}").into()),
    }
}

fn enum_variants(item_enum: &ItemEnum) -> BuildResult<BTreeMap<String, &syn::Variant>> {
    let mut variants = BTreeMap::new();
    for variant in &item_enum.variants {
        let wire_name = serde_rename(&variant.attrs)?.ok_or_else(|| {
            format!("generated enum {} variant {} lacks an explicit Serde rename", item_enum.ident, variant.ident)
        })?;
        if variants.insert(wire_name.clone(), variant).is_some() {
            return Err(format!("generated enum {} has duplicate Serde variant {wire_name:?}", item_enum.ident).into());
        }
    }
    Ok(variants)
}

fn outer_tag(variant: &Value, path: &str) -> BuildResult<String> {
    let values = variant
        .get("properties")
        .and_then(|properties| properties.get("type"))
        .and_then(|discriminator| discriminator.get("enum"))
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{path}/properties/type: expected a single-value enum"))?;
    if values.len() != 1 {
        return Err(format!("{path}/properties/type: expected exactly one outer discriminator value").into());
    }
    values[0]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{path}/properties/type: discriminator value is not a string").into())
}

fn named_fields<'a>(fields: &'a Fields, path: &str) -> BuildResult<&'a syn::FieldsNamed> {
    match fields {
        Fields::Named(fields) => Ok(fields),
        _ => Err(format!("{path}: generated outer enum variant must have named fields").into()),
    }
}

fn wire_named_fields<'a>(fields: &'a syn::FieldsNamed, path: &str) -> BuildResult<BTreeMap<String, &'a syn::Field>> {
    let mut mapped = BTreeMap::new();
    for field in &fields.named {
        let field_name =
            field.ident.as_ref().ok_or_else(|| format!("{path}: generated field has no Rust identifier"))?;
        let wire_name = serde_rename(&field.attrs)?.unwrap_or_else(|| field_name.to_string());
        if mapped.insert(wire_name.clone(), field).is_some() {
            return Err(format!("{path}: generated fields have duplicate Serde name {wire_name:?}").into());
        }
    }
    Ok(mapped)
}

fn ensure_optional_bbox_schema(schema: &Value, path: &str) -> BuildResult<()> {
    let expected = serde_json::json!({ "type": ["array", "null"], "items": { "type": "integer" } });
    if schema != &expected {
        return Err(format!("{path}/properties/bbox: expected exactly {expected}, found {schema}").into());
    }
    Ok(())
}

fn ensure_optional_vec_i64(ty: &Type, path: &str) -> BuildResult<()> {
    let inner = generic_type(ty, "Option").ok_or_else(|| format!("{path}: Typify bbox type is not Option<T>"))?;
    let item = generic_type(inner, "Vec").ok_or_else(|| format!("{path}: Typify bbox type is not Vec<i64>"))?;
    if type_ident(item).as_deref() != Some("i64") {
        return Err(format!("{path}: Typify bbox coordinate type is not i64").into());
    }
    Ok(())
}

fn schema_required(schema: &Value, path: &str) -> BuildResult<BTreeSet<String>> {
    let Some(required) = schema.get("required") else {
        return Ok(BTreeSet::new());
    };
    let required =
        required.as_array().ok_or_else(|| format!("{path}/required: expected an array of property names"))?;
    let mut names = BTreeSet::new();
    for name in required {
        let name = name.as_str().ok_or_else(|| format!("{path}/required: property name is not a string"))?;
        names.insert(name.to_owned());
    }
    Ok(names)
}

fn validate_optional_wrapper(
    schema: &Value,
    schema_node: &Value,
    field: &syn::Field,
    required: bool,
    path: &str,
) -> BuildResult<()> {
    let nullable = schema
        .get("type")
        .and_then(Value::as_array)
        .is_some_and(|types| types.iter().any(|kind| kind.as_str() == Some("null")));
    let actual_option = generic_type(&field.ty, "Option").is_some();
    let serde_default = has_serde_default(&field.attrs, path)?;

    if required {
        if actual_option != nullable {
            return Err(format!(
                "{path}: required/nullability ({required}, {nullable}) disagrees with Typify Option wrapper ({actual_option})"
            )
            .into());
        }
        if serde_default {
            return Err(format!("{path}: required schema member unexpectedly has #[serde(default)]").into());
        }
        return Ok(());
    }

    validate_optional_schema_default(schema, schema_node, path)?;
    if nullable {
        if !actual_option {
            return Err(format!("{path}: nullable schema member must map to Typify Option<T>").into());
        }
        return Ok(());
    }
    if actual_option {
        return Ok(());
    }

    if generic_type(&field.ty, "Vec").is_some() {
        if schema_kind(schema, path)? != Some("array") {
            return Err(format!("{path}: generated Vec does not correspond to a schema array").into());
        }
        if !serde_default {
            return Err(
                format!("{path}: optional Vec<T> must use Serde's empty #[serde(default)] representation").into()
            );
        }
        return Ok(());
    }

    Err(format!(
        "{path}: optional nonnullable member must map to Option<T> or a defaulted empty Vec<T>; Typify emitted neither"
    )
    .into())
}

fn has_serde_default(attrs: &[syn::Attribute], path: &str) -> BuildResult<bool> {
    let mut has_default = false;
    let mut has_custom_default = false;
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("default") {
                if meta.input.peek(syn::Token![=]) {
                    has_custom_default = true;
                    consume_serde_meta(meta)?;
                } else {
                    has_default = true;
                }
            } else {
                consume_serde_meta(meta)?;
            }
            Ok(())
        })?;
    }
    if has_custom_default {
        return Err(format!("{path}: custom Serde default cannot be verified as an empty source collection").into());
    }
    Ok(has_default)
}

fn validate_optional_schema_default(schema: &Value, schema_node: &Value, path: &str) -> BuildResult<()> {
    let Some(default) = schema_node.get("default").or_else(|| schema.get("default")) else {
        return Ok(());
    };
    let empty_collection = match schema_kind(schema, path)? {
        Some("array") => default.as_array().is_some_and(Vec::is_empty),
        _ => false,
    };
    let explicit_null = schema
        .get("type")
        .and_then(Value::as_array)
        .is_some_and(|types| types.iter().any(|kind| kind.as_str() == Some("null")))
        && default.is_null();
    if !empty_collection && !explicit_null {
        return Err(format!(
            "{path}: optional schema default must be an empty array or explicit null; nonempty defaults could fabricate source facts"
        )
        .into());
    }
    Ok(())
}

fn generic_type<'a>(ty: &'a Type, wrapper: &str) -> Option<&'a Type> {
    let Type::Path(path) = ty else {
        return None;
    };
    let segment = path.path.segments.last()?;
    if segment.ident != wrapper {
        return None;
    }
    let syn::PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        return None;
    };
    arguments.args.iter().find_map(|argument| match argument {
        syn::GenericArgument::Type(inner) => Some(inner),
        _ => None,
    })
}

fn type_ident(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(path) => path.path.segments.last().map(|segment| segment.ident.to_string()),
        _ => None,
    }
}

fn serde_tag(attrs: &[syn::Attribute]) -> BuildResult<Option<String>> {
    let mut tag = None;
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("tag") {
                let literal: LitStr = meta.value()?.parse()?;
                tag = Some(literal.value());
            } else {
                consume_serde_meta(meta)?;
            }
            Ok(())
        })?;
    }
    Ok(tag)
}

/// Resolve the value used by Serde when decoding an enum variant. The
/// generator intentionally requires explicit names rather than guessing a
/// rename from a Rust identifier.
fn serde_rename(attrs: &[syn::Attribute]) -> BuildResult<Option<String>> {
    let mut rename = None;
    let mut deserialize_name = None;
    let mut serialize_name = None;
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename") {
                if meta.input.peek(syn::Token![=]) {
                    let literal: LitStr = meta.value()?.parse()?;
                    rename = Some(literal.value());
                } else if meta.input.peek(syn::token::Paren) {
                    meta.parse_nested_meta(|nested| {
                        if nested.path.is_ident("deserialize") {
                            let literal: LitStr = nested.value()?.parse()?;
                            deserialize_name = Some(literal.value());
                        } else if nested.path.is_ident("serialize") {
                            let literal: LitStr = nested.value()?.parse()?;
                            serialize_name = Some(literal.value());
                        } else {
                            consume_serde_meta(nested)?;
                        }
                        Ok(())
                    })?;
                } else {
                    consume_serde_meta(meta)?;
                }
            } else {
                consume_serde_meta(meta)?;
            }
            Ok(())
        })?;
    }
    Ok(deserialize_name.or(rename).or(serialize_name))
}

fn consume_serde_meta(meta: syn::meta::ParseNestedMeta<'_>) -> syn::Result<()> {
    if meta.input.peek(syn::Token![=]) {
        let _: syn::Expr = meta.value()?.parse()?;
    } else if meta.input.peek(syn::token::Paren) {
        let content;
        syn::parenthesized!(content in meta.input);
        let _: syn::punctuated::Punctuated<syn::Meta, syn::Token![,]> =
            content.parse_terminated(syn::Meta::parse, syn::Token![,])?;
    }
    Ok(())
}

struct VisitorGenerator<'a> {
    schema: &'a Value,
    generated: &'a syn::File,
    helpers: BTreeMap<String, String>,
    helper_schemas: BTreeMap<String, String>,
    active: Vec<String>,
}

impl<'a> VisitorGenerator<'a> {
    fn new(schema: &'a Value, generated: &'a syn::File) -> Self {
        Self {
            schema,
            generated,
            helpers: BTreeMap::new(),
            helper_schemas: BTreeMap::new(),
            active: Vec::new(),
        }
    }

    fn visit_schema(
        &mut self,
        schema_node: &Value,
        ty: &Type,
        expression: &str,
        property_name: Option<&str>,
        path: &str,
    ) -> BuildResult<String> {
        let resolved = self.resolve_schema(schema_node, path)?.clone();
        let unconstrained = schema_node.as_object().is_some_and(serde_json::Map::is_empty);
        if property_name == Some("type") && !unconstrained && schema_kind(&resolved, path)? != Some("string") {
            return Ok(String::new());
        }
        if let Some(inner) = generic_type(ty, "Option") {
            let body = self.visit_schema(schema_node, inner, "__optional_value", property_name, path)?;
            if body.is_empty() {
                return Ok(String::new());
            }
            return Ok(format!("if let Some(__optional_value) = {expression} {{ {body} }}"));
        }
        if let Some(item_type) = generic_type(ty, "Vec") {
            let resolved = self.resolve_schema(schema_node, path)?.clone();
            let kind = schema_kind(&resolved, path)?;
            if kind != Some("array") {
                return Err(format!("{path}: generated Vec does not correspond to a schema array").into());
            }
            let item_schema = resolved.get("items").ok_or_else(|| format!("{path}: array schema is missing items"))?;
            let body = self.visit_schema(item_schema, item_type, "__array_item", None, &format!("{path}/items"))?;
            if body.is_empty() {
                return Ok(String::new());
            }
            return Ok(format!("for __array_item in {expression} {{ {body} }}"));
        }

        if unconstrained {
            ensure_json_value(ty, path)?;
            if property_name == Some("type") {
                return Ok(format!(
                    "if let ::serde_json::Value::String(__type_value) = {expression} {{ __push_mineru_content_type(__types, __type_value); }}"
                ));
            }
            return Ok(format!("__visit_unconstrained_mineru_value({expression}, __types);"));
        }

        if property_name == Some("type") {
            match schema_kind(&resolved, path)? {
                Some("string") => {
                    if resolved.get("enum").is_some() {
                        return self.visit_string_enum(&resolved, ty, expression, path);
                    }
                    ensure_string_type(ty, path)?;
                    return Ok(format!("__push_mineru_content_type(__types, {expression}.as_str());"));
                }
                Some(_) | None => return Ok(String::new()),
            }
        }

        match schema_kind(&resolved, path)? {
            Some("array") => {
                let item_schema =
                    resolved.get("items").ok_or_else(|| format!("{path}: array schema is missing items"))?;
                let item_type = generic_type(ty, "Vec")
                    .ok_or_else(|| format!("{path}: schema array does not map to a generated Vec"))?;
                let body = self.visit_schema(item_schema, item_type, "__array_item", None, &format!("{path}/items"))?;
                if body.is_empty() {
                    Ok(String::new())
                } else {
                    Ok(format!("for __array_item in {expression} {{ {body} }}"))
                }
            }
            Some("object") => match self.ensure_struct_helper(&resolved, schema_node, ty, path)? {
                Some(helper) => Ok(format!("{helper}({expression}, __types);")),
                None => Ok(String::new()),
            },
            Some("string") if resolved.get("enum").is_some() => {
                // Enum-valued fields other than the exact `type` discriminator
                // are schema facts such as table_type; they are not labels.
                self.validate_string_enum(&resolved, ty, path)?;
                Ok(String::new())
            }
            Some("string") => {
                ensure_string_type(ty, path)?;
                Ok(String::new())
            }
            Some("integer") => {
                ensure_primitive_type(ty, "i64", path)?;
                Ok(String::new())
            }
            Some("number") => {
                ensure_primitive_type(ty, "f64", path)?;
                Ok(String::new())
            }
            Some("boolean") => {
                ensure_primitive_type(ty, "bool", path)?;
                Ok(String::new())
            }
            Some("null") => {
                Err(format!("{path}: standalone null members are not supported by generated access").into())
            }
            None => Err(format!("{path}: unsupported schema shape for generated access").into()),
            Some(other) => Err(format!("{path}: unsupported schema type {other:?} for nested access").into()),
        }
    }

    fn resolve_schema<'b>(&'b self, schema_node: &'b Value, path: &str) -> BuildResult<&'b Value> {
        let mut current = schema_node;
        let mut visited = BTreeSet::new();
        loop {
            let Some(reference) = current.get("$ref").and_then(Value::as_str) else {
                return Ok(current);
            };
            if !visited.insert(reference.to_owned()) {
                return Err(format!("{path}: cyclic schema reference {reference:?}").into());
            }
            let name = reference_name(reference, path)?;
            current = self
                .schema
                .get("definitions")
                .and_then(Value::as_object)
                .and_then(|definitions| definitions.get(name))
                .ok_or_else(|| format!("{path}: unresolved schema reference {reference:?}"))?;
        }
    }

    fn ensure_struct_helper(
        &mut self,
        schema: &Value,
        schema_node: &Value,
        ty: &Type,
        path: &str,
    ) -> BuildResult<Option<String>> {
        let rust_name = type_ident(ty).ok_or_else(|| format!("{path}: object maps to a non-path Rust type"))?;
        let suffix = rust_name.to_ascii_lowercase();
        if self
            .helper_schemas
            .keys()
            .chain(self.active.iter())
            .any(|name| name != &rust_name && name.to_ascii_lowercase() == suffix)
        {
            return Err(format!("{path}: generated helper name collides for Rust type {rust_name}").into());
        }
        let helper = format!("__visit_mineru_struct_{suffix}");
        let schema_identity = schema_identity(schema_node, path);
        if let Some(previous) = self.helper_schemas.get(&rust_name) {
            if previous != &schema_identity {
                return Err(format!(
                    "{path}: Rust type {rust_name} is ambiguously mapped to schemas {previous:?} and {schema_identity:?}"
                )
                .into());
            }
            return Ok(self.helpers.contains_key(&helper).then_some(helper));
        }
        if self.active.contains(&rust_name) {
            return Err(format!("{path}: recursive typed schema cycle through Rust type {rust_name}").into());
        }
        let item_struct = self
            .generated
            .items
            .iter()
            .find_map(|item| match item {
                Item::Struct(item_struct) if item_struct.ident == rust_name => Some(item_struct),
                _ => None,
            })
            .ok_or_else(|| format!("{path}: schema object maps to missing Typify struct {rust_name}"))?;
        let properties = schema
            .get("properties")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("{path}: typed schema object has no properties object"))?;
        if schema.get("additionalProperties").is_some_and(|value| value != false) {
            return Err(format!("{path}: typed objects with additionalProperties are unsupported").into());
        }
        let fields = struct_wire_fields(item_struct, path)?;
        let schema_names: BTreeSet<&str> = properties.keys().map(String::as_str).collect();
        let rust_names: BTreeSet<&str> = fields.keys().map(String::as_str).collect();
        if schema_names != rust_names {
            return Err(format!(
                "{path}: schema/Rust field coverage mismatch for {rust_name}: schema={schema_names:?}, Rust={rust_names:?}"
            )
            .into());
        }
        let required = schema_required(schema, path)?;

        self.active.push(rust_name.clone());
        let mut statements = Vec::new();
        for property in ordered_property_names(properties) {
            let property_schema = properties.get(&property).ok_or_else(|| format!("{path}: property disappeared"))?;
            let field = fields
                .get(&property)
                .ok_or_else(|| format!("{path}/properties/{property}: generated field is missing"))?;
            let resolved = self.resolve_schema(property_schema, &format!("{path}/properties/{property}"))?.clone();
            validate_optional_wrapper(
                &resolved,
                property_schema,
                field,
                required.contains(&property),
                &format!("{path}/properties/{property}"),
            )?;
            let ident = field.ident.as_ref().ok_or_else(|| format!("{path}: generated struct field is unnamed"))?;
            let statement = self.visit_schema(
                property_schema,
                &field.ty,
                &format!("&value.{ident}"),
                Some(&property),
                &format!("{path}/properties/{property}"),
            )?;
            if !statement.is_empty() {
                statements.push(statement);
            }
        }
        self.active.pop();
        self.helper_schemas.insert(rust_name.clone(), schema_identity);
        if statements.is_empty() {
            return Ok(None);
        }
        let function = format!(
            "fn {helper}(value: &{rust_name}, __types: &mut ::std::vec::Vec<::std::string::String>) {{ {} }}",
            statements.join(" ")
        );
        self.helpers.insert(helper.clone(), function);
        Ok(Some(helper))
    }

    fn visit_string_enum(&self, schema: &Value, ty: &Type, expression: &str, path: &str) -> BuildResult<String> {
        let rust_name = type_ident(ty).ok_or_else(|| format!("{path}: string enum maps to a non-path Rust type"))?;
        let enum_type = self
            .generated
            .items
            .iter()
            .find_map(|item| match item {
                Item::Enum(item_enum) if item_enum.ident == rust_name => Some(item_enum),
                _ => None,
            })
            .ok_or_else(|| format!("{path}: string enum maps to missing Typify enum {rust_name}"))?;
        let variants = enum_variants(enum_type)?;
        validate_enum_values(schema, &variants, path)?;
        let arms = variants
            .iter()
            .map(|(wire, variant)| {
                format!("{rust_name}::{} => __push_mineru_content_type(__types, {wire:?})", variant.ident)
            })
            .collect::<Vec<_>>();
        Ok(format!("match {expression} {{ {} }};", arms.join(", ")))
    }

    fn validate_string_enum(&self, schema: &Value, ty: &Type, path: &str) -> BuildResult<()> {
        let rust_name = type_ident(ty).ok_or_else(|| format!("{path}: string enum maps to a non-path Rust type"))?;
        let enum_type = self
            .generated
            .items
            .iter()
            .find_map(|item| match item {
                Item::Enum(item_enum) if item_enum.ident == rust_name => Some(item_enum),
                _ => None,
            })
            .ok_or_else(|| format!("{path}: string enum maps to missing Typify enum {rust_name}"))?;
        let variants = enum_variants(enum_type)?;
        validate_enum_values(schema, &variants, path)
    }
}

fn struct_wire_fields<'a>(item_struct: &'a ItemStruct, path: &str) -> BuildResult<BTreeMap<String, &'a syn::Field>> {
    let fields = match &item_struct.fields {
        Fields::Named(fields) => fields,
        _ => return Err(format!("{path}: generated Typify struct {} is not named-field", item_struct.ident).into()),
    };
    let mut mapped = BTreeMap::new();
    for field in &fields.named {
        let ident = field.ident.as_ref().ok_or_else(|| format!("{path}: generated struct field has no identifier"))?;
        let wire_name = serde_rename(&field.attrs)?.unwrap_or_else(|| ident.to_string());
        if mapped.insert(wire_name.clone(), field).is_some() {
            return Err(format!("{path}: generated struct has duplicate Serde field {wire_name:?}").into());
        }
    }
    Ok(mapped)
}

fn validate_enum_values(schema: &Value, variants: &BTreeMap<String, &syn::Variant>, path: &str) -> BuildResult<()> {
    let values = schema
        .get("enum")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{path}: string discriminator enum has no enum array"))?;
    let expected: BTreeSet<&str> = values
        .iter()
        .map(|value| value.as_str().ok_or_else(|| format!("{path}: enum contains a non-string value")))
        .collect::<Result<_, _>>()?;
    let actual: BTreeSet<&str> = variants.keys().map(String::as_str).collect();
    if expected != actual {
        return Err(format!("{path}: schema/Serde enum values differ: schema={expected:?}, Rust={actual:?}").into());
    }
    Ok(())
}

fn ensure_json_value(ty: &Type, path: &str) -> BuildResult<()> {
    let Type::Path(type_path) = ty else {
        return Err(format!("{path}: unconstrained schema leaf is not represented by a Rust path type").into());
    };
    let segments: Vec<String> = type_path.path.segments.iter().map(|segment| segment.ident.to_string()).collect();
    if segments.last().map(String::as_str) != Some("Value") || !segments.iter().any(|segment| segment == "serde_json") {
        return Err(format!("{path}: unconstrained schema leaf is not represented by serde_json::Value").into());
    }
    Ok(())
}

fn ensure_string_type(ty: &Type, path: &str) -> BuildResult<()> {
    if type_ident(ty).as_deref() != Some("String") {
        return Err(format!("{path}: string discriminator does not map to a generated String or enum").into());
    }
    Ok(())
}

fn ensure_primitive_type(ty: &Type, expected: &str, path: &str) -> BuildResult<()> {
    if type_ident(ty).as_deref() != Some(expected) {
        return Err(format!("{path}: schema scalar does not map to generated {expected}").into());
    }
    Ok(())
}

fn schema_kind<'a>(schema: &'a Value, path: &str) -> BuildResult<Option<&'a str>> {
    match schema.get("type") {
        Some(Value::String(kind)) => Ok(Some(kind)),
        Some(Value::Array(kinds)) => {
            let mut non_null = Vec::new();
            for kind in kinds {
                let kind = kind.as_str().ok_or_else(|| format!("{path}: schema type union contains a non-string"))?;
                if kind != "null" {
                    non_null.push(kind);
                }
            }
            match non_null.as_slice() {
                [] => Ok(Some("null")),
                [kind] => Ok(Some(kind)),
                _ => Err(format!("{path}: unsupported schema type union {kinds:?}").into()),
            }
        }
        Some(_) => Err(format!("{path}: schema type is neither a string nor a nullable type array").into()),
        None if schema.get("properties").is_some() => Ok(Some("object")),
        None if schema.as_object().is_some_and(serde_json::Map::is_empty) => Ok(None),
        None => Err(format!("{path}: unsupported schema shape without a type or properties object").into()),
    }
}

fn ordered_property_names(properties: &serde_json::Map<String, Value>) -> Vec<String> {
    let mut names: Vec<String> = properties.keys().cloned().collect();
    names.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    if let Some(position) = names.iter().position(|name| name == "type") {
        let type_name = names.remove(position);
        names.insert(0, type_name);
    }
    names
}

fn schema_identity(schema: &Value, path: &str) -> String {
    schema.get("$ref").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| path.to_owned())
}

fn reference_name<'a>(reference: &'a str, path: &str) -> BuildResult<&'a str> {
    let name = reference
        .strip_prefix("#/definitions/")
        .ok_or_else(|| format!("{path}: unsupported schema reference {reference:?}"))?;
    if name.contains('/') {
        return Err(format!("{path}: unsupported nested schema reference {reference:?}").into());
    }
    Ok(name)
}
