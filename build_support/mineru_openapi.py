"""Convert MinerU's OpenAPI 3.1 document to the OpenAPI 3.0 subset Progenitor reads.

Usage: python3 build_support/mineru_openapi.py < openapi.json > openapi/mineru-api.json
(`just mineru-openapi` fetches the document from a running server and runs this.)

The conversion is deterministic (same input, same output) and only rewrites
what OpenAPI 3.0 cannot express or what would make the generated client
reject valid answers. Every rule is listed here; anything else that is
specific to OpenAPI 3.1 stops the conversion instead of being guessed:

1. `openapi` becomes `3.0.3`.
2. `anyOf: [S, {type: null}]` becomes S with `nullable: true` (a `$ref` S
   becomes `allOf: [S]` with `nullable: true`), keeping the outer title,
   description and default.
3. `type: [T, "null"]` becomes `type: T` with `nullable: true`.
4. `const: V` becomes `enum: [V]`, without a `default: V` (a value that
   can only be V needs no default, and Typify rejects the pair).
5. A numeric `exclusiveMinimum` / `exclusiveMaximum` becomes `minimum` /
   `maximum` with the boolean flag set (a whole number for an integer).
6. `examples: [...]` in a schema becomes `example` (the first entry).
7. Property schemas lose their `title`: FastAPI derives it from the property
   name, and Typify names inline types by title, so the many `Status` enums
   would collide (one would replace the others). Without it they are named
   after their type and property (`TaskFileDetailStatus`).
8. `additionalProperties: false` is dropped, so that the client tolerates
   fields a newer server adds.
9. Every `operationId` becomes the snake-cased `summary` (FastAPI's ids repeat
   the path: `create_task_v1_tasks_post` becomes `create_task`).
10. FastAPI's generic `422` `HTTPValidationError` responses are dropped:
    Progenitor allows one error type per operation and the others answer
    `ErrorResponse`. A 422 still reaches the client as an unexpected status
    with its body.
11. `GET /v1/files/{file_id}/content` answers the result ZIP, not JSON: its
    200 response is declared as `application/zip` binary, and its 302 (cloud
    mode redirect, never followed) is dropped.
"""

import json
import re
import sys

UNSUPPORTED = (
    "$defs",
    "prefixItems",
    "unevaluatedProperties",
    "unevaluatedItems",
    "dependentSchemas",
    "dependentRequired",
    "contentMediaType",
    "contentEncoding",
    "if",
    "then",
    "else",
    "patternProperties",
    "propertyNames",
)


def fail(message):
    sys.exit(f"mineru_openapi: {message}")


def is_null(schema):
    return isinstance(schema, dict) and schema.get("type") == "null" and len(schema) == 1


def nullable(schema, outer):
    """Rule 2: `schema` made nullable, with the outer keys of the `anyOf` it came from."""
    if "$ref" in schema:
        result = {"allOf": [schema]}
    else:
        result = dict(schema)
    for key, value in outer.items():
        if key != "anyOf":
            result[key] = value
    result["nullable"] = True
    return result


def convert_schema(schema, path):
    if not isinstance(schema, dict):
        fail(f"{path}: a schema must be an object")
    for key in UNSUPPORTED:
        if key in schema:
            fail(f"{path}: `{key}` has no OpenAPI 3.0 equivalent")
    variants = schema.get("anyOf")
    if isinstance(variants, list) and any(is_null(variant) for variant in variants):
        others = [variant for variant in variants if not is_null(variant)]
        if len(others) != 1:
            fail(f"{path}: a nullable anyOf with {len(others)} alternatives")
        schema = nullable(others[0], schema)
    schema = dict(schema)
    kind = schema.get("type")
    if isinstance(kind, list):
        kinds = [name for name in kind if name != "null"]
        if len(kinds) != 1:
            fail(f"{path}: type {kind}")
        schema["type"] = kinds[0]
        if "null" in kind:
            schema["nullable"] = True
    if "const" in schema:
        schema["enum"] = [schema.pop("const")]
        if schema.get("default") == schema["enum"][0]:
            del schema["default"]
    for bound, limit in (("exclusiveMinimum", "minimum"), ("exclusiveMaximum", "maximum")):
        value = schema.get(bound)
        if isinstance(value, (int, float)) and not isinstance(value, bool):
            if schema.get("type") == "integer" and isinstance(value, float) and value.is_integer():
                value = int(value)
            schema[limit] = value
            schema[bound] = True
    if isinstance(schema.get("examples"), list):
        examples = schema.pop("examples")
        if examples:
            schema["example"] = examples[0]
    if schema.get("additionalProperties") is False:
        del schema["additionalProperties"]
    for key in ("items", "not", "additionalProperties"):
        if isinstance(schema.get(key), dict):
            schema[key] = convert_schema(schema[key], f"{path}.{key}")
    for key in ("allOf", "anyOf", "oneOf"):
        if key in schema:
            schema[key] = [convert_schema(item, f"{path}.{key}[{at}]") for at, item in enumerate(schema[key])]
    if "properties" in schema:
        properties = {}
        for name, value in schema["properties"].items():
            value = convert_schema(value, f"{path}.properties.{name}")
            value.pop("title", None)
            properties[name] = value
        schema["properties"] = properties
    return schema


def convert_content(content, path):
    for media, entry in content.items():
        if "schema" in entry:
            entry["schema"] = convert_schema(entry["schema"], f"{path}.{media}")


def snake_case(text):
    return re.sub(r"[^a-z0-9]+", "_", text.lower()).strip("_")


def convert(document):
    if not str(document.get("openapi", "")).startswith("3.1"):
        fail(f"expected an OpenAPI 3.1 document, got {document.get('openapi')!r}")
    document["openapi"] = "3.0.3"
    schemas = document.get("components", {}).get("schemas", {})
    for name in list(schemas):
        schemas[name] = convert_schema(schemas[name], f"components.schemas.{name}")
    seen = set()
    for route, operations in document.get("paths", {}).items():
        for method, operation in operations.items():
            where = f"{method.upper()} {route}"
            summary = operation.get("summary")
            if not summary:
                fail(f"{where}: no summary to name the operation")
            operation["operationId"] = snake_case(summary)
            if operation["operationId"] in seen:
                fail(f"{where}: operation name {operation['operationId']} is taken")
            seen.add(operation["operationId"])
            for parameter in operation.get("parameters", []):
                if "schema" in parameter:
                    parameter["schema"] = convert_schema(parameter["schema"], f"{where} {parameter.get('name')}")
            if "requestBody" in operation:
                convert_content(operation["requestBody"].get("content", {}), f"{where} body")
            responses = operation.get("responses", {})
            validation = responses.get("422", {}).get("content", {}).get("application/json", {}).get("schema", {})
            if validation.get("$ref") == "#/components/schemas/HTTPValidationError":
                del responses["422"]
            for status, response in responses.items():
                convert_content(response.get("content", {}), f"{where} {status}")
    content = document.get("paths", {}).get("/v1/files/{file_id}/content", {}).get("get")
    if content is None:
        fail("GET /v1/files/{file_id}/content is missing")
    responses = content["responses"]
    if "200" not in responses:
        fail("GET /v1/files/{file_id}/content has no 200 response")
    responses["200"]["content"] = {"application/zip": {"schema": {"type": "string", "format": "binary"}}}
    responses.pop("302", None)
    return document


def main():
    document = convert(json.load(sys.stdin))
    json.dump(document, sys.stdout, indent=2, ensure_ascii=False)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
