#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Refresh the checked-in Zotero API catalog snapshot.

This is a developer-only maintenance helper; it is NOT a build requirement and
the build never fetches from the network. It performs a conditional GET against
the official API catalog, validates the response, and publishes the body and
provenance pair:

* ``schemas/zotero/api-schema.json`` - the response body, byte-for-byte.
* ``schemas/zotero/api-schema.provenance.json`` - source URL, body version,
  response ETag (quoted string or explicit ``null`` when unavailable) and the
  SHA-256 digest of the body.

Both files are staged in a temporary directory on the destination filesystem,
validated together, and only then moved into place. Each replacement is atomic
per file, but the two-file replacement is not one atomic operation: an ordinary
publication error restores the previous pair, while an interruption can leave a
mismatched pair. Because the pair is digest-bound (provenance ``sha256`` covers
the exact body bytes and ``schema_version`` covers the body ``version``), such a
mismatch is detected and rejected (fail closed) by the next refresh and by the
build's offline pair validation, never silently consumed.

Only the Python standard library is used (no third-party dependencies).

This file is a PEP 723 inline-script-metadata executable: the shebang runs it
with ``uv run --script``, which resolves the declared ``requires-python`` (and
the empty dependency set) before executing.

Usage:
    ./scripts/refresh_zotero_schema.py [--url URL]
    uv run --script scripts/refresh_zotero_schema.py [--url URL]

