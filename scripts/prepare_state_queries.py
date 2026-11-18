#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Prepare or verify the committed SQLx offline query metadata.

This is a developer-only maintenance helper; it is NOT a build requirement and
no normal Rust build runs it. It drives the official ``cargo sqlx`` CLI to
regenerate (or verify) the checked-in ``.sqlx/`` metadata for the workspace's
checked ``query!``/``query_as!`` macros, using an ephemeral SQLite database.

Contract:

* The CLI is never auto-installed. ``cargo sqlx --version`` must resolve to
  exactly ``0.9.0``; anything else fails with the pinned install command.
* The database is a test-owned temporary SQLite file created by this script.
  ``DATABASE_URL`` is overridden to that file for every child command, with
  ``SQLX_OFFLINE=false`` so the macros talk to the database. ``--no-dotenv`` is
  passed so a developer's ``.env`` cannot redirect the target database.
* No ``.env`` is read, written or printed, no credentials are used, and no
  external service is contacted: SQLite is a local file.
* Migrations run from the repository's ``migrations/`` directory and the
  metadata is written to (or checked against) the repository's ``.sqlx/``.

Modes:

* ``--prepare`` (default) - recreate the metadata. Missing ``.sqlx/`` is
  bootstrapped; the temporary database and its WAL/SHM sidecars are always
  removed afterwards.
* ``--check`` - verify that the committed metadata is current without changing
  it. ``--check`` fails when ``.sqlx/`` is absent; it never repairs metadata.
  (``cargo sqlx prepare --check`` also needs a live database, so the same
  temporary SQLite database is used.)

Only the Python standard library is used (no third-party dependencies).

This file is a PEP 723 inline-script-metadata executable: the shebang runs it
with ``uv run --script``, which resolves the declared ``requires-python`` (and
the empty dependency set) before executing.

Usage:
    ./scripts/prepare_state_queries.py --prepare
    ./scripts/prepare_state_queries.py --check
    uv run --script scripts/prepare_state_queries.py --check
