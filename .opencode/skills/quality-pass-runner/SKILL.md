---
name: quality-pass-runner
description: Run a code-quality refactoring pass from editor-spotted findings. Use when the user reports style, structure, visibility, duplication, or convention issues they found while reviewing code — and wants to refactor them through the agentic pipeline. The agent must define and confirm the module scope, refactor branch, and plan with the user BEFORE creating the molecule.
license: MIT
compatibility: Requires bd CLI and the quality-pass-runner beads formula at .beads/formulas/quality-pass-runner.formula.toml.
metadata:
  author: zotero-mcp
  version: "1.0"
---

# Quality Pass Runner

Run a behavior-preserving code-quality refactoring pass from editor-spotted
findings, using the `quality-pass-runner` beads formula. Pure refactors (no
behavior change) are beads-only — no OpenSpec delta spec.

## Core principle

**Characterize before you cut.** Freeze current behavior with tests BEFORE
refactoring begins. The verify step then answers "did behavior change?" rather
than just "do tests pass?".

## Input

The user provides editor-spotted quality observations, such as:
- function too long
- duplicate helpers across modules
- leaky visibility (pub types that should be pub(crate))
- premature abstraction (trait that should be concrete per ARCHITECTURE.md)
- error-handling convention violations (anyhow vs thiserror boundary)
- module organization issues

## Steps

### 1. Analyze and cluster the findings

Read the user's raw findings and group them by:
- same file / same module
- same root cause
- same verification strategy
- same expected reviewer concern

Do NOT batch merely because the editor showed them all at once. One molecule
per cohesive cluster.

### 2. Classify each cluster

For each cluster, determine which routing path it belongs on:

- **pure-refactor** (no behavior change) → beads-only path
- **behavior-change** → escalate to OpenSpec
- **architecture-change** → escalate to OpenSpec

Rules:
- If the observation is "this code is ugly" but behavior is unchanged → beads-only
- If the observation is "this code is ugly because the architecture is wrong,
  and that architecture is part of the contract" → OpenSpec

Reference: OpenSpec concepts.md says "if implementation can change without
changing externally visible behavior, it likely does not belong in the spec."

### 3. Derive the molecule parameters

From the findings, derive:
- `module_scope` — which module/file(s) are being refactored (e.g. `src/chunking.rs, src/integrations.rs`)
- `refactor_branch` — git branch name (e.g. `refactor/extract-chunk-helper`)
- `acceptance_cmd` — verification command (default `just test`; narrow to module-specific tests if they exist, e.g. `cargo nextest run -E 'package(zotero-mcp)'`)
- `quality_findings` — the clustered findings, ready for the formula var

### 4. Draft non-goals (scope lock)

Write explicit non-goals to prevent scope creep. Examples:
- Do not redesign the module
- Do not change public API
- Do not introduce new dependencies
- Do not touch unrelated helpers
- Do not re-architect unless tests prove the current structure is unsalvageable

### 5. CONFIRM WITH THE USER (mandatory gate — do NOT skip)

Before creating the molecule, present the full plan to the user using the
**`question` tool**. Structure the confirmation as:

```
Quality Pass Plan
=================

Findings clustered into N group(s):

1. <cluster name>
   Files: <file paths>
   Classification: pure-refactor | behavior-change | architecture-change
   Finding: <observation>

Module scope: <proposed value>
Refactor branch: <proposed value>
Acceptance command: <proposed value>

Non-goals:
- <non-goal 1>
- <non-goal 2>

Routing:
- <N clusters are pure-refactor → beads-only>
- <M clusters are behavior/architecture-change → escalate to OpenSpec>

Proceed?
```

Offer options:
1. "Proceed with this plan" (Recommended) — cook + pour the molecule as proposed
2. "Adjust scope/branch/acceptance" — user corrects parameters
3. "Add or remove non-goals" — user adjusts scope lock
4. (The question tool auto-adds a "Type your own answer" option)

**Do NOT cook or pour the formula until the user confirms.**
If the user adjusts any parameter, update the plan and re-confirm.

### 6. Pour the molecule (after user confirmation)