``--url`` exists so tests can point at a local mock server. The public recipe
defaults to the fixed official URL.
"""

from __future__ import annotations

import argparse
import hashlib
import http.client
import json
import os
import shutil
import sys
import tempfile
import urllib.error
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

OFFICIAL_URL = "https://api.zotero.org/schema"

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_SCHEMA_DIR = REPO_ROOT / "schemas" / "zotero"
SCHEMA_FILENAME = "api-schema.json"
PROVENANCE_FILENAME = "api-schema.provenance.json"

PROVENANCE_KEYS = ("source_url", "schema_version", "etag", "sha256")
HTTP_TIMEOUT_SECONDS = 60

# Wire-type compatibility bound, not a size quota: the Rust build decodes
# ``version``/``schema_version`` as ``u64`` and ``Value::as_u64`` rejects larger
# integers, so an out-of-range positive value must never be published.
MAX_U64 = (1 << 64) - 1

EXIT_OK = 0
EXIT_ERROR = 1
EXIT_MISMATCH = 2


class RefreshError(Exception):
    """A refresh failed and the checked-in pair was left unchanged."""


class PairMismatchError(RefreshError):
    """The checked-in body/provenance pair is inconsistent (fail closed)."""


@dataclass(frozen=True)
class SnapshotPair:
    """A validated catalog body/provenance pair."""

    body: bytes
    provenance: Dict[str, Any]

    @property
    def digest(self) -> str:
        return hashlib.sha256(self.body).hexdigest()


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _require_u64(value: Any, *, origin: str, where: str) -> int:
    """Require a positive integer that fits the Rust ``u64`` wire type."""
    if not isinstance(value, int) or isinstance(value, bool) or value <= 0:
        raise RefreshError(f"{origin}: {where} must be a positive integer, got {value!r}")
    if value > MAX_U64:
        raise RefreshError(
            f"{origin}: {where} {value} exceeds the u64 wire-type maximum {MAX_U64}"
        )
    return value


def parse_catalog(body: bytes, *, origin: str) -> Dict[str, Any]:
    """Decode and structurally validate a catalog body.

    Returns the decoded document. Raises :class:`RefreshError` on malformed
    JSON, a missing/non-integer/non-positive or u64-overflowing ``version``, or
    a ``itemTypes`` section that cannot satisfy the minimum native catalog
    expectations.
    """
    try:
        document = json.loads(body.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise RefreshError(f"{origin}: body is not valid UTF-8 JSON: {exc}") from exc
    if not isinstance(document, dict):
        raise RefreshError(f"{origin}: catalog root must be a JSON object")
    _require_u64(document.get("version"), origin=origin, where="catalog 'version'")
    validate_native_structure(document, origin=origin)
    return document


def _require_nonempty_string(value: Any, *, origin: str, where: str) -> str:
    if not isinstance(value, str) or not value:
        raise RefreshError(f"{origin}: {where} must be a non-empty string, got {value!r}")
    return value


def validate_native_structure(document: Dict[str, Any], *, origin: str) -> None:
    """Validate the minimum native catalog structure the registry relies on.

    Checks only the sections generation consumes: a non-empty ``itemTypes``
    array, unique non-empty ``itemType`` names, per-type ``fields`` arrays with
    unique non-empty ``field`` names and an optional non-empty string
    ``baseField``, and per-type ``creatorTypes`` arrays with unique non-empty
    ``creatorType`` names. ``baseField`` is a base concept and need not name an
    actual item field (the API has virtual bases such as ``medium``). Other
    catalog sections are preserved without interpretation and must not be
    narrowed here.
    """
    item_types = document.get("itemTypes")
    if not isinstance(item_types, list) or not item_types:
        raise RefreshError(f"{origin}: catalog 'itemTypes' must be a non-empty array")

    seen_types = set()
    for type_index, entry in enumerate(item_types):
        where = f"itemTypes[{type_index}]"
        if not isinstance(entry, dict):
            raise RefreshError(f"{origin}: {where} must be a JSON object")
        item_type = _require_nonempty_string(entry.get("itemType"), origin=origin, where=f"{where}.itemType")
        if item_type in seen_types:
            raise RefreshError(f"{origin}: duplicate itemType {item_type!r} at {where}")
        seen_types.add(item_type)

        fields = entry.get("fields")
        if not isinstance(fields, list):
            raise RefreshError(f"{origin}: {where}.fields must be an array")
        seen_fields = set()
        for field_index, field in enumerate(fields):
            field_where = f"{where}.fields[{field_index}]"
            if not isinstance(field, dict):
                raise RefreshError(f"{origin}: {field_where} must be a JSON object")
            name = _require_nonempty_string(field.get("field"), origin=origin, where=f"{field_where}.field")
            if name in seen_fields:
                raise RefreshError(f"{origin}: duplicate field {name!r} in {item_type!r} at {field_where}")
            seen_fields.add(name)
            if "baseField" in field:
                _require_nonempty_string(field["baseField"], origin=origin, where=f"{field_where}.baseField")

        creator_types = entry.get("creatorTypes")
        if not isinstance(creator_types, list):
            raise RefreshError(f"{origin}: {where}.creatorTypes must be an array")
        seen_roles = set()
        for role_index, role in enumerate(creator_types):
            role_where = f"{where}.creatorTypes[{role_index}]"
            if not isinstance(role, dict):
                raise RefreshError(f"{origin}: {role_where} must be a JSON object")
            role_name = _require_nonempty_string(
                role.get("creatorType"), origin=origin, where=f"{role_where}.creatorType"
            )
            if role_name in seen_roles:
                raise RefreshError(
                    f"{origin}: duplicate creatorType {role_name!r} in {item_type!r} at {role_where}"
                )
            seen_roles.add(role_name)


def _is_valid_etag(value: str) -> bool:
    """Return whether ``value`` is a valid RFC 7232 entity-tag.

    Accepts a quoted ``"opaque"`` or weak ``W/"opaque"`` form. Opaque characters
    are ``!``, ``#``..``~`` and obs-text ``U+0080``..``U+00FF``; an embedded
    double quote or any control character is rejected. The whole recorded value
    must be the tag itself (no surrounding whitespace).
    """
    opaque = value
    if opaque.startswith("W/"):
        opaque = opaque[2:]
    if len(opaque) < 2 or not (opaque.startswith('"') and opaque.endswith('"')):
        return False
    for char in opaque[1:-1]:
        code = ord(char)
        if char == '"' or code < 0x20 or code == 0x7F:
            return False
        if code > 0xFF:
            return False
        if code >= 0x80:
            continue  # obs-text is allowed
        if char == "!" or "#" <= char <= "~":
            continue
        return False
    return True


def normalize_etag(raw: Optional[str]) -> Optional[str]:
    """Return the response ETag as a valid quoted token, or ``None`` if absent.

    A missing header (``None``) or an empty/whitespace-only header records
    ``None``. Leading and trailing HTTP optional whitespace is stripped before
    validation. Any other value must be a valid RFC 7232 entity-tag (strong or
    weak); invalid syntax raises :class:`RefreshError` so the checked-in pair is
    preserved instead of recording a token a later conditional request could
    not legally send.
    """
    if raw is None:
        return None
    value = raw.strip(" \t")
    if not value:
        return None
    if not _is_valid_etag(value):
        raise RefreshError(f"invalid ETag header syntax: {raw!r}")
    return value


def make_provenance(source_url: str, schema_version: int, etag: Optional[str], digest: str) -> Dict[str, Any]:
    return {
        "source_url": source_url,
        "schema_version": schema_version,
        "etag": etag,
        "sha256": digest,
    }


def validate_provenance(provenance: Any, *, origin: str) -> Dict[str, Any]:
    """Validate the provenance shape; returns a normalized copy."""
    if not isinstance(provenance, dict):
        raise RefreshError(f"{origin}: provenance must be a JSON object")
    keys = set(provenance)
    if keys != set(PROVENANCE_KEYS):
        missing = sorted(set(PROVENANCE_KEYS) - keys)
        extra = sorted(keys - set(PROVENANCE_KEYS))
        raise RefreshError(f"{origin}: unexpected provenance keys (missing={missing}, extra={extra})")

    source_url = provenance["source_url"]
    if not isinstance(source_url, str) or not source_url:
        raise RefreshError(f"{origin}: 'source_url' must be a non-empty string")

    schema_version = _require_u64(provenance["schema_version"], origin=origin, where="'schema_version'")

    etag = provenance["etag"]
    if etag is not None:
        if not isinstance(etag, str) or not _is_valid_etag(etag):
            raise RefreshError(
                f"{origin}: 'etag' must be a valid quoted/weak entity-tag string or null"
            )

    digest = provenance["sha256"]
    if not isinstance(digest, str) or len(digest) != 64:
        raise RefreshError(f"{origin}: 'sha256' must be a 64-character hex digest")
    try:
        int(digest, 16)
    except ValueError as exc:
        raise RefreshError(f"{origin}: 'sha256' is not valid hexadecimal") from exc

    return make_provenance(source_url, schema_version, etag, digest.lower())


def validate_pair(body: bytes, provenance: Dict[str, Any], *, origin: str) -> SnapshotPair:
    """Validate a body/provenance pair together, including digest and version."""
    document = parse_catalog(body, origin=origin)
    normalized = validate_provenance(provenance, origin=origin)
    actual = sha256_hex(body)
    if actual != normalized["sha256"]:
        raise PairMismatchError(
            f"{origin}: body SHA-256 {actual} does not match provenance sha256 {normalized['sha256']}"
        )
    if document["version"] != normalized["schema_version"]:
        raise PairMismatchError(
            f"{origin}: body version {document['version']} does not match provenance "
            f"schema_version {normalized['schema_version']}"
        )
    return SnapshotPair(body=body, provenance=normalized)


def load_existing_pair(schema_dir: Path) -> SnapshotPair:
    """Load and validate the checked-in pair, failing closed on mismatch."""
    body_path = schema_dir / SCHEMA_FILENAME
    provenance_path = schema_dir / PROVENANCE_FILENAME
    try:
        body = body_path.read_bytes()
    except OSError as exc:
        raise RefreshError(f"cannot read {body_path}: {exc}") from exc
    try:
        provenance = json.loads(provenance_path.read_bytes().decode("utf-8"))
    except OSError as exc:
        raise RefreshError(f"cannot read {provenance_path}: {exc}") from exc
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise PairMismatchError(f"{provenance_path}: invalid JSON: {exc}") from exc
    return validate_pair(body, provenance, origin=str(schema_dir))


def conditional_get(url: str, etag: Optional[str], *, timeout: float = HTTP_TIMEOUT_SECONDS) -> Tuple[int, bytes, Optional[str]]:
    """Perform a conditional GET. Returns ``(status, body, response_etag)``.

    A 304 response carries no meaningful body; it is returned with ``b""``.
    Transport failures and unexpected statuses raise :class:`RefreshError`.
    """
    request = urllib.request.Request(url, method="GET", headers={"Accept": "application/json"})
    if etag:
        request.add_header("If-None-Match", etag)
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            status = response.status
            body = response.read()
            response_etag = normalize_etag(response.headers.get("ETag"))
    except urllib.error.HTTPError as exc:
        if exc.code == http.client.NOT_MODIFIED:
            return 304, b"", normalize_etag(exc.headers.get("ETag"))
        raise RefreshError(f"{url}: unexpected HTTP status {exc.code} {exc.reason}") from exc
    except urllib.error.URLError as exc:
        raise RefreshError(f"{url}: request failed: {exc.reason}") from exc
    except (OSError, http.client.HTTPException) as exc:
        raise RefreshError(f"{url}: transport error: {exc}") from exc

    if status != http.client.OK:
        raise RefreshError(f"{url}: unexpected HTTP status {status}")
    return 200, body, response_etag


def _stage_file(directory: Path, name: str, data: bytes) -> Path:
    path = directory / name
    path.write_bytes(data)
    return path


def publish_pair(schema_dir: Path, pair: SnapshotPair) -> None:
    """Stage and publish the digest-bound body/provenance pair.

    Both files are written to a temporary directory on the destination
    filesystem and validated as a pair there. The body file is only replaced
    when the staged bytes differ from the current body, so a body-preserving
    provenance update leaves the body bytes and mtime untouched. Replacement
    otherwise happens body first, provenance second. Each ``os.replace`` is
    atomic per file, but the two-file replacement is not atomic as a whole.
    The pair is digest-bound (provenance ``sha256`` covers the exact body bytes,
    ``schema_version`` covers the body ``version``), so a reader that observes a
    torn pair fails closed instead of trusting it. If a replacement fails the
    previous pair is restored; an interruption can still leave a mismatched
    pair, which the next refresh and the offline build validation reject via
    digest and version comparison.
    """
    schema_dir.mkdir(parents=True, exist_ok=True)
    body_path = schema_dir / SCHEMA_FILENAME
    provenance_path = schema_dir / PROVENANCE_FILENAME

    previous_body = body_path.read_bytes() if body_path.exists() else None
    previous_provenance = provenance_path.read_bytes() if provenance_path.exists() else None
    body_unchanged = previous_body is not None and previous_body == pair.body

    staging = Path(tempfile.mkdtemp(prefix=".zotero-schema-stage-", dir=str(schema_dir)))
    try:
        staged_body = _stage_file(staging, SCHEMA_FILENAME, pair.body)
        staged_provenance = _stage_file(
            staging,
            PROVENANCE_FILENAME,
            (json.dumps(pair.provenance, indent=2, sort_keys=True) + "\n").encode("utf-8"),
        )
        # Validate the staged pair from disk before touching the real files.
        staged_pair = load_existing_pair(staging)
        if staged_pair.digest != pair.digest:
            raise RefreshError("staged body digest changed during staging")

        replaced_body = False
        try:
            if not body_unchanged:
                os.replace(staged_body, body_path)
                replaced_body = True
            os.replace(staged_provenance, provenance_path)
        except OSError as exc:
            if replaced_body:
                _restore(body_path, previous_body)
            _restore(provenance_path, previous_provenance)
            raise RefreshError(f"failed to publish snapshot pair: {exc}") from exc
    finally:
        shutil.rmtree(staging, ignore_errors=True)


def _restore(path: Path, previous: Optional[bytes]) -> None:
    try:
        if previous is None:
            if path.exists():
                path.unlink()
        else:
            path.write_bytes(previous)
    except OSError as exc:  # pragma: no cover - best effort recovery
        print(f"warning: could not restore {path}: {exc}", file=sys.stderr)


def refresh(url: str, schema_dir: Path) -> Tuple[int, str]:
    """Run one refresh cycle. Returns ``(exit_code, message)``.

    The checked-in pair is validated first so a previously interrupted or
    tampered pair fails closed instead of being overwritten blindly.
    """
    existing = load_existing_pair(schema_dir)
    if existing.provenance["source_url"] != url:
        raise PairMismatchError(
            f"provenance source_url {existing.provenance['source_url']!r} does not match requested {url!r}"
        )

    status, body, response_etag = conditional_get(url, existing.provenance["etag"])

    if status == http.client.NOT_MODIFIED:
        return EXIT_OK, f"catalog unchanged (304 Not Modified), keeping version {existing.provenance['schema_version']}"

    document = parse_catalog(body, origin=url)
    digest = sha256_hex(body)
    candidate = SnapshotPair(
        body=body,
        provenance=make_provenance(url, document["version"], response_etag, digest),
    )
    validate_pair(candidate.body, candidate.provenance, origin=url)

    if candidate.digest == existing.digest and candidate.provenance == existing.provenance:
        return EXIT_OK, f"catalog unchanged (identical body), keeping version {document['version']}"

    if candidate.digest == existing.digest:
        # Body bytes are identical; only provenance metadata (typically the
        # ETag) changed. Update provenance without touching the body file.
        publish_pair(schema_dir, candidate)
        return EXIT_OK, (
            f"catalog body unchanged; updated provenance (etag={response_etag!r}) "
            f"for version {document['version']}"
        )

    publish_pair(schema_dir, candidate)
    return EXIT_OK, f"published catalog version {document['version']} (etag={response_etag!r}, sha256={digest})"


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument(
        "--url",
        default=OFFICIAL_URL,
        help=f"catalog URL to refresh (default: {OFFICIAL_URL}; tests may override)",
    )
    parser.add_argument(
        "--schema-dir",
        default=str(DEFAULT_SCHEMA_DIR),
        help="directory holding api-schema.json and its provenance (default: schemas/zotero)",
    )
    return parser


def main(argv: Optional[List[str]] = None) -> int:
    args = build_parser().parse_args(argv)
    schema_dir = Path(args.schema_dir)
    try:
        code, message = refresh(args.url, schema_dir)
    except PairMismatchError as exc:
        print(f"error: checked-in snapshot pair is inconsistent: {exc}", file=sys.stderr)
        print("error: refusing to publish; restore a consistent pair before refreshing", file=sys.stderr)
        return EXIT_MISMATCH
    except RefreshError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return EXIT_ERROR
    print(message)
    return code


if __name__ == "__main__":
    sys.exit(main())