"""

from __future__ import annotations

import argparse
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import List, Mapping, Optional, Sequence, Tuple

REPO_ROOT = Path(__file__).resolve().parent.parent
MIGRATIONS_DIRNAME = "migrations"
METADATA_DIRNAME = ".sqlx"

SQLX_CLI_VERSION = "0.9.0"
SQLX_CLI_INSTALL_COMMAND = (
    f"cargo install sqlx-cli --version {SQLX_CLI_VERSION} --no-default-features --features sqlite --locked"
)

# Arguments forwarded to `cargo rustc` by `cargo sqlx prepare -- ...`, so the
# metadata covers every workspace target and feature combination.
PREPARE_CARGO_ARGS: Tuple[str, ...] = ("--all-targets", "--all-features", "--locked")

EXIT_OK = 0
EXIT_ERROR = 1
EXIT_STALE = 2


class PreparationError(Exception):
    """A step failed; the checked-in metadata was not (intentionally) modified."""


def _format_command(command: Sequence[str]) -> str:
    return shlex.join(str(part) for part in command)


def version_command() -> List[str]:
    return ["cargo", "sqlx", "--version"]


def database_create_command(database_url: str) -> List[str]:
    return ["cargo", "sqlx", "database", "create", "--no-dotenv", "--database-url", database_url]


def migrate_run_command(migrations_dir: Path, database_url: str) -> List[str]:
    return [
        "cargo",
        "sqlx",
        "migrate",
        "run",
        "--source",
        str(migrations_dir),
        "--no-dotenv",
        "--database-url",
        database_url,
    ]


def prepare_command(check: bool, database_url: str) -> List[str]:
    command = ["cargo", "sqlx", "prepare", "--workspace"]
    if check:
        command.append("--check")
    command.extend(["--no-dotenv", "--database-url", database_url, "--"])
    command.extend(PREPARE_CARGO_ARGS)
    return command


def sqlite_url(path: Path) -> str:
    """Return a ``sqlite://`` URL for an absolute path, percent-encoding it.

    Path characters outside the RFC 3986 unreserved set (plus the path
    separators ``/`` and ``!``) are percent-encoded bytewise as UTF-8, so
    spaces, quotes and non-ASCII directory names survive the URL round trip.
    """
    absolute = str(Path(os.path.abspath(path)))
    encoded = "".join(char if _is_url_safe(char) else _percent(char) for char in absolute)
    return f"sqlite://{encoded}"


def _is_url_safe(char: str) -> bool:
    return char in "-._~/!" or (char.isascii() and char.isalnum())


def _percent(char: str) -> str:
    return "".join(f"%{byte:02X}" for byte in char.encode("utf-8"))


def child_environment(base: Mapping[str, str], database_url: str) -> dict:
    """Return the child environment: overridden database, offline mode disabled."""
    environment = dict(base)
    environment["DATABASE_URL"] = database_url
    environment["SQLX_OFFLINE"] = "false"
    return environment


# `cargo sqlx --version` prints a cargo-subcommand banner such as
# ``sqlx-cli-sqlx 0.9.0``; some builds print the plain ``sqlx-cli 0.9.0`` form.
# The version must be the stable release token itself, not a pre-release such as
# ``0.9.0-rc.1`` and not a longer number such as ``0.9.01``, so the banner line
# must consist of the program name and exactly one ``MAJOR.MINOR.PATCH`` token.
VERSION_LINE_PATTERN = re.compile(r"^(?:sqlx-cli-sqlx|sqlx-cli)\s+v?(?P<version>\S+)\s*$")
STABLE_VERSION_PATTERN = re.compile(r"^(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)$")


def parse_cli_version(output: str) -> Optional[str]:
    """Return the version reported by a ``sqlx-cli`` banner line, if any.

    Only the exact stable token is returned; a pre-release (``0.9.0-rc.1``) or
    a non-canonical number (``0.9.01``) yields ``None`` and therefore fails the
    guard instead of being normalised into an accepted version.
    """
    for line in output.splitlines():
        match = VERSION_LINE_PATTERN.match(line.strip())
        if match:
            version = match.group("version")
            return version if STABLE_VERSION_PATTERN.match(version) else None
    return None


def check_cli_version(run, *, cwd: Path) -> None:
    """Fail unless the installed ``cargo sqlx`` reports the pinned version."""
    try:
        # `capture_output`/`text` are mandatory: without them the real
        # `subprocess.run` leaves `stdout`/`stderr` as `None` and the version
        # banner is unreadable, so a correct CLI would fail the guard.
        completed = run(
            version_command(), cwd=str(cwd), env=os.environ.copy(), capture_output=True, text=True, check=False
        )
    except OSError as exc:
        raise PreparationError(
            f"cannot run {_format_command(version_command())}: {exc}\n"
            f"install the pinned CLI with: {SQLX_CLI_INSTALL_COMMAND}"
        ) from exc
    output = f"{completed.stdout or ''}\n{completed.stderr or ''}"
    if completed.returncode != 0:
        raise PreparationError(
            f"{_format_command(version_command())} failed with exit status {completed.returncode}:\n"
            f"{output.strip()}\n"
            f"install the pinned CLI with: {SQLX_CLI_INSTALL_COMMAND}"
        )
    reported = parse_cli_version(output)
    if reported != SQLX_CLI_VERSION:
        found = f"{reported} is installed" if reported else "an unrecognised version is installed"
        raise PreparationError(
            f"cargo sqlx {found}, but {SQLX_CLI_VERSION} is required.\n"
            f"install the pinned CLI with: {SQLX_CLI_INSTALL_COMMAND}"
        )


def run_command(command: Sequence[str], *, cwd: Path, environment: Mapping[str, str], run) -> None:
    completed = run([str(part) for part in command], cwd=str(cwd), env=dict(environment), check=False)
    if completed.returncode != 0:
        raise PreparationError(f"{_format_command(command)} failed with exit status {completed.returncode}")


def remove_database_files(database_path: Path) -> None:
    """Remove the temporary SQLite database and any WAL/SHM sidecars."""
    for suffix in ("", "-wal", "-shm", "-journal"):
        candidate = Path(f"{database_path}{suffix}")
        try:
            candidate.unlink()
        except FileNotFoundError:
            continue


def prepare_state_queries(
    *,
    repo_root: Path = REPO_ROOT,
    check: bool = False,
    run=subprocess.run,
    environment: Optional[Mapping[str, str]] = None,
) -> int:
    """Run one prepare/check cycle. Returns the process exit code.

    ``run`` must accept ``(command, cwd=..., env=...)`` and return an object with
    ``returncode``/``stdout``/``stderr``; unit tests inject a mock there.
    """
    base_environment = os.environ if environment is None else environment
    migrations_dir = repo_root / MIGRATIONS_DIRNAME
    metadata_dir = repo_root / METADATA_DIRNAME
    if not migrations_dir.is_dir():
        raise PreparationError(f"migrations directory is missing: {migrations_dir}")

    check_cli_version(run, cwd=repo_root)

    # `cargo sqlx prepare` changes the committed metadata; in check mode nothing
    # may be created, so an absent metadata directory fails instead of being
    # repaired.
    if check:
        if not metadata_dir.is_dir():
            raise PreparationError(
                f"{metadata_dir} is missing; --check verifies committed metadata and never creates it.\n"
                "run the prepare recipe first and commit the result"
            )
    else:
        metadata_dir.mkdir(parents=True, exist_ok=True)

    temporary = tempfile.mkdtemp(prefix="zotero-mcp-sqlx-")
    database_path = Path(temporary) / "state-queries.db"
    try:
        database_url = sqlite_url(database_path)
        child_env = child_environment(base_environment, database_url)
        run_command(database_create_command(database_url), cwd=repo_root, environment=child_env, run=run)
        migrate_command = migrate_run_command(migrations_dir, database_url)
        run_command(migrate_command, cwd=repo_root, environment=child_env, run=run)
        run_command(prepare_command(check, database_url), cwd=repo_root, environment=child_env, run=run)
    finally:
        remove_database_files(database_path)
        shutil.rmtree(temporary, ignore_errors=True)

    if check:
        print(f"SQLx offline metadata in {metadata_dir} is up to date")
    else:
        print(f"Regenerated SQLx offline metadata in {metadata_dir}")
    return EXIT_OK


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--prepare",
        dest="check",
        action="store_false",
        help="regenerate .sqlx metadata against a temporary SQLite database (default)",
    )
    mode.add_argument(
        "--check",
        dest="check",
        action="store_true",
        help="verify committed .sqlx metadata without changing it (fails when absent)",
    )
    parser.set_defaults(check=False)
    parser.add_argument(
        "--repo-root",
        default=str(REPO_ROOT),
        help="repository root holding migrations/ and .sqlx/ (default: this checkout)",
    )
    return parser


def main(
    argv: Optional[List[str]] = None,
    *,
    run=subprocess.run,
    environment: Optional[Mapping[str, str]] = None,
) -> int:
    """CLI entry point; ``run``/``environment`` are injection seams for tests.

    The defaults keep the real CLI behaviour: child processes run through
    ``subprocess.run`` with the inherited environment.
    """
    args = build_parser().parse_args(argv)
    try:
        return prepare_state_queries(
            repo_root=Path(args.repo_root), check=args.check, run=run, environment=environment
        )
    except PreparationError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return EXIT_STALE if args.check else EXIT_ERROR

if __name__ == "__main__":
    sys.exit(main())
