#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Tests for scripts/refresh_zotero_schema.py.

All transport is exercised through a local mock HTTP server on an injected URL;
no test contacts the official Zotero API.

This file is a PEP 723 inline-script-metadata executable: the shebang runs it
with ``uv run --script``, and the ``sys.path`` setup below lets it also be run
as a plain script or through ``python -m unittest``.
"""

from __future__ import annotations

import hashlib
import json
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Dict, List, Optional
from unittest import mock

SCRIPTS_DIR = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SCRIPTS_DIR))

import refresh_zotero_schema as refresh  # noqa: E402

TEST_URL = "https://example.invalid/zotero/schema"


def make_body(version: int = 7, marker: str = "original") -> bytes:
    document = {
        "version": version,
        "itemTypes": [
            {
                "itemType": "book",
                "fields": [{"field": "title"}, {"field": "bookTitle", "baseField": "title"}],
                "creatorTypes": [{"creatorType": "author"}],
            },
            {
                "itemType": "journalArticle",
                "fields": [{"field": "DOI"}, {"field": "ISSN"}],
                "creatorTypes": [],
            },
        ],
        "meta": {"fields": {"date": {"type": "date"}}},
        "csl": {"styles": {}},
        "locales": [],
        "marker": marker,
    }
    return json.dumps(document, indent="\t").encode("utf-8")


def make_catalog(version: int = 8, item_types: Optional[Any] = None) -> bytes:
    """Build a catalog body with an arbitrary ``itemTypes`` section."""
    if item_types is None:
        item_types = [
            {
                "itemType": "book",
                "fields": [{"field": "title"}],
                "creatorTypes": [{"creatorType": "author"}],
            }
        ]
    document = {
        "version": version,
        "itemTypes": item_types,
        "meta": {"fields": {"date": {"type": "date"}}},
        "csl": {"styles": {}},
        "locales": [],
    }
    return json.dumps(document, indent="\t").encode("utf-8")


def make_provenance(body: bytes, version: int = 7, etag: Optional[str] = '"etag-1"', url: str = TEST_URL) -> Dict[str, Any]:
    return {
        "source_url": url,
        "schema_version": version,
        "etag": etag,
        "sha256": hashlib.sha256(body).hexdigest(),
    }


class MockCatalogServer:
    """A tiny local HTTP server returning a scripted response."""

    def __init__(self) -> None:
        self.status: int = 200
        self.body: bytes = b""
        self.etag: Optional[str] = None
        self.raw_etag: Optional[str] = None  # sent verbatim, bypassing ETag typing
        self.requests: List[Dict[str, Optional[str]]] = []
        self._server = ThreadingHTTPServer(("127.0.0.1", 0), self._handler_class())
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)

    @property
    def url(self) -> str:
        host, port = self._server.server_address[:2]
        return f"http://{host}:{port}/schema"

    def _handler_class(self) -> type:
        outer = self

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self) -> None:  # noqa: N802 - http.server API
                outer.requests.append(
                    {"path": self.path, "if_none_match": self.headers.get("If-None-Match")}
                )
                sent_etag = outer.raw_etag if outer.raw_etag is not None else outer.etag
                if outer.status == 304:
                    self.send_response(304)
                    if sent_etag is not None:
                        self.send_header("ETag", sent_etag)
                    self.end_headers()
                    return
                self.send_response(outer.status)
                if sent_etag is not None:
                    self.send_header("ETag", sent_etag)
                self.send_header("Content-Length", str(len(outer.body)))
                self.end_headers()
                self.wfile.write(outer.body)

            def log_message(self, format: str, *args: Any) -> None:  # noqa: A002 - http.server API
                return

        return Handler

    def __enter__(self) -> "MockCatalogServer":
        self._thread.start()
        return self

    def __exit__(self, *exc_info) -> None:
        self._server.shutdown()
        self._server.server_close()


class RefreshTestCase(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.schema_dir = Path(self._tmp.name) / "zotero"
        self.schema_dir.mkdir()
        self.body_path = self.schema_dir / refresh.SCHEMA_FILENAME
        self.provenance_path = self.schema_dir / refresh.PROVENANCE_FILENAME

        self.server = MockCatalogServer()
        self.server.__enter__()
        self.addCleanup(self.server.__exit__)
        self.url = self.server.url

        self.original_body = make_body(version=7, marker="original")
        # The checked-in pair's source_url must match the URL being refreshed.
        self.original_provenance = make_provenance(self.original_body, url=self.url)
        self.write_pair(self.original_body, self.original_provenance)

        self.overlay = Path(self._tmp.name) / "payload-overlay.json"
        self.overlay.write_text('{"roots": {}}\n', encoding="utf-8")

    def write_pair(self, body: bytes, provenance: dict) -> None:
        self.body_path.write_bytes(body)
        self.provenance_path.write_text(json.dumps(provenance, indent=2) + "\n", encoding="utf-8")

    def run_refresh(self, url: str):
        return refresh.refresh(url, self.schema_dir)

    def overlay_bytes(self) -> bytes:
        return self.overlay.read_bytes()

    # -- 200 ---------------------------------------------------------------

    def test_200_publishes_new_pair(self):
        new_body = make_body(version=8, marker="updated")
        self.server.status = 200
        self.server.body = new_body
        self.server.etag = '"etag-2"'
        code, message = self.run_refresh(self.url)

        self.assertEqual(code, refresh.EXIT_OK)
        self.assertIn("version 8", message)
        self.assertEqual(self.body_path.read_bytes(), new_body)
        provenance = json.loads(self.provenance_path.read_text(encoding="utf-8"))
        self.assertEqual(provenance["schema_version"], 8)
        self.assertEqual(provenance["etag"], '"etag-2"')
        self.assertEqual(provenance["sha256"], hashlib.sha256(new_body).hexdigest())
        self.assertEqual(provenance["source_url"], self.url)
        self.assertEqual(sorted(provenance), sorted(refresh.PROVENANCE_KEYS))
        self.assertEqual(self.overlay_bytes(), b'{"roots": {}}\n')

    def test_200_sends_conditional_request(self):
        self.server.status = 304
        self.run_refresh(self.url)
        self.assertEqual(self.server.requests[0]["if_none_match"], '"etag-1"')

    def test_200_with_null_etag_is_recorded(self):
        new_body = make_body(version=9)
        self.server.status = 200
        self.server.body = new_body
        self.server.etag = None
        code, _ = self.run_refresh(self.url)
        self.assertEqual(code, refresh.EXIT_OK)
        provenance = json.loads(self.provenance_path.read_text(encoding="utf-8"))
        self.assertIsNone(provenance["etag"])

    # -- 304 ---------------------------------------------------------------

    def test_304_keeps_bytes_untouched(self):
        before_body = self.body_path.read_bytes()
        before_provenance = self.provenance_path.read_bytes()
        before_stat = self.body_path.stat().st_mtime_ns
        self.server.status = 304
        self.server.etag = '"etag-1"'
        code, message = self.run_refresh(self.url)

        self.assertEqual(code, refresh.EXIT_OK)
        self.assertIn("304", message)
        self.assertEqual(self.body_path.read_bytes(), before_body)
        self.assertEqual(self.provenance_path.read_bytes(), before_provenance)
        self.assertEqual(self.body_path.stat().st_mtime_ns, before_stat)

    # -- identical 200 -----------------------------------------------------

    def test_identical_200_does_not_churn(self):
        before_stat = self.body_path.stat().st_mtime_ns
        before_provenance_stat = self.provenance_path.stat().st_mtime_ns
        before_provenance = self.provenance_path.read_bytes()
        self.server.status = 200
        self.server.body = self.original_body
        self.server.etag = '"etag-1"'
        code, message = self.run_refresh(self.url)

        self.assertEqual(code, refresh.EXIT_OK)
        self.assertIn("unchanged", message)
        self.assertEqual(self.body_path.stat().st_mtime_ns, before_stat)
        self.assertEqual(self.body_path.read_bytes(), self.original_body)
        # Exact-pair zero churn: neither file is rewritten.
        self.assertEqual(self.provenance_path.read_bytes(), before_provenance)
        self.assertEqual(self.provenance_path.stat().st_mtime_ns, before_provenance_stat)

    # -- identical body, refreshed provenance ------------------------------

    def test_identical_body_with_new_etag_updates_provenance_only(self):
        before_stat = self.body_path.stat().st_mtime_ns
        before_body = self.body_path.read_bytes()
        self.server.status = 200
        self.server.body = self.original_body
        self.server.etag = '"etag-2"'
        code, message = self.run_refresh(self.url)

        self.assertEqual(code, refresh.EXIT_OK)
        self.assertIn("provenance", message)
        # Body bytes and mtime are preserved.
        self.assertEqual(self.body_path.read_bytes(), before_body)
        self.assertEqual(self.body_path.stat().st_mtime_ns, before_stat)
        # Provenance records the new ETag, the same digest and the same version.
        provenance = json.loads(self.provenance_path.read_text(encoding="utf-8"))
        self.assertEqual(provenance["etag"], '"etag-2"')
        self.assertEqual(provenance["sha256"], hashlib.sha256(before_body).hexdigest())
        self.assertEqual(provenance["schema_version"], 7)
        self.assertEqual(provenance["source_url"], self.url)

    def test_identical_body_with_new_etag_is_used_for_next_conditional_request(self):
        self.server.status = 200
        self.server.body = self.original_body
        self.server.etag = '"etag-2"'
        self.run_refresh(self.url)

        requests_before = len(self.server.requests)
        self.server.status = 304
        self.server.etag = '"etag-2"'
        code, message = self.run_refresh(self.url)

        self.assertEqual(code, refresh.EXIT_OK)
        self.assertIn("304", message)
        self.assertEqual(len(self.server.requests), requests_before + 1)
        self.assertEqual(self.server.requests[-1]["if_none_match"], '"etag-2"')
        self.assertEqual(self.body_path.read_bytes(), self.original_body)

    def test_byte_changed_semantically_equal_body_is_captured_exactly(self):
        # Same document, different serialization (indent + key order).
        document = json.loads(self.original_body.decode("utf-8"))
        reformatted = json.dumps(document, indent=2, sort_keys=True).encode("utf-8")
        self.assertNotEqual(reformatted, self.original_body)

        self.server.status = 200
        self.server.body = reformatted
        self.server.etag = '"etag-3"'
        code, message = self.run_refresh(self.url)

        self.assertEqual(code, refresh.EXIT_OK)
        self.assertIn("published", message)
        # The fetched bytes are captured verbatim, not the old body.
        self.assertEqual(self.body_path.read_bytes(), reformatted)
        provenance = json.loads(self.provenance_path.read_text(encoding="utf-8"))
        self.assertEqual(provenance["sha256"], hashlib.sha256(reformatted).hexdigest())
        self.assertEqual(provenance["etag"], '"etag-3"')
        self.assertEqual(provenance["schema_version"], 7)
        # The pair validates together after publication.
        refresh.load_existing_pair(self.schema_dir)

    # -- errors ------------------------------------------------------------

    def test_http_error_leaves_pair_unchanged(self):
        before_body = self.body_path.read_bytes()
        self.server.status = 500
        self.server.body = b"boom"
        with self.assertRaises(refresh.RefreshError):
            self.run_refresh(self.url)
        self.assertEqual(self.body_path.read_bytes(), before_body)
        self.assertEqual(self.overlay_bytes(), b'{"roots": {}}\n')

    def test_transport_error_leaves_pair_unchanged(self):
        with self.assertRaises(refresh.RefreshError):
            self.run_refresh("http://127.0.0.1:1/schema")
        self.assertEqual(self.body_path.read_bytes(), self.original_body)

    def test_malformed_json_leaves_pair_unchanged(self):
        self.server.status = 200
        self.server.body = b"{not json"
        self.server.etag = '"etag-2"'
        with self.assertRaises(refresh.RefreshError):
            self.run_refresh(self.url)
        self.assertEqual(self.body_path.read_bytes(), self.original_body)
        self.assertEqual(
            json.loads(self.provenance_path.read_text(encoding="utf-8")), self.original_provenance
        )

    def test_missing_version_leaves_pair_unchanged(self):
        self.server.status = 200
        self.server.body = json.dumps({"itemTypes": []}).encode("utf-8")
        self.server.etag = '"etag-2"'
        with self.assertRaises(refresh.RefreshError):
            self.run_refresh(self.url)
        self.assertEqual(self.body_path.read_bytes(), self.original_body)

    def test_negative_version_leaves_pair_unchanged(self):
        self.server.status = 200
        self.server.body = json.dumps({"version": -1}).encode("utf-8")
        with self.assertRaises(refresh.RefreshError):
            self.run_refresh(self.url)
        self.assertEqual(self.body_path.read_bytes(), self.original_body)

    # -- u64 wire-type bound -------------------------------------------------

    def test_200_with_version_over_u64_is_rejected(self):
        body = make_catalog(version=refresh.MAX_U64 + 1)
        self.assert_200_rejected_without_churn(body)

    def test_200_with_huge_version_is_rejected(self):
        body = make_catalog(version=2**256)
        self.assert_200_rejected_without_churn(body)

    def test_200_with_version_at_u64_max_is_accepted(self):
        body = make_catalog(version=refresh.MAX_U64)
        self.server.status = 200
        self.server.body = body
        self.server.etag = '"etag-2"'
        code, message = self.run_refresh(self.url)
        self.assertEqual(code, refresh.EXIT_OK)
        self.assertEqual(self.body_path.read_bytes(), body)
        provenance = json.loads(self.provenance_path.read_text(encoding="utf-8"))
        self.assertEqual(provenance["schema_version"], refresh.MAX_U64)

    def test_provenance_schema_version_over_u64_fails_closed(self):
        provenance = make_provenance(self.original_body, url=self.url)
        provenance["schema_version"] = refresh.MAX_U64 + 1
        self.write_pair(self.original_body, provenance)
        self.server.status = 304
        with self.assertRaises(refresh.RefreshError):
            self.run_refresh(self.url)
        self.assertEqual(self.server.requests, [])
        self.assertEqual(self.body_path.read_bytes(), self.original_body)

    # -- ETag syntax --------------------------------------------------------

    def test_weak_etag_is_accepted_and_recorded(self):
        body = make_catalog(version=9)
        self.server.status = 200
        self.server.body = body
        self.server.etag = 'W/"weak-etag-1"'
        code, _ = self.run_refresh(self.url)
        self.assertEqual(code, refresh.EXIT_OK)
        provenance = json.loads(self.provenance_path.read_text(encoding="utf-8"))
        self.assertEqual(provenance["etag"], 'W/"weak-etag-1"')

    def test_etag_with_leading_and_trailing_whitespace_is_normalized(self):
        body = make_catalog(version=9)
        self.server.raw_etag = '  "spaced-etag"  '
        self.server.status = 200
        self.server.body = body
        code, _ = self.run_refresh(self.url)
        self.assertEqual(code, refresh.EXIT_OK)
        provenance = json.loads(self.provenance_path.read_text(encoding="utf-8"))
        self.assertEqual(provenance["etag"], '"spaced-etag"')

    def test_invalid_etag_headers_are_rejected_without_churn(self):
        for index, raw in enumerate(
            [
                'unquoted-etag',
                '"embedded"quote"',
                '"control\x01char"',
                'W/unquoted',
                'W/"unterminated',
                '"trailing-space "x"',
            ]
        ):
            with self.subTest(raw=raw):
                before_body = self.body_path.read_bytes()
                before_provenance = self.provenance_path.read_bytes()
                before_stat = self.body_path.stat().st_mtime_ns
                self.server.raw_etag = raw
                self.server.status = 200
                self.server.body = make_catalog(version=100 + index)
                with self.assertRaises(refresh.RefreshError):
                    self.run_refresh(self.url)
                self.assertEqual(self.body_path.read_bytes(), before_body)
                self.assertEqual(self.provenance_path.read_bytes(), before_provenance)
                self.assertEqual(self.body_path.stat().st_mtime_ns, before_stat)
                self.server.raw_etag = None

    def test_provenance_with_invalid_etag_fails_closed(self):
        for raw in ['unquoted', '"embedded"quote"', 'W/"unterminated']:
            with self.subTest(raw=raw):
                provenance = make_provenance(self.original_body, url=self.url)
                provenance["etag"] = raw
                self.write_pair(self.original_body, provenance)
                self.server.status = 304
                requests_before = len(self.server.requests)
                with self.assertRaises(refresh.RefreshError):
                    self.run_refresh(self.url)
                self.assertEqual(len(self.server.requests), requests_before)
                self.assertEqual(self.body_path.read_bytes(), self.original_body)
                # Restore a consistent pair for the next subtest iteration.
                self.write_pair(self.original_body, self.original_provenance)

    # -- native catalog structure (a bare version must not be published) -----
    def assert_200_rejected_without_churn(self, body: bytes) -> None:
        """A malformed 200 must fail and leave the checked-in pair untouched."""
        before_body = self.body_path.read_bytes()
        before_provenance = self.provenance_path.read_bytes()
        before_stat = self.body_path.stat().st_mtime_ns
        self.server.status = 200
        self.server.body = body
        self.server.etag = '"etag-2"'
        with self.assertRaises(refresh.RefreshError):
            self.run_refresh(self.url)
        self.assertEqual(self.body_path.read_bytes(), before_body)
        self.assertEqual(self.provenance_path.read_bytes(), before_provenance)
        self.assertEqual(self.body_path.stat().st_mtime_ns, before_stat)
        leftovers = [p.name for p in self.schema_dir.iterdir() if p.name.startswith(".zotero-schema-stage-")]
        self.assertEqual(leftovers, [])

    def test_200_with_only_version_is_rejected(self):
        # Exactly the main-reported regression: {"version": 43} alone.
        self.assert_200_rejected_without_churn(json.dumps({"version": 43}).encode("utf-8"))

    def test_200_with_missing_item_types_is_rejected(self):
        body = json.dumps({"version": 8, "meta": {}}).encode("utf-8")
        self.assert_200_rejected_without_churn(body)

    def test_200_with_empty_item_types_is_rejected(self):
        self.assert_200_rejected_without_churn(make_catalog(item_types=[]))

    def test_200_with_non_array_item_types_is_rejected(self):
        self.assert_200_rejected_without_churn(make_catalog(item_types={"book": {}}))

    def test_200_with_non_object_item_type_entry_is_rejected(self):
        self.assert_200_rejected_without_churn(make_catalog(item_types=["book"]))

    def test_200_with_missing_item_type_name_is_rejected(self):
        self.assert_200_rejected_without_churn(
            make_catalog(item_types=[{"fields": [], "creatorTypes": []}])
        )

    def test_200_with_empty_item_type_name_is_rejected(self):
        self.assert_200_rejected_without_churn(
            make_catalog(item_types=[{"itemType": "", "fields": [], "creatorTypes": []}])
        )

    def test_200_with_duplicate_item_type_is_rejected(self):
        entry = {"itemType": "book", "fields": [], "creatorTypes": []}
        self.assert_200_rejected_without_churn(make_catalog(item_types=[entry, dict(entry)]))

    def test_200_with_non_array_fields_is_rejected(self):
        self.assert_200_rejected_without_churn(
            make_catalog(item_types=[{"itemType": "book", "fields": {}, "creatorTypes": []}])
        )

    def test_200_with_non_object_field_is_rejected(self):
        self.assert_200_rejected_without_churn(
            make_catalog(item_types=[{"itemType": "book", "fields": ["title"], "creatorTypes": []}])
        )

    def test_200_with_missing_field_name_is_rejected(self):
        self.assert_200_rejected_without_churn(
            make_catalog(item_types=[{"itemType": "book", "fields": [{}], "creatorTypes": []}])
        )

    def test_200_with_duplicate_field_name_is_rejected(self):
        self.assert_200_rejected_without_churn(
            make_catalog(
                item_types=[
                    {
                        "itemType": "book",
                        "fields": [{"field": "title"}, {"field": "title"}],
                        "creatorTypes": [],
                    }
                ]
            )
        )

    def test_200_with_empty_base_field_is_rejected(self):
        self.assert_200_rejected_without_churn(
            make_catalog(
                item_types=[
                    {
                        "itemType": "book",
                        "fields": [{"field": "bookTitle", "baseField": ""}],
                        "creatorTypes": [],
                    }
                ]
            )
        )

    def test_200_with_non_string_base_field_is_rejected(self):
        self.assert_200_rejected_without_churn(
            make_catalog(
                item_types=[
                    {
                        "itemType": "book",
                        "fields": [{"field": "bookTitle", "baseField": 7}],
                        "creatorTypes": [],
                    }
                ]
            )
        )

    def test_200_with_non_array_creator_types_is_rejected(self):
        self.assert_200_rejected_without_churn(
            make_catalog(item_types=[{"itemType": "book", "fields": [], "creatorTypes": {}}])
        )

    def test_200_with_non_object_creator_type_is_rejected(self):
        self.assert_200_rejected_without_churn(
            make_catalog(item_types=[{"itemType": "book", "fields": [], "creatorTypes": ["author"]}])
        )

    def test_200_with_missing_creator_type_name_is_rejected(self):
        self.assert_200_rejected_without_churn(
            make_catalog(item_types=[{"itemType": "book", "fields": [], "creatorTypes": [{}]}])
        )

    def test_200_with_duplicate_creator_type_is_rejected(self):
        self.assert_200_rejected_without_churn(
            make_catalog(
                item_types=[
                    {
                        "itemType": "book",
                        "fields": [],
                        "creatorTypes": [{"creatorType": "author"}, {"creatorType": "author"}],
                    }
                ]
            )
        )

    def test_200_with_virtual_base_field_is_accepted_and_retained(self):
        # `medium` is a virtual base concept in the real API, not an item field.
        body = make_catalog(
            version=9,
            item_types=[
                {
                    "itemType": "book",
                    "fields": [
                        {"field": "title"},
                        {"field": "artworkMedium", "baseField": "medium"},
                    ],
                    "creatorTypes": [{"creatorType": "author"}, {"creatorType": "editor"}],
                },
                {"itemType": "annotation", "fields": [], "creatorTypes": []},
            ],
        )
        self.server.status = 200
        self.server.body = body
        self.server.etag = '"etag-2"'
        code, message = self.run_refresh(self.url)
        self.assertEqual(code, refresh.EXIT_OK)
        self.assertIn("version 9", message)
        self.assertEqual(self.body_path.read_bytes(), body)
        published = json.loads(self.body_path.read_text(encoding="utf-8"))
        self.assertEqual(published["itemTypes"][0]["fields"][1]["baseField"], "medium")
        # Unrelated sections survive untouched.
        self.assertEqual(published["meta"], {"fields": {"date": {"type": "date"}}})
        self.assertEqual(published["csl"], {"styles": {}})
        self.assertEqual(published["locales"], [])

    # -- fail closed on mismatched pairs -----------------------------------

    def test_mismatched_pair_fails_closed_without_network(self):
        provenance = make_provenance(self.original_body, url=self.url)
        provenance["sha256"] = "0" * 64
        self.write_pair(self.original_body, provenance)
        self.server.status = 304
        with self.assertRaises(refresh.PairMismatchError):
            self.run_refresh(self.url)
        self.assertEqual(self.server.requests, [])
        self.assertEqual(self.body_path.read_bytes(), self.original_body)

    def test_version_mismatch_fails_closed(self):
        provenance = make_provenance(self.original_body, url=self.url)
        provenance["schema_version"] = 99
        self.write_pair(self.original_body, provenance)
        self.server.status = 304
        with self.assertRaises(refresh.PairMismatchError):
            self.run_refresh(self.url)
        self.assertEqual(self.server.requests, [])

    def test_mismatched_pair_is_not_overwritten_by_200(self):
        provenance = make_provenance(self.original_body, url=self.url)
        provenance["sha256"] = "0" * 64
        self.write_pair(self.original_body, provenance)
        self.server.status = 200
        self.server.body = make_body(version=8)
        with self.assertRaises(refresh.PairMismatchError):
            self.run_refresh(self.url)
        self.assertEqual(self.body_path.read_bytes(), self.original_body)
        self.assertEqual(
            json.loads(self.provenance_path.read_text(encoding="utf-8"))["sha256"], "0" * 64
        )

    def test_source_url_mismatch_fails_closed(self):
        provenance = make_provenance(self.original_body, url="https://api.zotero.org/schema")
        self.write_pair(self.original_body, provenance)
        self.server.status = 304
        with self.assertRaises(refresh.PairMismatchError):
            self.run_refresh(self.url)

    # -- interruption / publication recovery -------------------------------

    def test_interruption_during_second_replace_leaves_mismatch_that_fails_closed(self):
        new_body = make_body(version=8, marker="updated")
        real_replace = refresh.os.replace
        calls = {"count": 0}

        def flaky_replace(src, dst):
            calls["count"] += 1
            if calls["count"] == 2:
                raise KeyboardInterrupt("simulated interruption")
            return real_replace(src, dst)

        self.server.status = 200
        self.server.body = new_body
        self.server.etag = '"etag-2"'
        with mock.patch.object(refresh.os, "replace", side_effect=flaky_replace):
            with self.assertRaises(KeyboardInterrupt):
                self.run_refresh(self.url)

        # Body was replaced, provenance was not: the pair is now inconsistent.
        self.assertEqual(self.body_path.read_bytes(), new_body)
        self.assertEqual(
            json.loads(self.provenance_path.read_text(encoding="utf-8")), self.original_provenance
        )

        # Fail closed: the next refresh refuses to consume the mismatched pair.
        requests_before = len(self.server.requests)
        self.server.status = 304
        with self.assertRaises(refresh.PairMismatchError):
            self.run_refresh(self.url)
        self.assertEqual(len(self.server.requests), requests_before)

    def test_ordinary_second_replace_error_restores_previous_pair(self):
        new_body = make_body(version=8, marker="updated")
        real_replace = refresh.os.replace
        calls = {"count": 0}

        def failing_replace(src, dst):
            calls["count"] += 1
            if calls["count"] == 2:
                raise OSError("disk full")
            return real_replace(src, dst)

        self.server.status = 200
        self.server.body = new_body
        self.server.etag = '"etag-2"'
        with mock.patch.object(refresh.os, "replace", side_effect=failing_replace):
            with self.assertRaises(refresh.RefreshError):
                self.run_refresh(self.url)

        self.assertEqual(self.body_path.read_bytes(), self.original_body)
        self.assertEqual(
            json.loads(self.provenance_path.read_text(encoding="utf-8")), self.original_provenance
        )
        # No staging directories left behind.
        leftovers = [p.name for p in self.schema_dir.iterdir() if p.name.startswith(".zotero-schema-stage-")]
        self.assertEqual(leftovers, [])

    def test_ordinary_first_replace_error_restores_previous_pair(self):
        new_body = make_body(version=8, marker="updated")

        def failing_replace(src, dst):
            raise OSError("permission denied")

        self.server.status = 200
        self.server.body = new_body
        with mock.patch.object(refresh.os, "replace", side_effect=failing_replace):
            with self.assertRaises(refresh.RefreshError):
                self.run_refresh(self.url)

        self.assertEqual(self.body_path.read_bytes(), self.original_body)
        self.assertEqual(
            json.loads(self.provenance_path.read_text(encoding="utf-8")), self.original_provenance
        )

    # -- CLI ---------------------------------------------------------------

    def test_cli_returns_mismatch_exit_code_for_inconsistent_pair(self):
        provenance = make_provenance(self.original_body, url=self.url)
        provenance["sha256"] = "1" * 64
        self.write_pair(self.original_body, provenance)
        exit_code = refresh.main(["--url", self.url, "--schema-dir", str(self.schema_dir)])
        self.assertEqual(exit_code, refresh.EXIT_MISMATCH)

    def test_cli_returns_error_exit_code_for_http_failure(self):
        self.server.status = 503
        exit_code = refresh.main(["--url", self.url, "--schema-dir", str(self.schema_dir)])
        self.assertEqual(exit_code, refresh.EXIT_ERROR)
        self.assertEqual(self.body_path.read_bytes(), self.original_body)


class CheckedInSnapshotTestCase(unittest.TestCase):
    """Validate the checked-in official snapshot pair offline."""

    def test_checked_in_pair_is_consistent(self):
        schema_dir = refresh.DEFAULT_SCHEMA_DIR
        pair = refresh.load_existing_pair(schema_dir)
        self.assertEqual(pair.provenance["source_url"], refresh.OFFICIAL_URL)
        document = json.loads(pair.body.decode("utf-8"))
        self.assertEqual(document["version"], pair.provenance["schema_version"])
        self.assertEqual(pair.digest, pair.provenance["sha256"])
        self.assertIn("itemTypes", document)

    def test_checked_in_provenance_shape(self):
        provenance = json.loads(
            (refresh.DEFAULT_SCHEMA_DIR / refresh.PROVENANCE_FILENAME).read_text(encoding="utf-8")
        )
        self.assertEqual(sorted(provenance), sorted(refresh.PROVENANCE_KEYS))
        self.assertIsInstance(provenance["schema_version"], int)
        self.assertIsInstance(provenance["sha256"], str)
        self.assertTrue(provenance["etag"] is None or isinstance(provenance["etag"], str))

    def test_checked_in_catalog_covers_approved_fields(self):
        """The snapshot exposes the approved catalog-backed field names."""
        pair = refresh.load_existing_pair(refresh.DEFAULT_SCHEMA_DIR)
        document = json.loads(pair.body.decode("utf-8"))
        item_types = document.get("itemTypes")
        self.assertIsInstance(item_types, list)
        self.assertTrue(item_types)

        fields_by_type = {}
        for entry in item_types:
            self.assertIsInstance(entry, dict)
            self.assertIsInstance(entry.get("itemType"), str)
            fields = entry.get("fields")
            self.assertIsInstance(fields, list)
            names = []
            for field in fields:
                self.assertIsInstance(field, dict)
                name = field.get("field")
                self.assertIsInstance(name, str)
                if "baseField" in field:
                    self.assertIsInstance(field["baseField"], str)
                names.append(name)
            self.assertEqual(len(names), len(set(names)), f"duplicate field in {entry['itemType']}")
            fields_by_type[entry["itemType"]] = set(names)

        approved = {
            "title",
            "abstractNote",
            "shortTitle",
            "publicationTitle",
            "bookTitle",
            "conferenceName",
            "proceedingsTitle",
            "university",
            "publisher",
            "place",
            "date",
            "language",
            "volume",
            "issue",
            "pages",
            "edition",
            "series",
            "seriesTitle",
            "DOI",
            "ISBN",
            "ISSN",
            "url",
            "rights",
            "archive",
            "archiveLocation",
            "callNumber",
            "libraryCatalog",
            "extra",
        }
        observed = set().union(*fields_by_type.values())
        self.assertEqual(sorted(approved - observed), [])
        self.assertIn("journalArticle", fields_by_type)


if __name__ == "__main__":
    unittest.main()
