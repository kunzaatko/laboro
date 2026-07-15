# Beads Formulas — ZoteroMCP Orchestration

Beads formulas are declarative TOML workflow templates. `bd cook` turns a formula
into a **proto** (uninstantiated template); `bd mol pour` instantiates a durable
**molecule** (real issue graph with `bd-mol-...` IDs); `bd mol wisp` makes an
ephemeral one.

## Available formulas

| Formula | Purpose | When to use |
|---|---|---|
| `openspec-epic-runner` | Generic OpenSpec change → molecule: plan-review → implement → verify → dual-review → archive | Default for any change that doesn't fit a specialized formula |
| `rust-bootstrap` | Foundational crate skeleton + CLI surface (`mcp` / `index` subcommands) | First stage — no Rust code exists yet; dependency root for all four active changes |
| `trait-seam` | Adding a runtime behavior trait seam (OCR backend / chunker / storage adapter) with test double | Per ARCHITECTURE.md abstraction rules: traits for runtime seams only |
| `bugfix-runner` | Bug → molecule: research → update bead → fix → verify → dual-review → fix findings → commit | When the user reports a bug (error text, symptom, or failure description) instead of starting an OpenSpec change |
| `quality-pass-runner` | Editor-spotted quality findings → molecule: triage → route (human) → characterize → refactor → verify (behavior-preserving) → dual-review (retuned) → commit | When the user spots style/structure/quality issues in their editor (function too long, duplicate helpers, leaky visibility, convention violations) — pure refactors are beads-only |

## How to use (via beads-graph-builder agent)

The `beads-graph-builder` subagent reads an OpenSpec change and converts it into
a molecule using these formulas. The orchestrator delegates to it.

```bash
# 1. Cook the formula into a persisted proto (idempotent by proto-id)
bd cook .beads/formulas/openspec-epic-runner.formula.toml --persist

# 2. (Optional) preview the proto
bd formula show openspec-epic-runner

# 3. Dedup-check: does a molecule for this change already exist?
bd list --metadata-field spec_id --metadata-value openspec/changes/<change_name> --json

# 4. Pour the molecule with vars
bd mol pour <proto-id> \
  --var change_name=add-zotero-api-mcp-core \
  --var capability=mcp-tools \
  --var acceptance_cmd="just test" \
  --var epic_branch="epic/add-zotero-api-mcp-core"

# 5. Link every spawned issue to its OpenSpec spec path
bd update <issue-id> --spec-id openspec/changes/<change_name>/tasks.md

# 6. Push so the orchestrator and workers see the new graph
bd dolt push
```

## Bugfix workflow (bugfix-runner)

Bugfixes are beads-only — no OpenSpec change is poured from. The orchestrator
cooks/pours the formula directly because there is no spec to interpret. The
research and update-bead steps are orchestrator-owned; the implementer owns a
single fix leaf, and its session is reused for the post-review fixes (true
context continuation via `task_id` reuse).

```bash
# 1. Cook the formula into a persisted proto (idempotent by proto-id)
bd cook .beads/formulas/bugfix-runner.formula.toml --persist

# 2. Dedup-check: does a molecule for this bug already exist?
bd list --json | jq '.[] | select(.title | contains("<bug_summary keyword>"))'

# 3. Pour the molecule with vars
bd mol pour <proto-id> \
  --var bug_summary="chunk identity collision on resync" \
  --var error_text="thread 'main' panicked at src/chunking.rs:42..." \
  --var acceptance_cmd="cargo test chunk_identity" \
  --var bugfix_branch="fix/chunk-identity-collision"

# 4. Orchestrator owns steps 1 (research-bug) and 2 (update-implementer-bead):
#    - fan out ops-explore + ops-librarian for diagnosis
#    - set metadata on the fix-implement issue before delegating
bd update <fix-implement-id> --set-metadata error_description="..."
bd update <fix-implement-id> --set-metadata proposed_fix="..."
bd update <fix-implement-id> --set-metadata verification_cmd="cargo test chunk_identity"

# 5. Push so the implementer sees the updated metadata
bd dolt push

# 6. Orchestrator delegates step 3 (fix-implement) to beads-implementer, then runs
#    step 4 (verify) inline, then fans out dual adversarial review (parallel,
#    distinct focus), routes findings back to the SAME beads-implementer session
#    via task_id reuse (true context continuation), and delegates commit to
#    ops-git-expert on the bugfix branch.
```

## Quality pass workflow (quality-pass-runner)

Quality passes are beads-only for pure refactors (no behavior change) — the
route-decision human gate determines whether to stay beads-only or escalate to
OpenSpec. The core principle is **characterize before you cut**: freeze current
behavior with tests BEFORE refactoring, then verify the refactor preserved it.

Reviewer focus profiles are **retuned** for refactors:
- A = behavior preservation (tests protect old behavior? contracts drift? scope creep?)
- B = structural simplification (actually simpler? visibility discipline? traits at seams?)

