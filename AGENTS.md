# Rusty BACnet agent guidance

Rusty BACnet is a BACnet protocol stack (ASHRAE 135-2020) in Rust, with Python (PyO3) bindings, a CLI, a TUI and an MCP server. This file is the entry point for coding agents.

## Start here

1. **Read the two Linear documents.** Start at the team document "How agents work in rusty-bacnet", then read the current release's plan. The local `_spec/` folders (gitignored, local-only) hold research, tools, records and hand-offs, and the two documents win where they differ:
   - `_spec/roadmap-1.0/README.md`: the merge log, audit records and hand-offs since 0.16.0 (shipped 2026-12-05);
   - `_spec/roadmap-0.15/README.md`: the release history before that, gates, gotchas and the release process. It is no longer the starting point.
2. **Refresh live state before acting on any snapshot:** `git fetch`, `gh run list --branch dev`, `gh issue list --state open`.
3. **Confirm this session's permissions with the maintainer** (jscott3201). Merge permission is per session. It never authorizes tagging or publishing a release.

**Planning and tracking** moved to Linear on 2026-12-16 (team `rusty-bacnet`, identifier `RB`); the GitHub Project board is closed.

- GitHub Issues stay the public tracker and sync both ways with Linear. The issues open on that day kept their numbers (`RB-2852` is `#2852`); later ones differ, so write `RB-123` for Linear and `#123` for GitHub.
- Status, project and estimate live in Linear only, and the Linear milestones are the release bar. GitHub milestones are kept under the same names. The sync doesn't carry a milestone, so set it by hand on both sides.
- Two roles write to Linear since 2026-12-22: the design lead (planning: scope, milestones, priority, design notes) and the builder, the lead session on the maintainer's machine (status, branches, pull requests, findings). An implementer or reviewer doesn't: it works from the issue text in its brief.
- "Fixes RB-123" or "Fixes #123" in a PR body closes the issue on merge; "Part of" only links. Check a body for stray closing words before opening the PR.

The older `_spec/rusty-bacnet-compliance-execution-plan/` documents are historical evidence, not current instructions.


## Repository hosting and CI