`bd mol pour` accepts a formula name directly and cooks it inline — no separate
`bd cook --persist` step needed.

```bash
# Dedup-check: does a molecule for this module already exist?
bd list --json | jq 'select(.title | contains("refactor") or contains("quality"))'
```

If a molecule already exists for this scope, report its ID and ask the user
whether to continue it or start fresh.

```bash
# Pour the molecule directly from the formula name with vars
bd mol pour quality-pass-runner \
  --var quality_findings="<clustered findings>" \
  --var module_scope="<proposed scope>" \
  --var acceptance_cmd="<proposed cmd>" \
  --var refactor_branch="<proposed branch>"

# Push so the orchestrator and workers see the new graph
bd dolt push
```

### 7. Execute the full 9-step cadence

Follow the "Quality pass workflow (quality-pass-runner.formula)" section in
`.opencode/agents/beads-orchestrator.md` for the step-by-step orchestrator
cadence. The 9 steps are:

1. intake-triage (orchestrator: cluster + classify + non-goals) — ALREADY DONE in steps 1-4 above; resolve this gate immediately
2. route-decision (human gate: user confirms routing) — ALREADY DONE in step 5; resolve immediately if the user confirmed beads-only, or escalate to OpenSpec if any cluster was classified behavior/architecture-change
3. characterize-behavior (beads-implementer: add tests/snapshots to freeze behavior BEFORE refactoring) — save task_id for step 4
4. implement-refactor (beads-implementer, session reuse from step 3: minimal diff, convention compliance)
5. verify (orchestrator: run acceptance_cmd + optional `cargo mutants` + `cargo insta review` for high-risk)
6. review-a + review-b (parallel human gates, RETUNED focus):
   - A = behavior preservation (did tests protect old behavior? did contracts drift? scope creep?)
   - B = structural simplification (actually simpler? visibility discipline? traits at seams?)
7. fix-review-findings (session reuse via task_id, re-verify)
8. commit-and-close (ops-git-expert commits on refactor branch; human gate)

### 8. Report at each human gate

Pause and report to the user at:
- characterize-behavior completion (before refactoring begins)
- verify failure (if acceptance_cmd fails, route back to implementer with failure output)
- review-a + review-b findings (present findings, route fixes)
- commit-and-close (present the final diff, user approves before close)

NO merge to main without explicit user approval.

## Output format

```
## Quality Pass: <module_scope>

### Plan (confirmed)
- Clusters: N (pure-refactor: X, escalate: Y)
- Branch: <refactor_branch>
- Acceptance: <acceptance_cmd>
- Non-goals: <summary>

### Step 1-2: Intake + Route (resolved)
- Classifications: <list>

### Step 3: Characterize
- Tests added: <count and what they freeze>
- Snapshot files: <if any>

### Step 4: Refactor
- Files changed: <list>
- Lines: +N / -M

### Step 5: Verify
- acceptance_cmd: PASS | FAIL
- cargo mutants: <if run: N mutants, N caught>
- snapshot review: <if run: clean | N drifts>

### Step 6: Review
- Reviewer A (behavior preservation): PASS | <findings>
- Reviewer B (structural simplification): PASS | <findings>

### Step 7-8: Fix + Commit
- Commit: <hash> on <refactor_branch>
- Human gate: pending user approval
```

## Guardrails

- Do NOT cook or pour the formula until the user confirms the plan via the question tool
- Do NOT skip the characterize-behavior step — tests MUST be added before refactoring
- Do NOT use the standard reviewer focus profiles (correctness/quality) — use the retuned profiles: A=behavior-preservation, B=structural-simplification
- Do NOT let the refactor touch files outside module_scope without re-confirming with the user
- Do NOT introduce new dependencies without justification
- Do NOT use unwrap()/expect() in non-test code
- Do NOT create an OpenSpec change unless the route-decision gate determines behavior/architecture is affected
- Do NOT merge to main without explicit user approval
- If the refactor starts pulling in adjacent work, STOP and split
- If characterization tests fail against current code (before any refactor), report immediately — the existing behavior may be broken