```bash
# 1. Cook the formula into a persisted proto (idempotent by proto-id)
bd cook .beads/formulas/quality-pass-runner.formula.toml --persist

# 2. Dedup-check: does a molecule for this module already exist?
#    (Quality-pass molecules are beads-only — search by title/metadata,
#    not by --spec which finds spec-linked issues.)
bd list --json | jq '.[] | select(.title | contains("refactor") or contains("quality"))'

# 3. Pour the molecule with vars
bd mol pour <proto-id> \
  --var quality_findings="chunking::derive_id is 80 lines and duplicates logic from storage::hash_chunk; integrations module leaks pub types that should be pub(crate)" \
  --var module_scope="src/chunking.rs, src/integrations.rs" \
  --var acceptance_cmd="cargo nextest run -E 'package(zotero-mcp)'" \
  --var refactor_branch="refactor/extract-chunk-helper"

# 4. Orchestrator owns step 1 (intake-triage): cluster findings, classify
#    (pure-refactor vs behavior-change vs architecture-change), draft non-goals.
# 5. Step 2 (route-decision) is a human gate: user confirms routing + non-goals.
#    If OpenSpec is needed, orchestrator loads ops-plan/openspec-propose.
# 6. Step 3 (characterize-behavior): beads-implementer adds tests/snapshots to
#    freeze current behavior BEFORE refactoring. Save task_id for step 4.
# 7. Step 4 (implement-refactor): SAME beads-implementer session via task_id
#    reuse. Minimal diff, no speculative refactors, convention compliance.
# 8. Step 5 (verify): orchestrator runs acceptance_cmd (+ cargo mutants and
#    insta snapshot review for high-risk behavior-critical refactors).
# 9. Steps 6a+6b (dual review, parallel, retuned focus): A=behavior-preservation,
#    B=structural-simplification. Routes findings back via task_id reuse.
# 10. Step 8 (commit-and-close): ops-git-expert commits on refactor branch.
#     Human gate before close. Merge to main is separate human-gated decision.
```

## Gates model

Beads gates are **async-wait conditions, not command runners**. Two kinds:

- **Human gates** — `[steps] gate = { type = "human" }`. The blocked issue does not
  appear in `bd ready` until the orchestrator calls `bd gate resolve <id>`. Used
  for plan review, adversarial review sign-off, and archive approval.
- **Autonomous verification gates** — modeled as a task step carrying
  `acceptance_cmd` in `[steps.metadata]`. The orchestrator runs the acceptance
  command (e.g. `just test`, `cargo clippy`) and resolves the gate on pass.
  Beads does NOT run shell commands itself.

## CI gates to wire into git hooks (after rust-bootstrap)

`bd hooks install` manages git hooks with section markers that preserve user
content outside the beads section. Once the Rust crate exists (after the
`rust-bootstrap` molecule completes), add these to the pre-commit and pre-push
hooks so every local commit is autonomously verified:

```bash
cargo fmt -- --check
cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps
cargo nextest run --locked --all-features
```

Until then (no Rust code yet), the implementer runs these manually as its
build-check step.

## Agent roles

| Agent | Role | Formula interaction |
|---|---|---|
| `beads-orchestrator` (primary) | Controls cadence, fans out/in, resolves gates | Invokes beads-graph-builder to spawn molecules; launches dual adversarial-reviewers |
| `beads-graph-builder` (subagent, hidden) | OpenSpec change → molecule | Cooks/pours formulas; sets --spec-id on issues; dedup-checks |
| `beads-implementer` (subagent) | Claims leaf → implements → verifies → commits → submits | Works the leaf issues spawned by a molecule |
| `adversarial-reviewer` (subagent, hidden) | Independent epic review | Reviews the diff after the verification gate passes |
| `ops-git-expert` (subagent) | Git commit planning | Commits on epic branch at atomic checkpoints |

## End-to-end cadence (per epic)

```
1. beads-graph-builder   read OpenSpec change → cook/pour formula → spawn molecule → set --spec-id
2. bd dolt push          (issue sync — auto)
3. orchestrator          fan out: ops-explore (preflight) ∥ ops-librarian (verify APIs)
4. beads-implementer     bd ready --claim → implement → self-review → build-check → submit
5. orchestrator          run acceptance_cmd → resolve verification gate
6. orchestrator          fan out TWO adversarial-reviewers (parallel, distinct focus)
7. orchestrator fan-in   merge findings → route fixes → re-verify
8. orchestrator          resolve review gates → openspec-archive-change skill → archive
9. orchestrator          bd close root → bd dolt push → report (no merge to main without approval)
```

## References

- Beads formula docs: https://github.com/gastownhall/beads/blob/main/docs/workflows/formulas.md
- Beads CLI reference: https://github.com/gastownhall/beads/blob/main/docs/CLI_REFERENCE.md
- Beads sync concepts: https://github.com/gastownhall/beads/blob/main/docs/core-concepts/sync-concepts.md
- Gas Town orchestration patterns: https://github.com/gastownhall/gastown
- OpenCode agents docs: https://opencode.ai/docs/agents
- OpenSpec docs: https://github.com/Fission-AI/OpenSpec/blob/main/README.md