- **Hosting:** `origin` is [GitHub](https://github.com/jscott3201/rusty-bacnet), the home for branches, issues and PRs, and for CI.
  - Branch from `dev` and target PRs at `dev`; `main` takes only release merges.
  - The old Forgejo is retired, and its remote is fetch-only.
  - Historical `GitLab #NNN` references refer to a retired tracker.
- **CI on PRs and pushes to `dev`/`main`:**
  - `.github/workflows/ci.yml` runs Linux; its aggregate check is `CI OK`.
  - `.github/workflows/native-tests.yml` runs macOS and Windows; its aggregate check is `Native OK`.
  - **Merge evidence:** both checks green on the PR's exact head SHA ([docs/ci.md](docs/ci.md)). A PR that touches `website/**`, the Python stub (`crates/rusty-bacnet/rusty_bacnet.pyi`), a `Cargo.toml` or a firmware budget file also needs `Docs validation` green.
  - **Skipped dev runs:** on a dev merge that could have been a fast-forward, with no cache-key change, a Plan job skips the heavy jobs (#1466).
- **Checks that run only for `main`:** `Cargo Audit + Deny` and `MSRV` run only on PRs into `main` and on `main` pushes. Run `cargo audit` and `cargo deny check` locally before any release.
- **Tests:** use cargo-nextest 0.9.151 or later (`cargo nextest run --profile agent`, which prints only failures and the summary; configured in `.config/nextest.toml`), plus `cargo test --doc`, since nextest skips doctests. `scripts/ci/local-macos.sh` is optional local verification, not merge evidence.

## Project rules that are easy to miss

- **Licensed standard.** The ASHRAE 135 PDFs (standard, addendum, errata) are in `_spec/`.
  - Find pages with `.claude/skills/bacnet-spec-check/scripts/spec_overlap.py find <phrase>`.
  - Paraphrase only, and cite clause or table numbers. Never copy text into code, docs, commits, PRs or issues.
  - Before posting any diff or body, run `spec_overlap.py check --diff <range>`, `check --words 6 …` and `sentences …`. File arguments are positional.
  - Never infer a missing source.
- **Changelog.** Every change adds a `changelog.d/<issue>-<slug>.md` fragment (format in `changelog.d/README.md`). Never edit `CHANGELOG.md`'s `[Unreleased]`. Breaking changes carry a label and a migration fragment.
- **Merge order.** Wait for dev's post-merge `CI OK` and `Native OK` on the previous merge before merging the next PR. Twice in 0.14, dev failed after a green PR. A dev failure is a bug to triage and fix forward, not a re-run.
- **Closing keywords.** "Closes/Fixes #N" anywhere in a PR body closes the issue. Write "Part of #N" for partial work.
- **Hard limits.**
  - Every `.rs` file stays under 700 lines (`scripts/ci/check-file-size.sh`).
  - `missing_docs` is deny, and clippy warnings are errors.
  - Never panic on a poisoned std lock: take it through `bacnet_types::sync` (`locked()`, `read_locked()`, `write_locked()`, `wait_locked()`), or, where a half-done update must not be used, fail closed and mark the site `// lock-poison: fail-closed (<why>)`. `scripts/ci/check-lock-poison.py` enforces it (#2559).
  - Tests use one shared test transport, `bacnet_transport::test_transport::TestTransport` (feature `test-support`, dev-dependencies only). Don't write another `impl TransportPort` in tests: each one compiles the generic stack into the test binary again (#904, #2557). `bacnet-server`'s in-crate tests still share their own `TestTransport` until #2557 folds it onto the shared one.
  - Tests build their certificates with `bacnet-test-pki` (a dev-dependency), not with rcgen by hand (#2917). Two kinds keep rcgen: content fixtures, whose tests read certificate contents made by hand on purpose (PEM and certificate inspection, `bacnet sc check`), and the public doc examples, which show what an application would write.
- **Timing tests.** Use Tokio's paused clock, not real sleeps or short real-time budgets. Bound a step with `bacnet_test_support::bounded` and wait for a condition with its `wait_until` (moves a paused clock) or `spin_until` (holds it still), not a local `timeout` wrapper or polling loop (#2917); its module docs say which to pick and what not to add. A wait's deadline must be shorter than any timer in the code under test that could bring about what it waits for (a retransmission, a heartbeat or handshake timeout), or the test pushes that timer out; the `_for` forms take a shorter deadline. A test that proves something does not happen within a time keeps its own `timeout`.
- **Async review checklist.**
  - Server lock order: `ObjectDatabase` before `COVTable`.
  - No lock held across an await.
  - No unpolled sibling future holding a queued lock waiter (#1494).
  - Futures used in `select!` must be cancel-safe.
- **Releases.** Tagging publishes irreversibly to crates.io, PyPI and GitHub Releases, and needs the maintainer's explicit approval for each release. The flow is in `_spec/roadmap-0.15/09-release-process.md`.
- **Local-only files.** `_spec/` and `CLAUDE.md` are gitignored. Never commit them.

## Default behavior

- Use read-only exploration first.
- **Delegation:** run independent research or verification questions in parallel when that materially improves speed or confidence and useful root work can proceed. Handle small, coupled tasks locally; the available roles are a menu, not a required panel. Keep subagent prompts scoped and evidence-led.
- **Reviews:** one independent reviewer per change per round, on the exact commits. A fix commit that changes behaviour gets a focused review of that commit, which looks for what the fix newly enables and reuses the unchanged evidence. A fix that only touches tests, comments or a debug check can be read by the lead instead. Reviews of different changes run in parallel.
- Synthesize findings into a single decision or plan, and record the commands, files, symbols and sources used as evidence.
- **PR size:** keep PRs bounded. Group closely related issues (one BACnet layer, state-machine family or measured hotspot) when one review can cover them.
- **CI and claims:** don't add new CI unless asked, and don't broaden README or public support claims without tests and evidence.

## Pre-1.0 design and cleanup

- **APIs are unfrozen before 1.0.0.**
  - Prefer a coherent greenfield design, and remove obsolete paths. Don't add `#[deprecated]`, compatibility shims, aliases, warning wrappers, duplicate configuration hooks or speculative extension layers to preserve pre-1.0 callers, and don't keep an old method, counter or parameter beside its replacement. Remove or rename outright and say so in the changelog.
  - Update every in-repository Rust and Python caller, test, example and doc affected by an API change together, and describe the break in the PR.
  - Protocol correctness, required platform support, persisted-data integrity and security boundaries still apply.
- **Scope of each PR:**
  - Include related cleanup in a PR when it strengthens the same bounded outcome. Avoid unrelated rewrites.
  - File deduplicated issues for follow-ups that don't fit, with evidence, dependencies and testable acceptance.
  - Link them from the relevant `_spec/roadmap-0.15/` file.
- **At 1.0.0,** freeze public APIs, and preserve compatibility after that under the release policy. Historical pre-1.0 compatibility decisions in roadmap snapshots don't override this.

## Resources on the shared machine

- **Disk.** A full workspace gate builds 30–80 GB of `target/` with full debug information. The default, line numbers only, takes less: 9 GB instead of 25 for the workspace's tests.
  - Run one full workspace gate at a time, and keep at least 50 GB free.
  - Use `CARGO_INCREMENTAL=0` for gate runs.
  - Never share a target directory across worktrees.
- **`cargo clean`.** Run it when less than 50 GB is free, not after every PR: the next build then starts cold, 7 to 8 minutes for the workspace's tests on four cores. The root owns this step: finish validation and review, make sure no Cargo or rustc job is using the target, then clean it before the next build. Keep the registry and download caches, and never clean during another agent's build or tests.
- **Measurements.** Run performance measurements with no competing workload, one benchmark suite at a time. For a change on the request path, run the instruction counts (`perf-counts.yml`, or `scripts/perf/perf_counts.py`; `--aim none` when the change is not an optimization). For a change on a node's path (a `Node`'s ingress, seats or invoke-ID coordinator), add the node rows (`workloads: rp,wp,rpm,node`). The gate judges each row without the system allocator's work (its functions, the copy a moving `realloc` makes and its atomic helpers), which moves by about 200 instructions per request on heap layout alone (#2555); that work is reported in its own column, and allocation calls stay gated. Attribute a failing row (`perf_counts.py attribute`) before acting on it.
- **Linux-only code** (MS/TP real-time, AF_PACKET Ethernet, kernel RS-485) is checked in local Docker. See `_spec/roadmap-0.15/06-gates-ci-and-commands.md`.

## Skills

Repository skills live in `.claude/skills/` (gitignored, local-only) and read fine as plain docs:
- `group-pr-workflow` has templates for implementer, reviewer and fix briefs and PR bodies;
- `bacnet-spec-check` has the spec_overlap checker.

**Review lenses.** If your harness defines BACnet specialist reviewer agents, use them by name. Otherwise apply the same lenses with general reviewers:
- reference research;
- B/IP and BVLL;
- BACnet/SC security;
- TSM and the network layer;
- services and objects;
- data links;
- performance;
- safety and interoperability;
- PR packaging.
