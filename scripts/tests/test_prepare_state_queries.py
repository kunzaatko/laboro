#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Tests for scripts/prepare_state_queries.py.

Every subprocess is mocked: no test installs a tool, touches a real database or
runs a Rust build. Tests exercise command assembly, the pinned-version guard,
environment overrides, ``--check`` behaviour and temporary-database cleanup.

This file is a PEP 723 inline-script-metadata executable: the shebang runs it
with ``uv run --script``, and the ``sys.path`` setup below lets it also be run
as a plain script or through ``python -m unittest``.
"""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence
from unittest import mock

SCRIPTS_DIR = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SCRIPTS_DIR))

import prepare_state_queries as prepare  # noqa: E402

VERSION_OUTPUT = "sqlx-cli-sqlx 0.9.0\n"


class Completed:
    """Stand-in for ``subprocess.CompletedProcess``."""

    def __init__(self, returncode: int = 0, stdout: str = "", stderr: str = "") -> None:
        self.returncode = returncode
        self.stdout = stdout
        self.stderr = stderr


class MockRunner:
    """Records every child invocation and scripts per-command results.

    Mirrors real ``subprocess.run`` semantics for the capture flags: without
    ``capture_output=True`` the captured streams stay ``None``, so a caller that
    forgets to request them cannot read the version banner.
    """

    def __init__(self, version_output: str = VERSION_OUTPUT, version_status: int = 0) -> None:
        self.version_output = version_output
        self.version_status = version_status
        self.calls: List[Dict[str, Any]] = []
        self.fail_on: Optional[str] = None
        # Side effects a real command would produce; used to prove cleanup.
        self.side_effects: List[Any] = []

    def __call__(
        self,
        command: Sequence[str],
        *,
        cwd: Any = None,
        env: Optional[Dict[str, str]] = None,
        capture_output: bool = False,
        text: bool = False,
        check: bool = False,
        **kwargs: Any,
    ):
        command = [str(part) for part in command]
        self.calls.append(
            {
                "command": command,
                "cwd": cwd,
                "env": env,
                "capture_output": capture_output,
                "text": text,
                "check": check,
                "kwargs": kwargs,
            }
        )
        if command == prepare.version_command():
            if capture_output:
                return Completed(self.version_status, self.version_output)
            return Completed(self.version_status)
        if self.fail_on is not None and self.fail_on in command:
            return Completed(1, "", f"{self.fail_on} exploded")
        for effect in self.side_effects:
            effect(command, env or {})
        return Completed(0)

    @property
    def version_call(self) -> Dict[str, Any]:
        return next(call for call in self.calls if call["command"] == prepare.version_command())

    @property
    def non_version_commands(self) -> List[List[str]]:
        return [call["command"] for call in self.calls if call["command"] != prepare.version_command()]

    def commands_named(self, verb: str) -> List[List[str]]:
        return [command for command in self.non_version_commands if verb in command]


def make_repo(directory: Path, *, migrations: bool = True, metadata: bool = True) -> Path:
    root = directory / "repo"
    root.mkdir(parents=True)
    if migrations:
        (root / "migrations").mkdir()
        (root / "migrations" / "0001_state.sql").write_text("CREATE TABLE t (id INTEGER);\n", encoding="utf-8")
    if metadata:
        (root / ".sqlx").mkdir()
        (root / ".sqlx" / "query-existing.json").write_text("{}\n", encoding="utf-8")
    return root


class ScriptTestCase(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.temporary_root = Path(self._tmp.name)
        self.runner = MockRunner()

    def run_prepare(self, root: Path, *, check: bool = False, environment: Optional[Dict[str, str]] = None):
        if environment is None:
            environment = {"DATABASE_URL": "sqlite:///should-be-overridden.db", "PATH": "/bin"}
        return prepare.prepare_state_queries(repo_root=root, check=check, run=self.runner, environment=environment)


class CommandAssemblyTests(ScriptTestCase):
    def test_prepare_assembles_documented_command_sequence(self):
        root = make_repo(self.temporary_root)
        self.assertEqual(self.run_prepare(root), prepare.EXIT_OK)

        commands = self.runner.non_version_commands
        self.assertEqual(len(commands), 3)
        self.assertEqual(commands[0][:4], ["cargo", "sqlx", "database", "create"])
        self.assertEqual(commands[1][:5], ["cargo", "sqlx", "migrate", "run", "--source"])
        self.assertEqual(commands[2][:4], ["cargo", "sqlx", "prepare", "--workspace"])

        migrate = commands[1]
        self.assertEqual(migrate[migrate.index("--source") + 1], str(root / "migrations"))

        prepared = commands[2]
        self.assertNotIn("--check", prepared)
        separator = prepared.index("--")
        self.assertEqual(prepared[separator + 1 :], ["--all-targets", "--all-features", "--locked"])

    def test_check_mode_adds_check_flag_and_keeps_cargo_args(self):
        root = make_repo(self.temporary_root)
        self.assertEqual(self.run_prepare(root, check=True), prepare.EXIT_OK)

        prepared = self.runner.commands_named("prepare")
        self.assertEqual(len(prepared), 1)
        self.assertIn("--check", prepared[0])
        separator = prepared[0].index("--")
        self.assertEqual(prepared[0][separator + 1 :], ["--all-targets", "--all-features", "--locked"])

    def test_every_command_runs_from_the_repository_root(self):
        root = make_repo(self.temporary_root)
        self.run_prepare(root)
        for call in self.runner.calls:
            self.assertEqual(Path(call["cwd"]), root)

    def test_dotenv_loading_is_disabled_for_every_command(self):
        root = make_repo(self.temporary_root)
        self.run_prepare(root)
        for command in self.runner.non_version_commands:
            self.assertIn("--no-dotenv", command)


class EnvironmentTests(ScriptTestCase):
    def test_database_url_and_offline_flag_are_overridden(self):
        root = make_repo(self.temporary_root)
        self.run_prepare(root)
        for call in self.runner.calls:
            if call["command"] == prepare.version_command():
                continue
            environment = call["env"]
            self.assertEqual(environment["SQLX_OFFLINE"], "false")
            self.assertNotEqual(environment["DATABASE_URL"], "sqlite:///should-be-overridden.db")
            self.assertTrue(environment["DATABASE_URL"].startswith("sqlite:"))
            self.assertEqual(environment["PATH"], "/bin", "unrelated environment must be preserved")
            self.assertIn(environment["DATABASE_URL"], call["command"])

    def test_database_url_matches_database_create_argument(self):
        root = make_repo(self.temporary_root)
        self.run_prepare(root)
        created = self.runner.commands_named("database")[0]
        url = created[created.index("--database-url") + 1]
        for command in self.runner.non_version_commands:
            self.assertIn(url, command)

    def test_database_url_is_never_the_committed_metadata(self):
        root = make_repo(self.temporary_root)
        self.run_prepare(root)
        url = self.runner.non_version_commands[0][-1]
        self.assertNotIn(str(root / ".sqlx"), url)
        self.assertNotIn(str(root / "migrations"), url)


class TemporaryDatabaseTests(ScriptTestCase):
    def test_temporary_database_is_removed_after_success(self):
        root = make_repo(self.temporary_root)

        def create_database(command, environment):
            path = environment["DATABASE_URL"][len("sqlite://") :]
            for suffix in ("", "-wal", "-shm"):
                Path(f"{path}{suffix}").write_text("x", encoding="utf-8")

        self.runner.side_effects.append(create_database)
        self.assertEqual(self.run_prepare(root), prepare.EXIT_OK)

        url = self.runner.non_version_commands[0][-1]
        database_path = Path(url[len("sqlite://") :])
        self.assertFalse(database_path.exists())
        self.assertFalse(Path(f"{database_path}-wal").exists())
        self.assertFalse(Path(f"{database_path}-shm").exists())
        self.assertFalse(database_path.parent.exists(), "temporary directory must be removed")

    def test_temporary_database_is_removed_after_failure(self):
        root = make_repo(self.temporary_root)
        self.runner.fail_on = "prepare"

        def create_database(command, environment):
            Path(environment["DATABASE_URL"][len("sqlite://") :]).write_text("x", encoding="utf-8")

        self.runner.side_effects.append(create_database)
        with self.assertRaises(prepare.PreparationError):
            self.run_prepare(root)
        database_path = Path(self.runner.non_version_commands[0][-1][len("sqlite://") :])
        self.assertFalse(database_path.exists())

    def test_failure_in_any_step_stops_the_sequence(self):
        expected = {
            "database": ["database"],
            "migrate": ["database", "migrate"],
            "prepare": ["database", "migrate", "prepare"],
        }
        for verb, executed_verbs in expected.items():
            with self.subTest(verb=verb):
                self.runner = MockRunner()
                self.runner.fail_on = verb
                root = make_repo(self.temporary_root / verb)
                with self.assertRaises(prepare.PreparationError) as caught:
                    self.run_prepare(root)
                self.assertIn(verb, str(caught.exception))
                executed = [
                    next(name for name in executed_verbs if name in command)
                    for command in self.runner.non_version_commands
                ]
                self.assertEqual(executed, executed_verbs)


class VersionGuardTests(ScriptTestCase):
    def test_wrong_version_fails_with_pinned_install_command(self):
        self.runner = MockRunner(version_output="sqlx-cli-sqlx 0.8.6\n")
        root = make_repo(self.temporary_root)
        with self.assertRaises(prepare.PreparationError) as caught:
            self.run_prepare(root)
        message = str(caught.exception)
        self.assertIn("0.8.6", message)
        self.assertIn(prepare.SQLX_CLI_INSTALL_COMMAND, message)
        self.assertEqual(self.runner.non_version_commands, [], "no work starts with an unpinned CLI")

    def test_missing_cli_fails_with_pinned_install_command(self):
        def missing(command, **kwargs):
            if list(command) == prepare.version_command():
                raise FileNotFoundError("cargo-sqlx")
            raise AssertionError("no other command may run")

        root = make_repo(self.temporary_root)
        with self.assertRaises(prepare.PreparationError) as caught:
            prepare.prepare_state_queries(repo_root=root, run=missing, environment={})
        self.assertIn(prepare.SQLX_CLI_INSTALL_COMMAND, str(caught.exception))

    def test_version_command_failure_is_reported(self):
        self.runner = MockRunner(version_status=101, version_output="")
        root = make_repo(self.temporary_root)
        with self.assertRaises(prepare.PreparationError) as caught:
            self.run_prepare(root)
        self.assertIn("101", str(caught.exception))
        self.assertIn(prepare.SQLX_CLI_INSTALL_COMMAND, str(caught.exception))

    def test_pinned_install_command_is_the_approved_one(self):
        self.assertEqual(
            prepare.SQLX_CLI_INSTALL_COMMAND,
            "cargo install sqlx-cli --version 0.9.0 --no-default-features --features sqlite --locked",
        )

    def test_real_cargo_sqlx_banner_is_accepted(self):
        # The genuine CLI prints `sqlx-cli-sqlx 0.9.0`; the plain form must also work.
        for index, banner in enumerate(("sqlx-cli-sqlx 0.9.0\n", "sqlx-cli 0.9.0\n", "sqlx-cli-sqlx v0.9.0\n")):
            with self.subTest(banner=banner):
                self.runner = MockRunner(version_output=banner)
                root = make_repo(self.temporary_root / f"accepted-{index}")
                self.assertEqual(self.run_prepare(root), prepare.EXIT_OK)

    def test_version_call_requests_captured_text_output(self):
        # Regression: without capture_output/text the real subprocess.run leaves
        # stdout/stderr as None, so the version guard rejected the correct CLI.
        root = make_repo(self.temporary_root)
        self.assertEqual(self.run_prepare(root), prepare.EXIT_OK)
        call = self.runner.version_call
        self.assertIs(call["capture_output"], True)
        self.assertIs(call["text"], True)
        self.assertIs(call["check"], False)
        for command in self.runner.non_version_commands:
            for other in self.runner.calls:
                if other["command"] == command:
                    self.assertIs(other["capture_output"], False, "streaming work output must not be captured")

    def test_uncaptured_version_output_is_rejected_instead_of_masked(self):
        def uncaptured(command, *, capture_output=False, **kwargs):
            self.assertIs(capture_output, True, "version call must request capture_output")
            return Completed(0, None, None)

        root = make_repo(self.temporary_root)
        with self.assertRaises(prepare.PreparationError) as caught:
            prepare.prepare_state_queries(repo_root=root, run=uncaptured, environment={})
        self.assertIn("unrecognised version", str(caught.exception))
        self.assertIn(prepare.SQLX_CLI_INSTALL_COMMAND, str(caught.exception))

    def test_false_version_matches_are_rejected(self):
        for index, banner in enumerate(
            (
                "sqlx-cli-sqlx 0.9.0-rc.1\n",
                "sqlx-cli-sqlx 0.9.01\n",
                "sqlx-cli-sqlx 10.9.0\n",
                "sqlx-cli-sqlx 0.9.0-alpha\n",
                "some-other-tool 0.9.0\n",
                "note: 0.9.0 is mentioned in a dependency list\n",
            )
        ):
            with self.subTest(banner=banner):
                self.runner = MockRunner(version_output=banner)
                root = make_repo(self.temporary_root / f"rejected-{index}")
                with self.assertRaises(prepare.PreparationError) as caught:
                    self.run_prepare(root)
                self.assertIn(prepare.SQLX_CLI_INSTALL_COMMAND, str(caught.exception))
                self.assertEqual(self.runner.non_version_commands, [])

    def test_parse_cli_version_requires_exact_stable_token(self):
        self.assertEqual(prepare.parse_cli_version("sqlx-cli-sqlx 0.9.0\n"), "0.9.0")
        self.assertEqual(prepare.parse_cli_version("sqlx-cli 0.9.0\n"), "0.9.0")
        for rejected in ("sqlx-cli-sqlx 0.9.0-rc.1", "sqlx-cli-sqlx 0.9.01", "nothing here", "sqlx 0.9.0"):
            with self.subTest(rejected=rejected):
                self.assertIsNone(prepare.parse_cli_version(rejected))


class CheckModeTests(ScriptTestCase):
    def test_check_never_creates_missing_metadata(self):
        root = make_repo(self.temporary_root, metadata=False)
        with self.assertRaises(prepare.PreparationError) as caught:
            self.run_prepare(root, check=True)
        self.assertIn("never creates it", str(caught.exception))
        self.assertFalse((root / ".sqlx").exists())
        self.assertEqual(self.runner.non_version_commands, [], "check must not run prepare without metadata")

    def test_check_reports_stale_metadata_exit_code(self):
        # Regression: without an injected runner this test called the real
        # subprocess path and could pass on a missing CLI or a non-workspace
        # directory instead of the actual stale-metadata check.
        root = make_repo(self.temporary_root)
        self.runner.fail_on = "prepare"
        environment = {"DATABASE_URL": "sqlite:///should-be-overridden.db", "PATH": "/bin"}
        with mock.patch.object(prepare.sys, "stderr"):
            exit_code = prepare.main(
                ["--check", "--repo-root", str(root)], run=self.runner, environment=environment
            )
        self.assertEqual(exit_code, prepare.EXIT_STALE)

        executed = [
            next(verb for verb in ("database", "migrate", "prepare") if verb in command)
            for command in self.runner.non_version_commands
        ]
        self.assertEqual(executed, ["database", "migrate", "prepare"], "the stale path must be reached")
        self.assertIs(self.runner.version_call["capture_output"], True)
        prepared = self.runner.commands_named("prepare")
        self.assertEqual(len(prepared), 1, "prepare --check must run exactly once")
        self.assertIn("--check", prepared[0])

    def test_check_cli_failure_starts_no_child_work(self):
        # False-guard regression: a broken/absent CLI or wrong version must not
        # start any child work, so it can never masquerade as a genuine
        # stale-metadata result produced by `prepare --check`.
        for index, name in enumerate(("missing-cli", "wrong-version")):
            with self.subTest(case=name):
                root = make_repo(self.temporary_root / f"guard-{index}")
                if name == "missing-cli":

                    def runner(command, **kwargs):
                        raise FileNotFoundError("cargo-sqlx")

                else:
                    runner = MockRunner(version_output="sqlx-cli-sqlx 0.8.6\n")

                with mock.patch.object(prepare.sys, "stderr"):
                    exit_code = prepare.main(["--check", "--repo-root", str(root)], run=runner, environment={})
                self.assertNotEqual(exit_code, prepare.EXIT_OK)
                if name != "missing-cli":
                    self.assertEqual(runner.non_version_commands, [], "the version guard must stop all work")

    def test_prepare_failure_still_exits_error(self):
        root = make_repo(self.temporary_root)
        self.runner.fail_on = "prepare"
        with mock.patch.object(prepare.sys, "stderr"):
            exit_code = prepare.main(["--prepare", "--repo-root", str(root)], run=self.runner, environment={})
        self.assertEqual(exit_code, prepare.EXIT_ERROR)
        self.assertEqual(len(self.runner.commands_named("prepare")), 1)

    def test_check_does_not_create_metadata_directory_entries(self):
        root = make_repo(self.temporary_root)
        before = sorted(path.name for path in (root / ".sqlx").iterdir())
        self.assertEqual(self.run_prepare(root, check=True), prepare.EXIT_OK)
        after = sorted(path.name for path in (root / ".sqlx").iterdir())
        self.assertEqual(before, after)

    def test_prepare_bootstraps_missing_metadata_directory(self):
        root = make_repo(self.temporary_root, metadata=False)
        self.assertEqual(self.run_prepare(root), prepare.EXIT_OK)
        self.assertTrue((root / ".sqlx").is_dir())


class RepositoryLayoutTests(ScriptTestCase):
    def test_missing_migrations_directory_fails_before_any_command(self):
        root = make_repo(self.temporary_root, migrations=False)
        with self.assertRaises(prepare.PreparationError) as caught:
            self.run_prepare(root)
        self.assertIn("migrations", str(caught.exception))
        self.assertEqual(self.runner.calls, [])


class SqliteUrlTests(unittest.TestCase):
    def test_plain_path_round_trips(self):
        url = prepare.sqlite_url(Path("/tmp/db.sqlite"))
        self.assertEqual(url, "sqlite:///tmp/db.sqlite")

    def test_special_characters_are_percent_encoded(self):
        url = prepare.sqlite_url(Path("/tmp/a b/c'd.sqlite"))
        self.assertNotIn(" ", url)
        self.assertNotIn("'", url)
        self.assertIn("%20", url)
        self.assertIn("%27", url)

    def test_non_ascii_path_is_encoded_as_utf8_bytes(self):
        url = prepare.sqlite_url(Path("/tmp/ü.sqlite"))
        self.assertIn("%C3%BC", url)
        self.assertTrue(url.startswith("sqlite:///"))

    def test_relative_path_is_made_absolute(self):
        url = prepare.sqlite_url(Path("state-queries.db"))
        self.assertTrue(url.startswith("sqlite:///"))


class CliSurfaceTests(unittest.TestCase):
    def test_help_lists_both_modes(self):
        help_text = prepare.build_parser().format_help()
        self.assertIn("--prepare", help_text)
        self.assertIn("--check", help_text)

    def test_prepare_and_check_are_mutually_exclusive(self):
        with self.assertRaises(SystemExit):
            prepare.build_parser().parse_args(["--prepare", "--check"])


if __name__ == "__main__":
    unittest.main()
