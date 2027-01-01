# CI and merge evidence

The repository, its pull requests and its CI live on
[GitHub](https://github.com/jscott3201/rusty-bacnet), and every CI job runs on
GitHub-hosted runners, the [release](#release) included.

| Host | Runs |
| --- | --- |
| GitHub (hosted runners) | Linux CI, [`.github/workflows/ci.yml`](../.github/workflows/ci.yml); [native macOS and Windows tests](#native-tests-macos-and-windows), [`native-tests.yml`](../.github/workflows/native-tests.yml); the nightly [flake hunt](#flake-hunt), [`flake-hunt.yml`](../.github/workflows/flake-hunt.yml); [fuzzing](#fuzzing) of the MS/TP and B/IP codecs and the APDU and service decoders, [`fuzz.yml`](../.github/workflows/fuzz.yml); [CodeQL](#codeql) code scanning, [`codeql.yml`](../.github/workflows/codeql.yml); website validation and the GitHub Pages deploy, [`docs-pages.yml`](../.github/workflows/docs-pages.yml); [releases](#release), built and tested on each platform and published to crates.io, PyPI and GitHub Releases, [`release.yml`](../.github/workflows/release.yml) |

| Platform | Where it is checked |
| --- | --- |
| Linux amd64 | CI: lint, clippy, rustdoc, tests, Python bindings, MSRV, audit and deny |
| macOS arm64 | Native tests: tests, doctests, clippy, rustdoc, Python bindings. CI: clippy and rustdoc for each published crate with default features, cross-checked |
| Windows x86_64 (MSVC) | Native tests: tests, doctests, clippy, rustdoc, Python bindings. CI: clippy and rustdoc for each published crate with default features, cross-checked |

A PR merges only when both required checks are green on its head SHA: `CI OK`
from `ci.yml` and `Native OK` from `native-tests.yml`, each of which passes
only when every job under it did (see [Merge evidence](#merge-evidence)).

## Pipeline

| Job | PR to `dev` | PR to `main` | Push to `dev` (merge) | Push to `main`, `v*` tag, weekly, manual |
| --- | --- | --- | --- | --- |
| Lint: rustfmt, 700-LOC cap, the lock-poison policy, the [test binaries](#test-binaries), no-secret scan, script regressions, the `named_codes!` copies, changelog fragments, the [tool pins](#tool-pins), the [fuzz crates' lockfiles](#fuzzing), [unused dependencies](#unused-dependencies) | ✓ | ✓ | ✓ | ✓ |
| Clippy and rustdoc, warnings denied, in three jobs side by side (Clippy; Clippy (each published crate); Portable crates and firmware): every feature, PyO3 crate, `bacnet-cli` without default features, each published crate with default features for Linux, Windows and macOS, the `no_std` crates on bare-metal targets and on `wasm32-unknown-unknown` (with the `std` builds of the codec, object and device-core crates there too, and the portable crates' tests run on `wasm32-wasip1`) and their `alloc` tests on the host; the every-feature and PyO3 rustdoc runs include private items. The workspace runs include the [samples](#samples). Also the [firmware link test](#firmware-link-test): the MS/TP, B/IP and MS/TP device images built without an allocator, and the APDU, objects, reporting, points and enrollment images with one, checked against their size budgets | ✓ | ✓ | ✓ | ✓ |
| Test: Linux, every feature (`LINUX_FEATURES`); in a second job, `bacnet-server`'s certificate File tests without `sc-tls`, `bacnet-cli` with default and with no features, and the [`no_std` crates](#no_std-checks)' tests and doctests with `alloc` and without `std`, and their tests without either | ✓ | ✓ | ✓ | ✓ |
| Python bindings: `maturin develop` (maturin at its [pinned](#tool-pins) version), then `python scripts/ci/run-python-tests.py crates/rusty-bacnet/tests` (the unittest suite, its modules in parallel), on Linux `python -m mypy.stubtest rusty_bacnet` against the hand-written stub with `crates/rusty-bacnet/stubtest-allowlist.txt` (#2930; mypy pinned by sha256 in `crates/rusty-bacnet/stubtest-requirements.txt`), the website's sample tests (`python -m unittest discover -s website/tests/python`: the loopback lab, and the CLI samples on the pages run against it with a debug `bacnet-cli` build; the root README's samples too (#2105): its quickstart server runs, its Python programs and CLI lines run against it, its MCP host configuration is parsed, its Rust blocks must match the `readme_*` Cargo examples that clippy compiles, and its dependency table must name published crates at the release; the step sets `BACNET_LAB_EXPECTED_VERSION` to the workspace version, since the lab otherwise expects the site's release and the wheel under test can be ahead of it) and the crate's Rust tests (`cargo nextest run -p rusty-bacnet`) | ✓ | ✓ | ✓ | ✓ |
| MSRV (`RUST_MSRV` in [`.github/ci-pins.env`](../.github/ci-pins.env)), Linux native (`check-msrv.sh --linux-native`), the `no_std` builds included |  | ✓ |  | ✓ |
| Cargo Audit + Cargo Deny |  | ✓ |  | ✓ |
| **CI OK**: fails if any job above failed | ✓ | ✓ | ✓ | ✓ |
| Plan: whether a merge can [skip the Lean jobs](#skipping-identical-merge-runs) |  |  | ✓ |  |
| Prune caches, after a green run on `dev` ([Caches](#caches)) |  |  | ✓ | weekly, and manual on `dev` |

`CI OK` is the required check. MSRV and Cargo Audit + Deny count as passing
when their tier skips them; a skipped Lean job fails it.
[`docs-pages.yml`](../.github/workflows/docs-pages.yml) validates the website
(Astro checks, unit tests, production build and Chromium tests) on PRs that
change `website/**`, the workflow itself, the Python stub
(`crates/rusty-bacnet/rusty_bacnet.pyi`), the root `Cargo.toml` or a crate's, or
a firmware budget file (`firmware/link/*-budget.toml`). Its aggregate check is
`Docs validation`.

Merge pushes to `dev` run the Lean jobs, for two reasons (#904), unless
the merge could have been a fast-forward, so the PR's runs tested its tree
([Skipping identical merge runs](#skipping-identical-merge-runs)).

- **Caches.** Only runs on `dev` save the Rust caches. A cache saved by a
  `pull_request` run would be scoped to that PR, and a PR run restores from
  its base branch and the default branch (`dev`), so `dev`'s caches seed
  every PR.
- **Merge result.** A PR run tests the PR head merged into its base as the
  base stood when the run started (GitHub's `refs/pull/<n>/merge`). With the
  repo's merge commits, the `dev` run is the only test of what actually
  landed, after any merges since.

Each push to `dev` gets a concurrency group of its own, keyed by its commit,
and nothing cancels its run, as in the
[native tests](#native-tests-macos-and-windows): two merges minutes apart each
get a result, and a late duplicate push event for an older commit can't
cancel the run for `dev`'s head. Every other run is grouped by event and ref,
so a newer push to a PR, to `main` or to a tag, or a newer scheduled or manual
run on a branch, cancels the one it supersedes.
**After merging, check the `dev` run.** It isn't a required status, so a red
merge run is the only signal of merge skew; fix it forward on `dev` right away.
The weekly scheduled run checks the default branch (`dev`) with the Heavy jobs
too.

Rust caches are keyed per job on the toolchain, `Cargo.lock`, the manifests,
and, for Clippy and Test (Linux, full features), `LINUX_FEATURES`. Clippy (each
published crate), Portable crates and firmware, and Test (Linux, other feature
sets) keep none (see [Caches](#caches)). Only a job that succeeded
on `dev` saves its cache, so a failed or cancelled run can't leave a partial
cache that later runs restore by exact key. The MSRV job's cache comes from the weekly run, the Heavy run on
`dev`. A new push to a PR cancels its superseded run.

The workflow sets `CARGO_INCREMENTAL=0` and drops native debug info from dev and
test builds (`CARGO_PROFILE_{DEV,TEST}_DEBUG=0`) to cut codegen, link time and
cache size. Debug assertions, overflow checks and test selection keep their
defaults. So does the optimization level, except that `Cargo.toml` builds
`bacnet-ops` at level 1 for tests (#3323). The `bacnet-cli` and `bacnet-mcp`
tests of the [stack guard](#native-tests-macos-and-windows) therefore run an
optimized `bacnet-ops`, which took 7 to 14 KiB less of the guard's 1,024 KiB in
six CLI tests (December 2026, Linux on aarch64). There is no
`RUSTFLAGS=-Dwarnings`: per-rule severity lives in `[workspace.lints]`.

Tests run with [cargo-nextest](https://nexte.st), which gives each test its
own process. Its settings live in [`.config/nextest.toml`](../.config/nextest.toml);
CI uses the `ci` profile, and nextest does not run doctests, so a separate
`cargo test --doc` step covers them. The every-feature tests and doctests are
one job, Test (Linux, full features); the other feature sets, whose builds it
can't share, are another, Test (Linux, other feature sets), so neither waits
for the other. The `ci` profile lets tests that mostly wait on real timers and
sockets overlap: it counts in quarters of a core (`test-threads = 16` for four
cores), and a crate full of waiting tests takes fewer quarters a test than the
rest. On a machine with another number of cores, set `NEXTEST_TEST_THREADS` to
four times that with this profile, as the macOS jobs do. Without the profile,
nextest runs one test per core. The Linux test commands are below, with
`$LINUX_FEATURES` as set in `ci.yml`: every optional feature that builds on
Linux, including per-crate ones such as `bacnet-endpoint/sc-tls` and
`bacnet-cli/pcap`. Then come the tests of `bacnet-server` that exist only without
`sc-tls`, the `bacnet-cli` tests with default features,
because a few exist only when `sc-tls` or `pcap` is off, and with no default
features, the lean CLI without the TUI (`tui` is a default feature since
#974), whose own tests cover plain `bacnet` and `bacnet tui` without it.
Only Linux runs the lean CLI's tests; macOS and Windows lint it with clippy
in the native-tests workflow (and `local-macos.sh` runs both on a Mac). The last steps
run the tests and doctests of `bacnet-types`, `bacnet-encoding`,
`bacnet-services`, `bacnet-objects` and `bacnet-device-core` with `alloc` and
without `std`, and of
the first three without `alloc` either, the code their bare-metal builds
compile, which the runs before leave out (see
[`no_std` checks](#no_std-checks)).

```bash
cargo nextest run --workspace --exclude rusty-bacnet --locked --features "$LINUX_FEATURES" --profile ci
cargo test --doc --workspace --exclude rusty-bacnet --locked --features "$LINUX_FEATURES"
cargo nextest run -p bacnet-server --lib --locked --profile ci -E 'test(/files_unjudged/)'
cargo nextest run -p bacnet-cli --locked --profile ci
cargo nextest run -p bacnet-cli --no-default-features --locked --profile ci
cargo nextest run -p bacnet-types -p bacnet-encoding -p bacnet-services -p bacnet-objects -p bacnet-device-core --no-default-features --features alloc,bacnet-objects/event-reporting,bacnet-objects/durable-writes,bacnet-objects/zone-writes,bacnet-device-core/structured-writes,bacnet-device-core/cov-multiple,bacnet-device-core/event-reporting,bacnet-device-core/event-enrollment,bacnet-device-core/zone-writes --locked --profile ci
cargo nextest run -p bacnet-objects -p bacnet-device-core -p firmware-link --no-default-features --features alloc,firmware-link/reporting,firmware-link/points --locked --profile ci
cargo nextest run -p firmware-link --no-default-features --features alloc,firmware-link/enrollment --locked --profile ci
cargo test --doc -p bacnet-types -p bacnet-encoding -p bacnet-services -p bacnet-objects -p bacnet-device-core --no-default-features --features alloc,bacnet-objects/event-reporting,bacnet-objects/durable-writes,bacnet-objects/zone-writes,bacnet-device-core/structured-writes,bacnet-device-core/cov-multiple,bacnet-device-core/event-reporting,bacnet-device-core/event-enrollment,bacnet-device-core/zone-writes --locked
cargo nextest run -p bacnet-types -p bacnet-encoding -p bacnet-services --no-default-features --locked --profile ci
cargo test --doc -p bacnet-types -p bacnet-encoding -p bacnet-services --no-default-features --locked
```

The Python job builds the PyO3 extension in debug mode into a fresh venv with
Ubuntu 24.04's own Python (3.12) and runs the unittest suite through
[`scripts/ci/run-python-tests.py`](../scripts/ci/run-python-tests.py), which
runs each test module in a process of its own, two per CPU at a time. The tests
mostly wait on sockets and timeouts: in December 2026 the suite took about 8
minutes in one process and about 1.5 in parallel on four CPUs. A module must
therefore not claim a fixed port or path that another module uses. The SC tests
generate certificates with the `openssl` CLI. Cargo Deny covers the bindings'
dependencies too; only `bacnet-benchmarks` is excluded.

The same job then runs the crate's Rust tests, its lib unit tests and
integration tests, with `cargo nextest run -p rusty-bacnet --locked --profile ci`.
The workspace doesn't turn on pyo3's `extension-module` feature, so these test
binaries link libpython (#919); maturin turns the feature on for wheel and
`maturin develop` builds from `crates/rusty-bacnet/pyproject.toml`. Linking
needs the interpreter's shared library and its unversioned `.so` symlink, which
the job installs with `libpython3-dev`. The workflow sets
`PYO3_PYTHON=/usr/bin/python3`, so every PyO3 build uses the apt Python that
package matches, whatever else is on `PATH`, and the Rust tests don't depend
on the venv from the maturin step. Tests that call into Python start the
interpreter with `Python::initialize()` first, since nothing enables pyo3's
`auto-initialize`.

The configuration needs cargo-nextest 0.9.151 or later and stops an older one:
before that, a test in a test group could be left out of a run without a
word when the `ci` profile's thread counts held it back.

### Test binaries

`bacnet-cli`, `bacnet-endpoint` and `bacnet-integration-tests` build their
integration tests as one binary each, `tests/all.rs`, with
`autotests = false` in the manifest. Cargo's default is a binary per file, and
each of those compiles the async stack it uses again and links all of it. In
December 2026 these three crates' files took over half the CPU time of the
workspace's test build; merged, the build does 27% less work and runs the same
tests. nextest still gives each test a process of its own.

- A new `tests/<name>.rs` goes in the crate's `tests/all.rs`. Lint fails when
  one is missing ([`check-test-modules.py`](../scripts/ci/check-test-modules.py)).
- Inside a test file, name a sibling module with `super::`, not `crate::`.
- To run one file's tests:
  `cargo nextest run -p bacnet-cli --test all cli_routed::`.
- A file with its own `required-features` keeps a `[[test]]` of its own, as
  `bacnet-endpoint`'s `sc_port_store` does.

### Skipping identical merge runs

A PR run tests `refs/pull/<n>/merge`: the head merged with `dev` as `dev`
stood when the run started. When the PR head already contains `dev`'s
current tip, so that the `--no-ff` merge could have been a fast-forward,
every `dev` a PR run used is in the head's history (`dev` only moves
forward), each of those runs tested exactly the head's tree, and the merge
has that tree too. So on a push to `dev`, a **Plan** job in each workflow
([`scripts/ci/plan-skip.sh`](../scripts/ci/plan-skip.sh), #1466) checks out
the merge with both parents and skips the rest of that workflow when all of
these hold:

- the commit merges exactly two parents, and its tree equals the second's
  (the PR head);
- the first parent, `dev` before the merge, is an ancestor of the PR head
  (the compare API's `behind_by` is 0). Tree equality alone isn't enough: a
  commit on `dev` that a PR run merged in and that `dev` then reverted would
  be in the tested tree but not in the merge's;
- in the newest `pull_request` run of that same workflow file on the PR head
  from this repository, the aggregate (`CI OK` in `ci.yml`, `Native OK` in
  `native-tests.yml`) concluded `success`, its latest attempt counting;
- nothing that feeds a rust-cache key changed since the first parent: any
  `Cargo.lock` or `Cargo.toml`, `rust-toolchain` or `rust-toolchain.toml`,
  `.cargo/config` or `.cargo/config.toml`, anything under `.github/` (the
  feature lists and other key variables live in the workflows and the pins)
  and `scripts/ci/local-macos.sh` (the native feature list). This condition
  is about caches only; the first two make a skip correct. When a key moves,
  the merge run saves the new caches PRs restore.

The aggregate still runs and passes when Plan skips, so the merge commit
shows `CI OK` and `Native OK` green, and Prune caches still runs after it. A
job skipped for any other reason still fails the aggregate. Any other event
(PRs, `main`, tags, the schedule, manual runs) skips Plan itself and runs
everything, and so does a merge that was behind `dev`, an octopus merge, a
red, missing or still running aggregate, or any error in Plan, such as a
failed API call. Plan's job summary and log give the reason. Its token has
`actions: read`, `checks: read` and `contents: read` only.

Limits:

- **Evicted caches.** A skipped merge saves no caches. If GitHub evicted
  `dev`'s entries (the 10 GB cap, or seven days unused), PRs build cold until
  a merge that runs, or the weekly `ci.yml` run, saves them again;
  `native-tests.yml` has no scheduled run. The same holds when a runner image
  update changes the toolchains in the native jobs' key, which no diff sees.
- **A PR into `main` from the same commit.** GitHub empties a run's
  `pull_requests` once its PR merges, so Plan can't tell runs by their PR's
  base. If the PR head was also the head of a PR into `main` and that run is
  the newer one, its result counts, though it tested a merge with `main`.
  Release flow PRs into `main` have `dev`'s tip as their head, which is never
  a later `dev` merge's second parent.

### Samples

The sample programs in `examples/rust/samples` are workspace members with
`publish = false` (#1450). The root `Cargo.toml` lists each one in `members`,
so a new sample needs adding there: with a glob, a leftover directory without
a `Cargo.toml`, such as a renamed sample's ignored `target/`, would break every
cargo command. The samples share the workspace's `Cargo.lock`, so a version
bump or a new dependency of a `bacnet-*` crate needs no lock refresh, and every
`--workspace` run covers them: clippy, rustdoc and the tests, in CI and in the
[native tests](#native-tests-macos-and-windows). They stay out of
`default-members`, so a plain `cargo build` or `cargo test` at the root skips
them; `-p` picks one, as in `cargo run -p whois-scan -- --help`. A sample
inherits the workspace's license, which Cargo Deny checks for every member,
but not `[workspace.lints]`, since samples print to the terminal.

### Unused dependencies

The Lint job runs [cargo-machete](https://github.com/bnjbvr/cargo-machete),
at the version `.github/ci-pins.env` pins, from the repository root (#2925).
It walks every package below the root, the fuzz crates and
`benchmarks/counts` included, and fails when a `[dependencies]` entry names a
crate that no source file of its package mentions. It runs without
`--with-metadata`, which resolves each package and can rewrite its lock
file, so it reads the manifests alone: it doesn't check `[dev-dependencies]`
or target-specific tables, and it looks for each crate under its package
name with dashes turned into underscores. Those are left to review.

A crate named only to turn on one of its features goes in its package's
ignore list, with a comment saying why. `bacnet-cli` names `crossterm` only
for `event-stream`, and its code reaches the crate as `ratatui::crossterm`:

```toml
[package.metadata.cargo-machete]
ignored = ["crossterm"]
```

A `[dependencies]` entry whose library name differs from its package name
would be reported while in use: for example `rustls-webpki`, whose library
is `webpki` (here only a dev-dependency, which the check skips). List such
a crate under `[package.metadata.cargo-machete.renamed]` rather than
ignoring it, so the check still fails once the code stops using it.

The members take a dependency that `[workspace.dependencies]` lists from
there (`workspace = true`), adding features on the edge. A member can't turn
back on default features that the entry turns off, so it names the ones it
needs (`std`, usually). The [samples](#samples) are the exception: each
names its own path dependencies and versions.

### `no_std` checks

`bacnet-types`, `bacnet-encoding` and `bacnet-services` build without `std`
when `alloc` replaces their default `std` feature, and without an allocator
when neither is on (#1614). `bacnet-objects` builds without `std` with
`alloc` (#1615), on targets with atomic compare-and-swap (so not
`thumbv6m-none-eabi`); it has no build without an allocator. `bacnet-sc-codec`
never uses `std` and always needs an allocator. The MS/TP and B/IP
crates (`bacnet-mstp-codec`, `bacnet-mstp-core`, `bacnet-bip-codec` and
`bacnet-bip-core`), the router core (`bacnet-router-core`), the cores'
time type (`bacnet-time`) and the network-layer vocabulary (`bacnet-npdu`)
never use it. A host build always has `std` and an allocator, so no single run
proves all of that; each check covers a part.

| Check | Job | What it shows |
| --- | --- | --- |
| `scripts/ci/check-no-std.sh` | Portable crates and firmware, `NO_STD_TARGETS` | Each crate and feature set compiles clean under clippy on `thumbv6m-none-eabi`, `thumbv7em-none-eabihf` and `riscv32imac-unknown-none-elf`, with nothing skipped but `bacnet-objects` and `bacnet-device-core` on `thumbv6m-none-eabi` (they need atomic compare-and-swap, #1615, #2178), and no package in its graph turns `std` on or is `tracing`, `tokio` or `socket2`. Nor does the crate choose atomics for the firmware: its own graph holds no `portable-atomic` or `critical-section`, and no `bytes` with `extra-platforms` |
| `scripts/ci/check-wasm.sh` | Portable crates and firmware, `WASM_TARGETS` | The same crates and feature sets compile clean under clippy on `wasm32-unknown-unknown`, and so do the `std` builds of `bacnet-time`, `bacnet-types`, `bacnet-encoding`, `bacnet-services`, `bacnet-objects` and `bacnet-device-core`, which no bare-metal build compiles, `bacnet-ops-core` (frame decode, value formatter and grammar; `std` only), and the unpublished `bacnet-mstp-sim` (#2995). No build's graph chooses for the program that links it: no `getrandom` with its `wasm_js` feature (or 0.2's `js`), no `wasm-bindgen` or `js-sys`, and none of the atomics choices above. The script names the crates that don't build there yet (`not_yet`), with the reason: `bacnet-transport` (Tokio's `net`, `socket2`, `getrandom`) and the crates above it. Before it builds anything it fails when `check-no-std.sh` has a line it lacks (features in any order, a trailing comment allowed), so a new portable crate is checked on both, and when a published crate from `cargo metadata` is in neither `checks` nor `not_yet`, or in both |
| `scripts/ci/test-wasm.sh` | Portable crates and firmware | The tests of 13 portable crates give the same answers on 32-bit WebAssembly (`wasm32-wasip1`, whose `std` can print and read files, under Node's WASI). It leaves out `bacnet-objects`, whose tests start threads and write temporary files, `bacnet-mstp-sim`, whose tests bring in `bacnet-transport`, and the few tests of files and of going on after a panic. nextest runs each test in a process of its own, because a panic ends the program there. Needs Node 24: Node 22 crashes on some of the tests |
| `scripts/ci/check-default-features.sh` | Clippy (each published crate) | Clippy and rustdoc, private items included, for the three crates with `alloc` and without `std`, and without either, and for `bacnet-objects` and `bacnet-device-core` with `alloc`, on Linux, Windows and macOS. For `bacnet-objects` that is with its capability features off, then clippy on all targets with each off alone (#2215); for `bacnet-device-core`, on all targets with `structured-writes` off (#2210), then with `cov-multiple` alone (#2320) |
| `cargo clippy -p bacnet-types -p bacnet-encoding -p bacnet-services [-p bacnet-objects -p bacnet-device-core --features alloc,<capabilities>] --no-default-features --all-targets` | Clippy | The tests with `alloc` and without `std` (the three crates, `bacnet-objects` with its capability features on, and `bacnet-device-core` with `structured-writes` and `cov-multiple` on), and the three crates' tests without either, which the Test job runs, are lint-clean too |
| The `alloc` tests and doctests | Test (Linux, other feature sets) | The three crates', `bacnet-objects`' and `bacnet-device-core`'s tests and doctests with `alloc` and without `std`: the code a bare-metal build compiles. The tests link `std`; `check-no-std.sh` shows the code needs none. `bacnet-objects`' and `bacnet-device-core`'s tests run twice: with their capability features and `structured-writes` on, then with them all off, as the objects image builds it, in the step "bacnet-objects and bacnet-device-core tests (alloc, capability features and structured-writes off)" (#2215, #2210). The enrollment image's scenario runs once more as that image builds it, with `event-enrollment` on, in the step "firmware-link enrollment scenario (as its image builds it)" (#2319) |
| The allocation-free tests | Test (Linux, other feature sets) | The three crates' tests without `alloc` either, including `bacnet-services/tests/no_alloc_subset.rs`, which runs Who-Is, I-Am and ReadProperty through the APDU header under a counting allocator and finds no allocation, and their doctests, whose examples write to sinks (#1779) |
| `scripts/ci/check-msrv.sh` | MSRV | The three crates, `bacnet-objects` and `bacnet-device-core` with `alloc` and without `std` build at the MSRV, in a run of their own, since the hosted crates turn `std` back on in the main run |
| [Firmware link test](#firmware-link-test) | Clippy, `FIRMWARE_TARGETS` | The MS/TP and B/IP stacks, and an MS/TP device with its application layer, link into bare-metal images with no allocator, and `bacnet-encoding` and `bacnet-services` into one with an allocator, and `bacnet-device-core` over `bacnet-objects` into another, with its COV table into a third, each within its size budget |

**ARMv6-M and `bytes`.** `bytes` needs atomic compare-and-swap, which
`thumbv6m-none-eabi` lacks. With its `extra-platforms` feature it takes that
from `portable-atomic`, whose backend only the final firmware should choose,
so no library here picks one. `firmware/nostd-harness` (the `nostd-harness`
crate, `publish = false`, #1613) plays the firmware for the lint: on that
target alone it depends on `bytes` with `extra-platforms` and on
`portable-atomic` with its `critical-section` backend, and cargo unifies
those features into the linted crate's `bytes`. `check-no-std.sh` brings it
into each `thumbv6m` build whose graph has `bytes`: `bacnet-encoding`,
`bacnet-services`, and the MS/TP and B/IP codecs with their `bytes` feature.
Cargo unifies features across all the targets of one run, so those builds run
on their own, and `bytes` on the other targets builds as their firmware would
build it. The `std` check covers the harness's packages too. The harness
would hide a library that chose a backend itself, so the crate's own graph
is checked for that first, on every target. The harness keys on
`thumbv6m-none-eabi` and `bytes`; a library that needed `portable-atomic`
directly, or another target without compare-and-swap, would need the script's
test and the harness's target table both generalised.

- **No critical-section implementation.** Clippy doesn't link, so the
  harness provides none. A firmware that links these crates on ARMv6-M picks
  its own backend and, for `critical-section`, links an implementation such
  as `cortex-m`'s `critical-section-single-core`. The
  [firmware link test](#firmware-link-test)'s apdu image links one of its
  own, and its link fails without it.
- **Workspace.** Like the [firmware link test](#firmware-link-test), the
  harness is a workspace member outside `default-members`. On a host it is an
  empty `no_std` crate with no dependencies, so host builds, clippy, rustdoc
  and tests are unchanged. Its two dependencies were already in `Cargo.lock`,
  and Cargo Deny covers them.
- **Cost.** On an Apple M5, the `alloc` tests and doctests take about 6 s
  from a cold target directory and under 2 s warm, and the harness builds add
  about 3 s to a cold `check-no-std.sh` run.

```bash
rustup target add thumbv6m-none-eabi thumbv7em-none-eabihf riscv32imac-unknown-none-elf
bash scripts/ci/check-no-std.sh                       # every default target
bash scripts/ci/check-no-std.sh thumbv6m-none-eabi    # one
rustup target add wasm32-unknown-unknown
bash scripts/ci/check-wasm.sh                         # wasm32-unknown-unknown
rustup target add wasm32-wasip1
bash scripts/ci/test-wasm.sh                          # needs Node 24 and cargo-nextest
cargo nextest run -p bacnet-types -p bacnet-encoding -p bacnet-services -p bacnet-objects -p bacnet-device-core --no-default-features --features alloc,bacnet-objects/event-reporting,bacnet-objects/durable-writes,bacnet-objects/zone-writes,bacnet-device-core/structured-writes,bacnet-device-core/cov-multiple,bacnet-device-core/event-reporting,bacnet-device-core/event-enrollment,bacnet-device-core/zone-writes --locked
cargo nextest run -p bacnet-objects -p bacnet-device-core -p firmware-link --no-default-features --features alloc,firmware-link/reporting,firmware-link/points --locked
cargo nextest run -p firmware-link --no-default-features --features alloc,firmware-link/enrollment --locked
cargo test --doc -p bacnet-types -p bacnet-encoding -p bacnet-services -p bacnet-objects -p bacnet-device-core --no-default-features --features alloc,bacnet-objects/event-reporting,bacnet-objects/durable-writes,bacnet-objects/zone-writes,bacnet-device-core/structured-writes,bacnet-device-core/cov-multiple,bacnet-device-core/event-reporting,bacnet-device-core/event-enrollment,bacnet-device-core/zone-writes --locked
cargo nextest run -p bacnet-types -p bacnet-encoding -p bacnet-services --no-default-features --locked
cargo test --doc -p bacnet-types -p bacnet-encoding -p bacnet-services --no-default-features --locked   # examples on sinks, no allocator (#1779)
```

### Firmware link test

`check-no-std.sh` runs clippy on the `no_std` crates, and clippy never links.
The firmware link test (#1626, #1635, #1664, #1667, #1679, #1771, #2178) does.
`firmware/link` (the `firmware-link` crate, `publish = false`) builds twelve
`#![no_main]` bare-metal images, one per stack, because code can't be
credited to a crate reliably within one LTO image:

- `mstp` links `bacnet-mstp-codec` and `bacnet-mstp-core` (default
  features, with the core's `FixedQueues`) and through the core
  `bacnet-time`, with no global allocator;
- `mstp-extended` links the same core with extended frames on, and the
  buffers they need: 1516 octets of receive storage, `ExtendedActionBuffers`
  and `FixedQueues<1, 1, 1497>`, with no global allocator;
- `bip` links `bacnet-bip-codec` (default features, plus its `heapless`
  sink), both its B/IP and its B/IPv6 messages, with no global allocator.
  It links the codec alone, so its budget measures the codec;
- `node` links `bacnet-bip-core`'s port driver over its node engine, a
  `NodePort` on a foreign-device `Node` with two exchange slots, and
  through it the codec and `bacnet-time`, with no global allocator;
- `bbmd` links `bacnet-bip-core`'s port driver on a BBMD, a `BbmdPort`
  over the receive rules of a `Link` in BBMD mode and the BBMD tables
  (`Tables<4, 4>`), which answer the management requests themselves, with
  no global allocator;
- `router` links `bacnet-router-core` with its `bip` and `mstp` glue: a
  `Router` over `Storage<2, 8, 8, 4>` between a B/IP port where the router
  is also the BBMD (bip-core's `BbmdPort`, `Tables<2, 2>`) and an MS/TP
  port with extended frames, which Clause 9.3 asks of a router, and through
  them the receive rules, the MS/TP core and both codecs, with no global
  allocator. It
  routes and nothing more: a product router also needs a Device object,
  since Clause 6.6 holds a router to the device requirements of Clause
  22.1.5, and the image has no application layer to host one;
- `device` links an MS/TP device with no global allocator: the MS/TP core
  over a `StandardStorage<1, 2, 1>`, `bacnet-npdu`'s view, and
  `bacnet-types`, `bacnet-encoding` and `bacnet-services` without default
  features, their allocation-free profile (#1614). It answers Who-Is and
  ReadProperty for a Device object and an Analog Input;
- `apdu` links `bacnet-encoding` and `bacnet-services` (and through them
  `bacnet-types`) without default features and with `alloc`, the way a
  firmware uses them, with a global allocator over a fixed arena;
- `objects` links `bacnet-device-core`'s `Responder` over a `bacnet-objects`
  database, with a global allocator over a 16 KiB arena. Both need atomic
  compare-and-swap, so it builds for `thumbv7m-none-eabi`,
  `thumbv7em-none-eabihf` and `riscv32imac-unknown-none-elf` only, the last
  for this image and the next two alone;
- `reporting` links what `objects` links and `bacnet-device-core`'s COV
  table, with its SubscribeCOV and SubscribeCOVProperty (#2303), the
  core's Device clock, which a UTCTimeSynchronization sets (#2321), and the
  `Reporter`'s local writes, which the application's own control loop
  makes (#2446), in the same arena and on the same targets. Its size less
  the objects image's is what COV, the clock and the local writes cost;
  the local writes alone are about 2 KB of flash on `thumbv7m-none-eabi`
  (`size-budget.toml` has the figures);
- `points` answers the objects image's requests from a database that
  `bacnet-objects`' point-list builder (`points::build_database`, #2445)
  makes: the objects image's four points and one each of the other seven
  analog, binary and multi-state types, in a 28 KiB arena, on the same
  targets. The builder reaches every covered type's constructor whatever
  the list holds, the Integer Value's too (#2456), so its size less the
  objects image's is the builder's price for all ten: about 41 KB of flash
  on `thumbv7m-none-eabi` when last measured. It was about 50 KB when the
  parts were measured, the builder's own code about 7 KB, the Integer Value
  about 3.5 KB and the seven more types the rest (`size-budget.toml` has
  the figures);
- `enrollment` runs the reporting image's scenario with
  `bacnet-device-core`'s `event-enrollment` on, then a device whose
  `Reporter` runs the Event Enrollment pass (#2319): an Event Enrollment
  on an Analog Input reports a transition through its delay, its local
  acknowledgement, its return and a fault, in the reporting image's arena,
  layout and targets. Its size less the reporting image's is what
  algorithmic reporting costs, about 72 KB of flash on
  `thumbv7m-none-eabi` (`size-budget.toml` has the split).

A use of `alloc` anywhere in an image but `apdu`, `objects`, `reporting`, `points` and `enrollment`, the device's application layer included, fails its build with "no
global memory allocator found". In any image, a symbol that only a hosted
target or the firmware provides fails the link: an atomic library call, or
a critical section that nothing implements. A compare-and-swap on ARMv6-M or
RV32IMC fails earlier, at compile time: `core` has no such method on those
targets, so a crate that needs one builds only with a backend such as
`portable-atomic`'s.

- **The scenarios.** Each image's scenario is one `no_std` function in the
  crate's lib that returns a summary of what it saw:
  - `mstp::run` encodes a few frame types and decodes them with a
    `StreamDecoder`, noise and a bad CRC included. It drives a `MasterCore`
    with injected time through a token pass, a queued data frame, a poll for
    master, a received broadcast and Test_Response and an answered request,
    carrying out each action, and records each frame sent with its
    destination. Then it fills
    the unicast queue and offers an NPDU too long for a standard frame.
  - `bip::run` encodes one message of each `Bvll` variant into a slice and
    into a `heapless::Vec` sink and decodes each back, and decodes three
    datagrams written by hand from the Annex J.2 layouts, so a fault that
    encode and decode share can't cancel out. It reads the decoded BDT and
    FDT tables from both ends, takes a Forwarded-NPDU's origin, asks a few
    functions for their payload shape and NAK, and takes the rejection
    paths: a Length field that disagrees with the datagram, a table that
    isn't whole entries, an undefined result code on encode, an unknown
    function, and a message too long for a fixed slice and for a nearly
    full sink. Then `bip::ipv6::run` does the same for each `Bvll6`
    variant in the same storage: three datagrams written by hand from the
    Annex U.2 layouts, a Forwarded-NPDU's origin, and B/IPv6 rejections,
    among them a B/IP type octet, the deleted function 0x0B and an
    address of the wrong length.
  - `mstp_extended::run` queues a 512-octet request, which goes out in a
    Type 32 frame once the peer passes the token; decoded from the octets
    the core sent, it is the request. The peer's 600-octet reply comes back
    in a Type 33 frame, octet by octet, and the core delivers it. Then the
    core polls for a master and passes the peer the token. The scenario's
    own buffers live on the stack of functions kept out of line, so the
    image's `.bss` is the core's storage alone.
  - `node::run` drives a foreign device configured as the hosted
    transport configures one (#1622): retries that back off, broadcasts
    held until the first registration attempt resolves (two here),
    Forwarded-NPDUs taken only from its BBMD by unicast, and a send budget
    that carries 1497-octet NPDUs. A peer sends it the six requests only a
    BBMD serves, and it answers each with that request's NAK. Two
    broadcasts are held while its first registration is out, a third is
    refused, and the BBMD's success releases the two. It delivers its
    BBMD's Forwarded-NPDU from the origin and drops a stranger's. The
    registration renews; a Distribute-Broadcast-To-Network NAK from the
    BBMD brings the next attempt forward; then the BBMD stops answering,
    the attempts back off until the lease lapses, and the BBMD's next
    success registers it again. Every datagram it sends is hashed with its
    destination, against a hash worked out by hand from the Annex J.2
    layouts.
  - `bbmd::run` serves as a BBMD with a BDT of two peers, one reached by
    one-hop distribution and one by two-hop, to which the table appends its
    own row. A foreign device registers, and a Read-FDT lists it with its
    seconds left. An Original-Broadcast on the BBMD's subnet goes to both
    peers and the foreign device; the two-hop peer's Forwarded-NPDU is
    broadcast on the subnet and passed to the foreign device, and a
    stranger's is refused; the foreign device's
    Distribute-Broadcast-To-Network goes to the subnet and both peers, and
    an unregistered sender's draws the NAK; a Read-BDT returns the three
    rows. Its datagrams are hashed as the node's are.
  - `router::run` routes between network 1, B/IP, where the router is the
    BBMD with one two-hop peer, and network 2, MS/TP, where it is station
    1 and station 2 passes it the token. On one clock for all three cores,
    with every send carried out and MS/TP fed octet by octet, it runs eight
    steps. At start, each port gets a Network-Number-Is and an I-Am-Router,
    which the BBMD also forwards to its peer. A B/IP node's message for
    station 5 leaves on the next token with SNET 1 and the node's address
    as SADR; the peer's Forwarded-NPDU at life-safety priority leaves with
    its origin as SADR and its priority kept (#1678). Station 2's request
    for the node goes out as an Original-Unicast, and the MS/TP side
    answers Reply Postponed one T_turnaround later. A message for unknown
    network 9 draws a Who-Is-Router on MS/TP and reject reason 1 on B/IP,
    and a second within the cooldown the reject alone. A 1494-octet NPDU,
    1498 once rewritten for MS/TP, draws reason 4 (#1665), and a 1493-octet
    one leaves at exactly 1497 in a Type 33 frame. A Who-Is-Router naming
    no network is answered with network 1, and a routing-table query with
    one Ack. A global broadcast from MS/TP goes out on B/IP, and the BBMD
    forwards it. The summary keeps what the router made of each frame,
    every send it asked for, its events and counters, and every datagram
    and frame, with a hash over each port's octets, worked out apart from
    the codecs from the Annex J.2, Clause 6.2 and Clause 9.3 layouts with
    the MS/TP CRCs and COBS (Clause 9.6, 9.10, Annexes G and T); that code
    reproduces Annex T.3's whole example frame.
  - `apdu::run` follows a client that finds a device behind a router and
    reads its analog input: a Who-Is, the device's I-Am as the router
    passes it on, a ReadProperty request for Present_Value and the
    ComplexACK that answers it. It encodes each message's service
    parameters, APDU and NPDU into `BytesMut` buffers, compares the NPDU
    with a datagram written by hand from the Clause 6 and 20.1 layouts, and
    decodes it back through all three layers. It also decodes each
    hand-written datagram from a heap copy and keeps what it carries, and
    decodes the ACK's value. Then it takes rejection paths: an NPDU of
    protocol version 2, and on encode an NPDU to DNET 0 and an APDU size
    the header can't express, each with the error kind it should draw; and
    five malformed APDUs and service parameters, for each of which it
    records how the library classifies the fault, the Reject reason the
    error maps to. Two of them, a Who-Is and an I-Am, are unconfirmed, so
    no Reject would be sent for them.
  - `device::run` is station 1 on an MS/TP line where a client, station
    2, asks for every device and for devices 5000 to 6000, passes the
    token, and sends thirteen confirmed requests. The device answers the
    first Who-Is with a global I-Am on its next token and ignores the
    second. It answers each request in its reply window: reads that
    succeed, one through the wildcard Device instance and one relayed
    from network 5, which goes back with that DNET and DADR; the four
    ReadProperty Errors of Clause 15.5.1.3.1; a Reject for a request with
    no property identifier and for WriteProperty; and an Abort for a
    segmented request. Two confirmed requests by broadcast, one in a
    broadcast frame and one to every network, go unanswered. The client's frames are written by hand from the
    Clause 6.2 and 20.1 layouts, and so are the answers it expects, whose
    hashes `device::expected()` holds.
  - `objects::run` builds a database of a Device and two Analog Inputs and
    two Binary Values, and hands `Responder::handle` twelve request APDUs:
    Who-Is in range and out of it, a Who-Has, a ReadProperty of each
    Present_Value, one of an object the device lacks, one whose parameters
    stop short, a segmented request, then a WriteProperty of a Binary
    Value's Present_Value and a ReadProperty that reads it back.
    `objects::expected()` holds each outcome and answer, and the object
    the write changed.
  - `reporting::run` runs `objects::run`, then hands a `CovTable` capped at
    eight subscriptions twelve SubscribeCOV and SubscribeCOVProperty
    requests: two subscriptions, a renewal, six more up to the cap, one
    past it, which is refused, and two cancellations. Then the
    application's control loop runs four one-second cycles through the
    `Reporter`'s local writes: each gives an Analog Input a reading, which
    its six subscribers hear of, and commands a Binary Value at priorities
    8 and 12 and relinquishes both, and the last also sets a fault as the
    input's Reliability. Once a WriteProperty has taken the input out of
    service, its next reading is refused. Then an expiry pass removes the
    rest. Before that pass a UTCTimeSynchronization sets the Device clock,
    and two reads return its Local_Date and Local_Time.
    `reporting::expected()` holds each reply, how many subscriptions the
    table held after it, each local write's result, the Binary Value's
    Present_Value after each step, and the first notification each reading
    and the fault sent.
  - `points::run` builds its database from the point list it is handed
    (`points::list()`), sets the two Analog Inputs' Present_Value through
    their local input, and hands `Responder::handle` the objects image's
    requests, whose answers must be `objects::expected()`'s, then a
    ReadProperty of the Device's Object_List, in the list's order, and a
    ReadPropertyMultiple of one setting the list gave each of the seven
    other points. `points::expected()` holds both replies.

  The host tests in `firmware/link/tests/` (`mstp.rs`, `mstp_extended.rs`,
  `bip.rs`, `node.rs`, `bbmd.rs`, `router.rs`, `device.rs`, `apdu.rs`,
  `objects.rs`, `reporting.rs` and `points.rs`)
  run them and
  compare each
  whole summary, so the behaviour is checked natively, in every
  `--workspace` test run on Linux, macOS and Windows. Each image's reset
  entry calls its scenario, passing the inputs and the summary through
  `core::hint::black_box`. CI never
  runs the images: building them proves that they link, and measures them.
  The [emulation check](#emulation-manual), run by hand, runs them on
  emulated boards.
- **The apdu image's allocator and atomics.** A library never chooses
  these; the image does, as a firmware would, and only on bare-metal
  targets (a host build uses std's allocator):
  - **Allocator:** `embedded-alloc`'s linked-list first fit (`LlffHeap`,
    without its TLSF allocator) over a static arena of
    `firmware_link::apdu::ARENA` octets, 1 KiB. `tests/apdu.rs` runs the
    scenario a second time in that allocator (`linked_list_allocator`, which
    `LlffHeap` wraps) over an arena of the same size, and checks that it
    fits, succeeds, frees everything and peaks at no more than half the
    arena; its peak, which nextest prints, is 312 octets on a 64-bit host,
    whose blocks are no smaller than a 32-bit target's.
  - **Critical section:** the allocator locks its heap with one, on every
    target, and both kinds suit a part with one core: they mask interrupts
    and put back the mask they found. On RISC-V the image takes `riscv`'s
    `critical-section-single-hart`. On Cortex-M it implements its own with
    PRIMASK, as `cortex-m`'s `critical-section-single-core` does, because
    `cortex-m` depends on the unmaintained `bare-metal`
    (RUSTSEC-2026-0110), which Cargo Deny refuses. PRIMASK leaves NMI and
    HardFault unmasked, so their handlers must stay out of critical
    sections; the image's default handlers only loop.
  - **Atomics:** `bytes` needs compare-and-swap, which ARMv6-M and RV32IMC
    lack. On targets without it (`cfg(not(target_has_atomic = "ptr"))`), the
    image turns on `bytes`' `extra-platforms` feature and
    `portable-atomic`'s `critical-section` backend, as
    `firmware/nostd-harness` does for the lint, and the same critical
    section serves both. Nothing links an atomic library call: on ARMv6-M,
    `bytes`' reference counts compile to that critical section around a
    plain load and store.

  Without the global allocator the image fails to build with "no global
  memory allocator found"; without the critical section it fails to link,
  missing `_critical_section_1_0_acquire` and `_release`. Its `unsafe`
  code beyond the runtimes' is the call that hands the allocator its arena
  and the Cortex-M critical section. The allocator and the critical section
  add three packages to `Cargo.lock`: `embedded-alloc`,
  `linked_list_allocator` and, for the host test's lock, `spinning_top`.
- **Targets.** `thumbv7m-none-eabi` (Cortex-M3), `thumbv6m-none-eabi`
  (Cortex-M0/M0+), `riscv32imc-unknown-none-elf` (RV32IMC, the ESP32-C3
  class) and `thumbv7em-none-eabihf` (Cortex-M4F and M7F, with the
  hard-float ABI, since #1660), in `FIRMWARE_TARGETS` in `ci.yml`, each
  with budget tables of its own; `riscv32imac-unknown-none-elf` joins them
  for the objects, reporting, points and enrollment images alone (#2178, #2303, #2445, #2319). `thumbv7em-none-eabihf`'s images are a
  little smaller than `thumbv7m-none-eabi`'s. They share one generic memory
  layout, `firmware/link/memory.x`: 256 KiB of flash at `0x08000000` and 64
  KiB of RAM at `0x20000000`. `riscv32imac-unknown-none-elf` takes
  `memory-riscv32imac.x` instead, with 512 KiB of flash, sized for an
  ESP32-C6-class part (RV32IMAC, external flash of 4 MiB or more), so the
  reporting image has room for event reporting (#2363). The startup code comes from `cortex-m-rt` and
  `riscv-rt`, bare-metal dependencies only; `firmware/link/build.rs` hands
  the linker `memory.x` and `link.x`. `memory.x` also discards `.eh_frame`,
  the unwind tables riscv-rt's script would leave in flash (2.6 KB in the
  MS/TP image). Only unwinding reads them, and the images never unwind:
  they build with `panic = "abort"`, which is both the `firmware` profile's
  setting and these targets' default. Were that ever to change, the worst
  case is a panic that aborts, which is what happens today. cortex-m-rt
  already drops ARM's unwind tables. The images' only `unsafe` code is in
  the runtimes' entry macros; on RISC-V, one block in each image but `apdu`
  that borrows its statics, which cortex-m-rt's macro does safely; and the
  apdu image's hand-over of its arena and its Cortex-M critical section.
- **Workspace.** The crate is a workspace member outside `default-members`,
  like the [samples](#samples). It shares `Cargo.lock`, so Cargo Deny and
  Cargo Audit cover the runtime crates and the apdu image's allocator; it
  follows `[workspace.lints]`; and it
  builds with the root `Cargo.toml`'s `firmware` profile (release with
  `opt-level = "z"`, LTO, one codegen unit and `panic = "abort"`), since
  cargo reads profiles only from the workspace root. On a host the binaries
  are empty stubs and neither the runtimes nor the apdu image's allocator
  and critical section are built, so `--workspace` builds, clippy, rustdoc
  and tests work as before.
- **The `alloc` feature.** The crate's `alloc` feature brings in the
  `apdu` scenario, the apdu image and their dependencies, and is on by
  default, so host builds, clippy, rustdoc and tests cover them. It links
  `alloc` into the crate's lib, so the other images build with
  `--no-default-features`: a bare-metal build of them with the feature on
  fails, as it should, with "no global memory allocator found". The device
  image depends on `bacnet-types`, `bacnet-encoding` and
  `bacnet-services` without default features; the feature turns on their
  `alloc` profile for `apdu`, so the device image fails the same way if
  anything turns it on for them. The `objects` feature, also on by
  default, brings in the objects scenario and image with
  `bacnet-device-core` and `bacnet-objects`; the check builds that image
  with it alone. `reporting` and `points`, on by default too, each add
  their scenario and image to it, `enrollment`, also on by default, its
  own to `reporting`, and the check builds each image with its own
  feature alone.
- **The check.** `scripts/ci/check-firmware-link.sh` runs, per target,
  clippy on the images' code (a host build compiles it out) and the
  `firmware`-profile build, once without the `alloc` feature for every
  image but `apdu` and once with it for `apdu`, then
  `scripts/ci/firmware_size.py` for each image against its
  `[<target>.<image>]` table in `firmware/link/size-budget.toml`.
  The helper reads the ELF itself, so it needs no binutils. It prints:
  - every loaded section and which total it counts toward;
  - `.text`, `.rodata`, `.data`, `.bss` and two totals against their
    budgets. **flash** is every loaded section with contents: the vector
    table on Cortex-M, `.init.rust` on RISC-V, and `.data`'s initial image
    included. **RAM** is every loaded writable section, `.data` and
    riscv-rt's `.heap` (`_heap_size` octets, 0 here) included, but not its
    `.stack`, which fills whatever RAM is left. Neither counts the stack
    used at run time. Both go by section flags, not by memory region, so
    code placed in RAM would count toward flash only, and the alignment
    gaps between sections (at most 4 octets of flash per image today)
    count toward neither;
  - the counts of `core::fmt` functions, of 64-bit division routines and
    of memmove routines linked in, the largest objects in RAM, and `.text`
    by crate.

  It fails when a size is over budget, or when any formatting code is
  linked in: the panic handler never reads the message, so panics cost no
  formatting code, and a change that adds some shows up here. It fails the
  same way on any 64-bit division routine (`div64_functions`, budgeted at
  0): compiler-builtins' `u64_div_rem` and the `__aeabi_uldivmod`,
  `__udivdi3`, `__umoddi3` and similar entry points to it. These targets
  have no 64-bit divide instruction, so a 64-bit division by a runtime
  value costs about 0.9 KB, which the budgets' headroom would otherwise
  absorb; the MS/TP core divides only in 32 bits (#1618). Every image,
  apdu included, holds both counts at 0 but objects: the libraries' decoding and
  encoding errors carry static labels formatted only when displayed
  (#1646, #1777), which no image does. The apdu image used to build its
  messages with `format!`, which linked 15 `core::fmt` functions (about
  2.7 KB of `.text` on `thumbv7m-none-eabi`), and on `thumbv6m-none-eabi`,
  which has no multiply with a 64-bit product, formatting a `u64` divided
  by a constant through the 64-bit division routine (3 functions). It also fails
  when the image has no function symbols to look for that code in: the
  images must not be stripped. A size more than 20% under its budget gets a
  notice to tighten it, not a failure, and so does a count under its limit,
  so a ceiling such as the apdu image's old 15 `core::fmt` functions comes
  down once the code behind it goes. It fails the same way when an image
  links more memmove routines than its `memmove_functions` allows:
  compiler-builtins' `memmove` and the `memmove`, `__aeabi_memmove`,
  `__aeabi_memmove4` and `__aeabi_memmove8` entry points to it, 0.8 to
  1.4 KB in all. A copy of a whole value that the compiler can't prove
  doesn't overlap its source, or a slice rotation, calls it. The bip,
  node, bbmd, mstp, mstp-extended, router and device images link none, and their
  limit of 0 keeps it out. The apdu image links it (2); its limit is that count,
  with no headroom. The objects image's three counts are what it links, with
  no headroom: no `core::fmt` function (the default Device and Network
  Port names are written by hand since #2187), no 64-bit division and 3
  memmove routines on Arm (2 on `riscv32imac-unknown-none-elf`). The
  points image's are too: none, none, and on Arm 4 memmove routines,
  since boxing two of its larger objects copies them through
  `__aeabi_memmove8` (2 on `riscv32imac-unknown-none-elf`). In both, one
  of the Arm routines is `__aeabi_memmove4`, which the object database's
  event index links by keeping its lists in order with `Vec::insert` and
  `Vec::remove` (#2920); it adds an entry point, not a routine.
  `scripts/ci/test-firmware-size.py` tests the helper on small ELF files
  it builds itself, in the Lint job. CI runs the check in the Portable crates and firmware job,
  after the `no_std` check, which already sets up bare-metal targets,
  rather than in a job of its own that would install the toolchain again
  for builds that take seconds.
- **What `.text` holds.** Each image's `.text` includes its scenario, not
  just the stack it links. The check's by-crate list shows the split: on
  `thumbv7m-none-eabi`, the MS/TP image's 16.4 KB is about 6.4 KB of
  `bacnet-mstp-core`, 5.5 KB of the scenario (with the core code it
  inlines), 1.5 KB of compiler-builtins and startup code (memory copies
  and fills, and the reset handler; the list shows the unmangled part
  separately) and 2.9 KB of `bacnet-mstp-codec`, about 1.3 KB of it the
  COBS and CRC-32K of extended frames, which its stream decoder and
  encoder can reach though the scenario sends none. Only `thumbv6m-none-eabi`,
  which has no divide instruction, also links compiler-builtins' 32-bit
  multiply and divide routines. The apdu image's 37.4 KB on
  `thumbv7m-none-eabi` is about 13 KB of `bacnet-encoding`, 8.6 KB of the
  scenario with the library code it inlines, 3.7 KB of `core` (formatting
  among it), 2.8 KB of `bacnet-services`, 2.4 KB of `bytes` and 2.1 KB of
  compiler-builtins; about 4 KB of its 5.2 KB of `.rodata` is text, nearly
  all of it error messages and their labels. Of the node image's 12.2 KB,
  about 3.0 KB is credited to `bacnet-bip-core`, 0.6 KB to
  `bacnet-bip-codec`, 0.7 KB to compiler-builtins (memory copies and
  fills) and 6.8 KB to the scenario, which inlines much of the engine; of
  the bbmd image's 8.5 KB,
  4.8 KB to the scenario with the receive rules and table code it inlines,
  1.1 KB to the codec, 0.9 KB to `bacnet-bip-core` and 0.7 KB to
  compiler-builtins. The mstp-extended image's 15.5 KB is about 5.5 KB of
  `bacnet-mstp-core`, 5.6 KB of the scenario with the core code it
  inlines and 2.9 KB of the codec: smaller than the mstp image, whose
  scenario also drives the codec's stream decoder on its own. The router
  image's 42.8 KB is about 10.6 KB of `bacnet-router-core`, 6.0 KB of
  `bacnet-mstp-core`, 2.7 KB of `bacnet-bip-core`, 2.6 KB of
  `bacnet-mstp-codec`, and 17.1 KB of the scenario and its reset entry,
  which inline much of the engine, both glue modules and the BBMD tables.
  `bacnet-bip-core` avoids the two patterns that link `memmove` (#1667):
  it copies a 6-octet B/IP address's IP and port apart into a BDT's own
  row and the FDT rows of a Read-FDT-Ack, which copied whole linked it on
  `thumbv6m-none-eabi`, and the node shifts its queued events by swaps,
  where `rotate_left` linked it on every target. The MS/TP stack avoids
  them too (#1691): the codec's stream decoder drops octets by moving a
  start offset and moves what it holds to the front only in pieces that
  don't overlap, and the core's queues keep each item in its slot until
  it leaves, so no removal shifts the others. `bacnet-router-core` avoids
  them as well (#1679): its sorted table and searches, its hold-down
  records, the networks one message claims and its output queue move
  elements by swapping two distinct ones, never with `copy_within` or a
  copy between elements, which linked it on every target (1.1-1.4 KB of
  text on Cortex-M, 0.8 KB on RISC-V); `slice::swap` links it too for an
  element as large as a route, since it has to allow equal indices.
- **RAM.** Most scenarios keep their buffers in statics, so `.bss`
  measures them; the mstp-extended image's scenario is the exception,
  below. The MS/TP image keeps everything large the core borrows in its
  static, the firmware pattern the core's crate docs describe: receive
  storage, queues (3,360 octets for `FixedQueues<4, 2>`) and
  `ActionBuffers<1>` (1,028), 5,544 octets in all with the codec part's
  buffers. The core itself, 520
  octets on these targets, is built on the stack. `.bss` doesn't count the
  stack; the [emulation check](#emulation-manual) measures how deep it goes.
  The mstp-extended image's static holds only what the core borrows,
  7,712 octets: receive storage of 1,516 octets, `FixedQueues<1, 1,
  1497>` and `ExtendedActionBuffers<1>`. Each more queue slot would add
  about 1.5 KB. Its scenario keeps its own NPDUs and frames on the stack,
  and only while it builds or checks them. The node image's `.bss` is
  240 octets: its two 64-octet datagram buffers, one received and one
  sent, since the port sends while the received one is still borrowed,
  and the two `HeldBroadcast<54>` slots the port holds the node's
  broadcasts in until its first registration resolves, 56 octets each. A
  slot is as long as the link's broadcasts may be, so the image gives its
  link the least budget a link takes, 64 octets, for 54-octet broadcasts;
  at the hosted transport's budget, 1,507 octets, each slot would take
  1,500. The bbmd image's is its two datagram buffers and
  what the port lends the tables for a decision's destinations and a
  Read-FDT-Ack's rows, 240 octets. The node and its port, 752 octets and
  a little more on these targets, and the bbmd image's port and tables
  are built on the stack. The router image's static is 15,536 octets on
  these targets:
  - the router's `Storage<2, 8, 8, 4>`, 3,152: a 1,497-octet output
    scratch, a table of 8 routes (120 octets each) and 8 hold-down
    records, 4 searches, the output queue and the counters (16 drained
    `u32`s, which the image takes once, at the end);
  - the MS/TP core's receive storage (1,516), `FixedQueues<1, 2, 1497>`
    (4,688) and `ExtendedActionBuffers<1>` (3,028). Two broadcast slots,
    since the router queues its startup Network-Number-Is and I-Am-Router
    together; one unicast slot, since each step's sends leave on the next
    token;
  - the B/IP socket's two datagram buffers, 1,507 octets each: the one
    received, which the router reads in place, and the one sent, which
    the port's `Datagrams` encodes into;
  - where the BBMD writes one decision's destinations, 40, and a
    Read-FDT-Ack's rows, 20.

  The router (88 octets), the MS/TP core (528), the BBMD port and the
  BBMD's tables (72) are built on the stack; a BBMD port runs no node. A
  BBMD port holds no broadcasts, so the image has no `HeldBroadcast`
  slots; a foreign-device port would need its `hold` of them, each as long
  as `Link::max_npdu(Cast::Broadcast)`, 1,497 octets at the default
  budget.
  `cargo nextest run -p firmware-link` prints the host sizes from the
  `ram_sizes` tests. The apdu image's
  `.bss` is its 1 KiB arena and the allocator's 32-octet state: what its
  scenario builds lives in the arena or on the stack, and
  `heap_fits_the_arena` measures the arena's use.
- **Raising a budget.** Each budget is the measured size plus 12%, rounded
  up to 16 octets. When a change grows an image on purpose, the error
  suggests a new budget; update it and the measured sizes in the file's
  comments, and say in the PR why the image grew. That makes the growth a
  reviewed change. `check-firmware-link.sh --suggest` prints a full budget
  table for each image as it builds now.

```bash
rustup target add thumbv7m-none-eabi thumbv6m-none-eabi riscv32imc-unknown-none-elf thumbv7em-none-eabihf riscv32imac-unknown-none-elf
bash scripts/ci/check-firmware-link.sh                       # every target
bash scripts/ci/check-firmware-link.sh thumbv6m-none-eabi    # one
bash scripts/ci/check-firmware-link.sh --suggest             # budgets as the images build now
cargo nextest run -p firmware-link                           # the scenarios, natively
python3 scripts/ci/test-firmware-size.py                     # the size helper's tests
```

### Emulation (manual)

The [firmware link test](#firmware-link-test) builds its images and CI never
runs them. `scripts/emu/emulate-firmware.sh` (#1651) runs them, on boards
QEMU emulates, so each stack's code executes on the instruction set it was
built for. It is a manual check, run at intervals such as a toolchain bump
or a change to a `no_std` crate's hot paths: no push, pull request or
schedule runs it, and no required check depends on it.

- **What runs.** The `emulate` feature of `firmware-link`, with one board
  feature, builds an emulation build of each image (mstp, mstp-extended,
  bip, node, bbmd, router, device and apdu). Its reset entry runs the same scenario
  as the link test's image, with its input still behind `black_box`, then
  checks the summary against the one the host test asserts:
  `firmware_link::mstp::EXPECTED`, `mstp_extended::EXPECTED`,
  `bip::EXPECTED`, `node::expected()`, `bbmd::EXPECTED`,
  `router::expected()`, `device::expected()` and `apdu::expected()`,
  shared by both so they
  can't drift. The router image is built for every board but runs only on
  the two with more than 16 KiB of RAM (see Stack, below). It prints the
  summary and a verdict through semihosting and exits with a status QEMU
  passes on (below). The build uses the `emulate` profile, the `firmware`
  profile under its own name, so the link test's images in
  `target/<triple>/firmware` stay as they were; they are built without the
  feature, and are byte for byte what they were before it existed.
- **Semihosting** comes from the `semihosting` crate (taiki-e), which
  covers Arm M-profile and RISC-V without `cortex-m`, whose `bare-metal`
  dependency Cargo Deny refuses (RUSTSEC-2026-0110). It is a bare-metal,
  optional dependency with no dependencies of its own, so host builds never
  compile it; `Cargo.lock` lists it, so Cargo Deny covers it.
- **Boards.** Each has its own memory layout in `firmware/link/boards/`,
  which `build.rs` takes instead of the generic `memory.x` when the board's
  feature is on; the sizes come from QEMU's own memory map (`info mtree`).
  The script names a board by its QEMU machine.

  | Board (QEMU machine) | Feature | CPU | Target | Flash, RAM | Why |
  | --- | --- | --- | --- | --- | --- |
  | `microbit` | `board-microbit` | nRF51822, Cortex-M0 | `thumbv6m-none-eabi` | 256 KiB at 0, 16 KiB at `0x20000000` | QEMU's ARMv6-M board, with the smallest RAM, the tightest fit for the stacks |
  | `lm3s6965evb` | `board-lm3s6965evb` | LM3S6965, Cortex-M3 | `thumbv7m-none-eabi` | 256 KiB at 0, 64 KiB at `0x20000000` | The usual Cortex-M3 board for QEMU, with the link test's layout's sizes (QEMU's other is `mps2-an385`) |
  | `netduinoplus2` | `board-netduinoplus2` | STM32F405, Cortex-M4F | `thumbv7em-none-eabihf` | 1 MiB at `0x08000000`, 128 KiB at `0x20000000` | The link test's addresses, and an FPU, which cortex-m-rt turns on for an `eabihf` target |
  | `sifive_e` | `board-sifive-e` | SiFive E31, RV32IMAC | `riscv32imc-unknown-none-elf` | 512 KiB of the XIP flash from `0x20400000`, 16 KiB at `0x80000000` | Like an MCU: code runs in place from flash and data lives in a small RAM, where `virt` loads everything into its RAM. RV32IMC code runs unchanged on an RV32IMAC core |

  Each board's target is one of the link test's too, so its images have
  size budgets as well; `thumbv7em-none-eabihf` joined them for
  `netduinoplus2` (#1660).
- **Exit statuses.** QEMU exits with the image's status. A run fails on
  any status but 0:

  | Status | Meaning | What the image prints |
  | --- | --- | --- |
  | 0 | The summary is as expected, with stack paint to spare | `summary: …`, then `PASS <image> on <board> (<target>): …; stack peak N of M octets` |
  | 1 | The summary differs | `expected:` and `actual:`, each pretty-printed so they diff field by field, then `FAIL …` |
  | 2 | The summary is as expected, but no stack paint is left: the stack may have run into the statics | `FAIL …` |
  | 3 | The CPU faulted | `FAIL …: HardFault at pc …` on Cortex-M, `exception <mcause> at pc …` on RISC-V |
  | 101 | The image panicked | `FAIL …: panicked at <file>:<line>:<column>:` and the message |
  | 124 | Still running at the timeout (30 s by default), so the runner killed it | Whatever it printed before. A hang, or a fault before the handlers could report |

  For a fault, look up the program counter in the emulation build, such as
  `target/thumbv6m-none-eabi/emulate/mstp`, with `llvm-objdump -d` or
  `addr2line`. On `lm3s6965evb`, QEMU warns that the board's Ethernet
  controller "has no peer"; nothing uses it, and the warning is harmless.
- **Stack.** At reset the runtime paints the stack, from the end of the
  statics to the top of RAM, with `0xCCCC_CCCC`: cortex-m-rt's
  `paint-stack` feature on Cortex-M, and on RISC-V a `__pre_init` in
  assembly, which riscv-rt's `pre-init` feature calls before RAM is set up.
  After the scenario the harness scans up from the bottom for the first
  word that lost the paint, before it builds the expected summary or
  prints anything, and reports that depth as the peak. It counts the
  words the scenario's frames wrote, so a frame's untouched padding goes
  uncounted, and it covers the emulation build, which runs the same
  scenario code with the same profile as the link test's image. The peaks,
  measured with Rust 1.99.0 and QEMU 10.0.13 when the mstp-extended, node
  and bbmd images joined (#1664, #1667), the two MS/TP images' again
  when the core stopped copying a queued NPDU onto its stack (#1691), and
  the node, bbmd and router images' again after their ports changed
  (#1774), in octets, and on the two 16 KiB boards the stack's room, all
  of RAM above the statics:

  | Target (board) | mstp | mstp-extended | bip | node | bbmd | router | apdu |
  | --- | --- | --- | --- | --- | --- | --- | --- |
  | `thumbv6m-none-eabi` (`microbit`) | 2,040 (10,840) | 3,020 (8,672) | 2,220 (16,252) | 5,444 (16,144) | 2,380 (16,144) | not run (880) | 2,768 (15,328) |
  | `thumbv7m-none-eabi` (`lm3s6965evb`) | 1,824 | 2,868 | 2,100 | 4,972 | 2,260 | 4,456 | 2,536 |
  | `thumbv7em-none-eabihf` (`netduinoplus2`) | 1,832 | 2,868 | 2,100 | 4,972 | 2,260 | 4,456 | 2,536 |
  | `riscv32imc-unknown-none-elf` (`sifive_e`) | 1,712 (10,840) | 2,732 (8,672) | 2,020 (16,252) | 4,808 (16,144) | 2,132 (16,144) | not run (880) | 2,464 (15,328) |

  So on ARMv6-M the MS/TP image needs about 7.6 KB of RAM: 5,544 octets of
  statics and 2.0 KB of stack. With extended frames on it needs about
  10.7 KB, 7,712 octets of statics and 3.0 KB of stack, which leaves
  5.6 KB of a 16 KiB part free. The core encodes a queued NPDU's frame
  straight from the queue's slot, so its send no longer grows with
  extended frames; the mstp-extended image's deepest point is its
  scenario's, taking in the peer's 600-octet reply with about 1.2 KB of
  the scenario's own buffers for it live. Until #1691 the core copied the
  NPDU onto its stack, and the image peaked at 6,136 octets there.
  The node image's peak is mostly the scenario's own. When it joined
  (#1667), its ARMv6-M frame was 2.8 KB, holding the 800-octet summary,
  the 752-octet node and the result `Node::new` builds it in, and the
  reset entry kept the 0.8 KB summary it got back; the engine's calls went
  about 1.1 KB deeper. Driving the node through a `NodePort` (#1766)
  made it 0.7-0.8 KB deeper.
  The router image needs about 20 KB: 15,504 octets of statics and 4.5 KB
  of stack. When it joined (#1679), its BBMD port held a node, and the
  image peaked 1.2 KB deeper; the port no longer holds one (#1767). On the 16 KiB boards
  the statics leave 880 octets, so `emulate-firmware.sh` builds the image
  for them and doesn't run it; run anyway, it faults on both as its stack
  reaches the statics. The extended frames Clause 9.3 asks of a router's
  MS/TP port are most of those statics, so no standard-frame router image
  is offered for those boards.
  The device image, measured when it joined (#1771) with the same
  toolchain and QEMU, peaked at 2,652 octets on `microbit`, 2,284 on
  `lm3s6965evb`, 2,292 on `netduinoplus2` and 2,172 on `sifive_e`; its
  3,496 octets of statics leave the 16 KiB boards 12,888 for the stack.
- **Stack budgets.** `firmware/link/stack-budget.toml` (#1660) holds a
  budget for each board and image that runs there (the micro:bit and
  SiFive E tables have no router key), in a `[<board>]` table with a key
  per image: the peak measured when it was set plus 25%, rounded up to 16
  octets as the size budgets are. That is more headroom than their 12%,
  since one more buffer on the stack, or a change in what the compiler
  inlines, can move a peak by a whole frame. After the runs, the script
  hands what they printed to `scripts/ci/firmware_size.py --stack`, which
  reads the peak from each PASS line and prints a table of peaks against
  budgets. The run fails, and the script exits 1 as it does for a failed
  image, when a peak is over its budget, when an image the board's table
  lists printed no PASS line, or when one that passed has no budget. A run
  of every board also fails on a table for a board it doesn't have, left
  from one since removed; a run of some boards can't tell. When a run
  itself failed, the script keeps that run's status. A peak that needs a
  budget more than 20% under the one it has gets a notice to tighten it.
  As with a size budget, raising one is a reviewed change: say why the
  stack grew. `emulate-firmware.sh --suggest` prints the file's tables as
  the images run now, in place of the check; the file's comments record
  the peaks. CI never reads the file, since CI never runs the emulator.
- **The runner.** `emulate-firmware.sh` builds the images on the host with
  the pinned toolchain (clippy first, as the link test does), then hands
  them to `scripts/emu/run-qemu.sh`, which runs each on its board with a
  timeout, prints what it reports and a table of results, and exits
  non-zero if any failed; then the script checks the peaks the images
  printed against their stack budgets, above. By default the runs happen
  in a Docker image built
  from `scripts/emu/Dockerfile` on first use and tagged
  `rusty-bacnet-emu:<the first 12 hex digits of the Dockerfile's SHA-256>`,
  so editing the file builds a new image. It is reproducible: Debian 13.7
  slim pinned by its index digest (amd64 and arm64), apt pointed at the
  Debian snapshot archive at the date that image was built from, and
  `qemu-system-arm` and `qemu-system-riscv` pinned to version
  `1:10.0.13+ds-0+deb13u1` (QEMU 10.0.13). The image takes about 330 MB;
  remove it with `docker image rm rusty-bacnet-emu:<tag>`. The container
  gets no network and read-only mounts of the images and `scripts/emu`.
  `--native` runs the same `run-qemu.sh` on the host's QEMU instead
  (Homebrew's `qemu` on a Mac), whose version may differ.

```bash
rustup target add thumbv6m-none-eabi thumbv7m-none-eabi thumbv7em-none-eabihf riscv32imc-unknown-none-elf
bash scripts/emu/emulate-firmware.sh                     # every board, QEMU in Docker
bash scripts/emu/emulate-firmware.sh microbit sifive_e   # some boards
bash scripts/emu/emulate-firmware.sh --native            # the QEMU on PATH (brew install qemu)
bash scripts/emu/emulate-firmware.sh --timeout 60        # seconds per image (default 30)
bash scripts/emu/emulate-firmware.sh --suggest           # stack budgets as the images run now
```

- **The workflow.** `.github/workflows/emulation.yml` runs the script, with
  Docker, on GitHub's `ubuntu-24.04` runner. Its only trigger is
  `workflow_dispatch`: start it from the Actions tab ("Emulation", then
  "Run workflow" on a branch) or with `gh workflow run emulation.yml --ref
  <branch>`, and follow it with `gh run watch`. Its one job, "Emulation:
  firmware images under QEMU", reads the repository and nothing else. It
  isn't part of `CI OK` or `Native OK`, and `scripts/release/ci_gate.py`
  reads only `ci.yml` and `native-tests.yml` runs, so it can never stand in
  for either.
- **Cost.** On an Apple M5 with Docker Desktop, a run of every board takes
  about 30 s from a cold target directory, clippy and the builds included,
  and about 15 s warm, the twenty-six QEMU runs under a second each.
  Building the Docker image the first time adds about 30 s.

### NAT topology (manual)

`examples/docker/nat/run.sh` checks B/IP across real NAT routers (Annex
J.7.5, #940, #942): two BBMD sites, each behind an iptables router that
port-forwards UDP 47809, after the two-site example of the annex; a foreign
device on the "internet" network; and one behind a router that forwards
nothing. Each foreign device must hear both sites' devices answer its
Who-Is. The tests' loopback NAT shim
(`crates/bacnet-transport/tests/bip_nat`) covers the same rules on every
CI run; this is the check against a kernel's NAT.

- **Locally:** `bash examples/docker/nat/run.sh` (Docker with Compose v2;
  Linux, or Docker Desktop). It builds the image, probes, prints the BBMD
  logs on a failure and tears everything down.
- **On GitHub:** `.github/workflows/nat-docker.yml`, `workflow_dispatch`
  only, like the emulation check. Its job is named "NAT (manual): ...", so
  it never stands in for CI OK or Native OK.

### Interoperability with the C bacnet-stack (manual)

`scripts/interop/bacnet-stack/run.sh` runs our client, alone and in a node,
against another BACnet stack (#3263): it fetches the
[C bacnet-stack](https://github.com/bacnet-stack/bacnet-stack) at a pinned
commit, builds its example server, starts it on loopback, and checks
segmented reads, requests in segments and confirmed COV notifications
datagram by datagram. That server proposes a window of 32 for an answer in
segments, where our own proposes one, so the check finds faults that the
tests against our own server can't show (#3256). What it covers, a recorded
run, and the licences of that stack, of which this repository holds nothing,
are in [its README](../scripts/interop/bacnet-stack/README.md).

- **Locally:** `bash scripts/interop/bacnet-stack/run.sh` (Linux or macOS,
  with git, CMake, a C compiler, Python 3 and access to GitHub). It stops the
  server and removes its folder when it ends.
- **On GitHub:** `.github/workflows/interop-bacnet-stack.yml`,
  `workflow_dispatch` only, like the NAT check. Its job is named "Interop
  (manual): ...", so it never stands in for CI OK or Native OK.
- **The probe** is an example of `bacnet-integration-tests`, so every CI run
  still lints and builds it, and `tests/interop_exchange.rs` there tests its
  check of the datagrams.

### Perf counts (manual)

`scripts/perf/perf_counts.py` compares two commits by callgrind
instruction counts and allocator calls per request, with the gates and
method in [Benchmarks.md section 10.4](../Benchmarks.md#104-counting-harness)
(#1978, #1979). It builds the baseline twice and the candidate once in the
Docker image `scripts/perf/Dockerfile` pins, and exits non-zero when the
candidate isn't accepted.

- **Locally:** `python3 scripts/perf/perf_counts.py run --baseline dev
  --candidate <branch> --out <new directory>` (Docker on Apple silicon or
  another arm64 host). Its tests: `python3 -m unittest discover -s
  scripts/perf`.
- **On GitHub:** `.github/workflows/perf-counts.yml`, `workflow_dispatch`
  only, on the `ubuntu-24.04-arm` runner, with the baseline ref, the
  candidate ref, the workloads (`rp,wp,rpm` by default; add `node` for the
  same requests between two nodes, #2617, which `all` leaves out) and the
  aim as inputs (`rp` for an
  optimization, `none` for the no-regression check); the same ref twice
  measures the noise floor. It runs the script's tests first, puts the
  verdict table in the run summary, writes per-function changes to
  `attribution.md` when the comparison fails, and uploads the tables and
  the raw callgrind files as artifacts. Its job is named "Perf counts: ...", so it never stands in for
  CI OK or Native OK.

### Runner

Every Linux job runs on GitHub's `ubuntu-24.04` hosted runner, an x86_64 VM
with 4 vCPUs, 16 GB of RAM and about 14 GB free on `/`. A job runs on the VM
itself, not in a container, as the unprivileged `runner` user with
passwordless `sudo`, and installs what it needs (see [Tool pins](#tool-pins)).
Hosted runners take any PR, including one from a fork, which a self-hosted
runner shouldn't.

**Disk.** The largest job, Test, needs about 6 GB: about 3 GB of `target/` for
the every-feature test build, which the doctests and the CLI's feature-off
tests mostly reuse, 1 to 2 GB of Cargo registry (the downloaded crates and
their unpacked sources) and under 1 GB of toolchain. Clippy's `target/` is about 1 GB for the host, plus the Windows and
macOS check builds. Those `target/` sizes are from the same builds on macOS
arm64 with the workflow's build settings (October 2026); Linux builds without
debug info should come out about the same. So the jobs neither delete the image's
preinstalled SDKs nor move `target/` to another disk. Each build job ends with
a "Disk use and limits" step that logs `df`, the sizes of `target/`,
`CARGO_HOME` and `RUSTUP_HOME`, and the descriptor limits. If a job ever runs
short, remove the preinstalled SDKs no job uses (Android, .NET, GHC) in a step
before the build.

**Privileges and limits.** The Forgejo jobs ran as root in a Docker container
whose soft limit on open files was 1024. On the hosted runner they run as
`runner` on the VM's own network stack:

- No test needs root or a capability. The tests that open AF_PACKET sockets
  (`bacnet-integration-tests`' `ethernet_network_numbers`, `CAP_NET_RAW`) or
  need an isolated IPv6 link (`bacnet-transport`'s `ipv6_selected_link*`) are
  `#[ignore]`d and run only on a host set up for them. Otherwise the
  `ethernet`, `serial` and `serial-gpio` features are compiled and
  unit-tested without hardware; the serial-port listing test reads
  `/sys/class/tty`, which the VM has.
- The MS/TP token ring is tested without a serial port on
  `bacnet-mstp-sim`, a simulated RS-485 bus in virtual time that runs real
  `bacnet-mstp-core` masters (#1605). Its scenarios, randomized fault runs
  included, take a few seconds of wall time and read no clock. To widen the
  randomized runs locally, run
  `MSTP_SIM_SEEDS=400 cargo nextest run -p bacnet-mstp-sim -E 'binary(property)'`.
  Host and mixed-node runs use buffered, timestamped reads, seeded chunk
  boundaries, serial-drain completion and optional content-matched echo.
  Paired paused-time fixtures also drive the public `MstpTransport` boundary.
  Ready application answers wait for drain/echo completion; first-reply
  timing follows the accepted request's physical end across unrelated traffic.
  Configurable post-drive holds keep physical ownership after the final data
  stop, with separate release records, overlap checks and receiver gating.
  The model uses a conservative maximum of 14 bit times after the stop ends
  to satisfy the different reference edges in 135-2020 9.2.3 and 9.5.3;
  core and host completion timestamps keep their final-data/drain semantics.
  Idle holds do not generate characters or extend the line-activity clock.
  Default-zero inter-octet gaps capture one schedule per transmission and
  permit at most 19 bit times after each non-final stop bit; the 20-bit idle
  limit includes that stop bit. Positive long-frame scenarios explicitly
  provision local watchdog and queue-age budgets. Octet-mode watchdog expiry
  truncates the frame and releases its driver; final-stop and later-octet
  deadline ties have separate regression tests. Host operations retain the
  production write/drain/echo wait without polling core deadlines. Their
  recorded start, watchdog, wire-end, completion and notification times
  distinguish budget overruns without claiming an observed host abort.
  Buffered hosts also model a captured local self-echo return delay before
  ordinary read latency. A bounded FIFO preserves physical character/error
  provenance across completion and new writes, and power loss cancels it.
  Compact counters expose overflow and cancellation; bounded traces show
  requested availability and FIFO deferral. This local policy changes no
  physical bus timing. The simulator and the public transport run the same
  echo filter, `bacnet-mstp-core`'s, whose own tests cover its cases
  (#2933). Bus-generated read sequences are replayed through the public
  transport for Grace, Residual and Probe boundaries, expired and missing
  copies, and ordered peer payloads, so the two adapters around the filter
  are checked against each other. A separate simulator negative
  test retains parser-error and missed-receipt diagnostics when delayed local
  echo interleaves with peer traffic.
  Opt-in receiver-specific digital contention can capture a contributor,
  alter UART-clean data or retain framing errors on the same physical grid.
  Tests preserve global collision/release evidence, check standard and extended
  winner payloads, independently reject an altered standard CRC, and cover
  identical simultaneous intents, lifecycle eligibility and delayed actual
  self-echo. Bounded receipt candidates are correlated with the terminal
  character through real forwarding and a separate reference codec instance;
  later valid traffic cannot hide a missing winner. Parser synchronization,
  unsupported extended input and explicit filter dispositions qualify those
  checks. Seed replay is independent of scenario/jitter/chunk draws. Mixed
  adapters at 9600, 38400 and 115200 baud receive exact known traffic after
  bounded contention; this does not promise universal duplicate-token recovery
  or model electrical arbitration, UART resynchronization or clock drift.
  Physical wire checks remain active: randomized fault runs retain and assert
  diagnosed failures when a host starts before injected activity becomes
  readable; clean and settled operation must pass the strict checks. These
  simulations do not qualify physical serial hardware or USB timing.
- The watch hub in `bacnet-ops` is tested against a device that misbehaves at
  random, for hours of paused time a run (#3188). CI makes only the runs that
  once found a fault and a few more. To make others locally, run
  `WATCH_SEEDS=0..200 cargo nextest run -p bacnet-ops -E 'test(silence_tests::random)'`.
- The BACnet/SC hub capacity test needs about 2,100 descriptors and raises its
  own soft limit to that, which needs no privilege below the hard limit. The
  step above logs both limits.
- Two tests skip themselves on a host that doesn't deliver what they test:
  B/IP's `127.255.255.255` broadcast and B/IPv6's loopback multicast. Their
  output says when they skipped.

### Tool pins

The Linux jobs install their tools on the runner each time; there is no job
image.

- **Rust.** The runner image ships rustup. Each job installs the channel that
  `rust-toolchain.toml` pins, with the minimal profile plus the
  components that file lists, makes it the default, and uninstalls the
  image's own toolchains: rust-cache hashes every installed toolchain into its
  key, and the image's `stable` moves with image updates, which would start
  the jobs cold each time. The Clippy (each published crate) job adds the
  `x86_64-pc-windows-msvc` and `aarch64-apple-darwin` standard libraries for
  the per-crate default-features check. The Portable crates and firmware job
  adds the bare-metal targets in `NO_STD_TARGETS` for the `no_std`
  check and `wasm32-unknown-unknown` in `WASM_TARGETS` for the wasm32 check
  (neither clippy nor rustdoc links, so nothing else is needed), and the
  targets in `FIRMWARE_TARGETS` for the [firmware link test](#firmware-link-test), which
  links with the `rust-lld` that rustc ships. The
  MSRV job adds the MSRV toolchain and sets `RUSTUP_TOOLCHAIN` to it.
  [`fuzz.yml`](#fuzzing) installs only the dated nightly in
  `RUST_FUZZ_NIGHTLY` and sets `RUSTUP_TOOLCHAIN` to it the same way.
- **Tools.** [`.github/ci-pins.env`](../.github/ci-pins.env) pins
  cargo-nextest, cargo-deny, cargo-audit, cargo-machete, maturin and
  cargo-fuzz, each with the
  SHA-256 of its Linux x86_64 release archive, the MSRV, the fuzz nightly and
  the native tests' Python version. [`scripts/ci/install-tools.sh`](../scripts/ci/install-tools.sh)
  downloads the tools a job names, checks each archive against its digest
  before unpacking it, and puts the binaries in `~/.cargo/bin`.
  `native-tests.yml` reads the cargo-nextest, maturin and Python versions from
  the same file.
- **apt.** Each job names its packages in `APT_PACKAGES` (`libpcap-dev` for
  Clippy, Test and MSRV; `python3-venv` and `libpython3-dev` for the Python
  job) and installs only those the image lacks, so a job whose packages are
  all there skips `apt-get update`. The image already has the C toolchain,
  `pkg-config`, CMake, Perl, `file`, `jq`, Python 3.12 and `openssl`. Nothing
  needs libudev: `serialport` builds without it.

The Lint job's "Check the pins" step fails when:

- a line of `.github/ci-pins.env` isn't a comment, blank, or `NAME=value` with
  a plain value (letters, digits, dots and hyphens, starting with a letter or
  digit), or a name is set twice;
- a `*_SHA256` value isn't 64 lowercase hex digits;
- `rust-toolchain.toml`'s channel isn't an exact release, or
  `RUST_FUZZ_NIGHTLY` isn't a dated nightly (`nightly-YYYY-MM-DD`);
- `RUST_MSRV` differs from `Cargo.toml`'s `rust-version` or from
  `scripts/ci/check-msrv.sh`'s default toolchain.

**Bumping a pin:**

- **Toolchain:** `rust-toolchain.toml`; both workflows install from it. A new
  compiler changes the firmware images' sizes, so re-measure
  `firmware/link/size-budget.toml` with it: `bash
  scripts/ci/check-firmware-link.sh --suggest` prints a budget table for each
  image, each size plus 12% (see [Firmware link test](#firmware-link-test)).
  Copy the tables into the file, and the sizes the check then prints into
  its comments. Then re-measure `firmware/link/stack-budget.toml` the same
  way: `bash scripts/emu/emulate-firmware.sh --suggest` runs the
  [emulation check](#emulation-manual) and prints its tables, each peak
  plus 25%. Copy them into the file, and the peaks into its comments and
  that section's table.
- **MSRV:** `Cargo.toml`'s `rust-version`, `RUST_MSRV` and
  `scripts/ci/check-msrv.sh` together. The minimum increases only in minor
  releases, to a stable Rust release at least about six months old. From 0.15.0
  the workspace uses edition 2024 and requires Rust 1.95, released
  on [2026-04-16](https://blog.rust-lang.org/2026/04/16/Rust-1.95.0/). The
  pinned development toolchain remains separate from this minimum.
- **Fuzz nightly:** `RUST_FUZZ_NIGHTLY`, normally to a nightly of the
  release `rust-toolchain.toml` pins (`rustc +nightly-<date> -V` names the
  version). Run `bash scripts/ci/fuzz.sh check` and `build` with it first:
  a new nightly can bring new clippy lints.
- **A tool:** its `*_VERSION` and `*_SHA256` together. The digest is of the
  archive the comment above it names:
  `curl -sSfL <url> | sha256sum`.

The [release](#release) reads the same file for pins of its own for its
[builds](#builds): the manylinux2014 images' digests, rustup-init's version
and digests, and libpcap's version and digest. The same format check covers
them. Its builds install maturin from
`scripts/release/maturin-requirements.txt`, by sha256, at the
`MATURIN_VERSION` here. CI's stub check installs mypy the same way, from
`crates/rusty-bacnet/stubtest-requirements.txt` (its header says how to move
it).

### Caches

GitHub gives the repository 10 GB of Actions cache. Past that it evicts the
least recently used entries, which can be `dev`'s current ones, and it evicts
any entry unused for seven days. On 4 October 2026 the caches had reached
12.3 GB, mostly entries no run would restore again (#1471).

- **Saves.** Only runs on `dev` save Rust caches: merges, the weekly run and
  manual runs there. PR runs only restore them, and so does the
  [flake hunt](#flake-hunt), which never saves. The
  [fuzz corpora](#fuzzing) are artifacts, not cache entries.
- **Pruning.** After a green run on `dev`, each workflow's **Prune caches**
  job runs [`scripts/ci/prune-caches.sh`](../scripts/ci/prune-caches.sh) with
  `actions: write`. It keeps the two newest rust-cache entries of each family
  (one job on one OS: the key without its environment and lock hashes, such
  as `v0-rust-test-Linux-x64`) and every other entry on `dev`, such as
  setup-node's, and deletes the rest: older Rust entries, and every entry on
  another ref. It logs each deletion with its key, ref, size and reason, and
  the total before and after. The Lint job runs its regressions,
  [`scripts/ci/test-prune-caches.sh`](../scripts/ci/test-prune-caches.sh),
  against a stub `gh`, with no network and no real waits.
- **Out-of-order runs.** Runs on `dev` don't always finish in merge order,
  so the newest entry of a family can come from an older merge. Only the run
  for `dev`'s current head prunes (an older one logs that and stops), and
  keeping two entries per family leaves the current head's in place even then. To see what it would delete, with `gh`
  signed in: `bash scripts/ci/prune-caches.sh --dry-run jscott3201/rusty-bacnet`.
- **Budget.** One set of Rust caches was about 4.5 GB in December 2026:
  native Lint and Python 914 MB on macOS and 850 MB on Windows, native Tests
  520 and 398 MB, Test (Linux, full features) 772 MB, Clippy 593 MB and Python
  bindings 582 MB. With two sets and setup-node's 106 MB, the prune left
  9.2 GB (9,435 MiB) of the 10 GB. So three Linux jobs keep no cache: Clippy
  (each published crate), Portable crates and firmware, and Test (Linux, other
  feature sets). From cold they took 7 to 9 minutes, less than Test (Linux,
  full features) beside them. Before giving another job a cache, make room for
  two sets of it. For the same reason the two native Tests groups of a
  platform share one cache, which `apps` saves; `crates` builds the few
  dependencies it lacks.

## Native tests (macOS and Windows)

[`.github/workflows/native-tests.yml`](../.github/workflows/native-tests.yml)
runs the tests, clippy and rustdoc natively on GitHub-hosted macOS
(`macos-latest`, Apple Silicon) and Windows (`windows-latest`, the MSVC
toolchain) runners (#950). Each platform has three jobs, which run in parallel:

- two **Tests** jobs, such as **Tests (macOS arm64, apps)** and **Tests (macOS
  arm64, crates)**: the tests, the stack guard and the doctests of half the
  workspace, which share one test build;
- **Lint and Python (macOS arm64)** and **Lint and Python (Windows x86_64)**:
  clippy, rustdoc, the CLI's default-feature tests, and the Python bindings
  with their Python and Rust tests.

**Native OK** waits for all six and passes only when every one succeeded. It
runs even when a job failed or was cancelled, so it always reports, like
`ci.yml`'s `CI OK`. With `CI OK`, it is one of the two checks the merge gate
reads.

**Trigger.** Every PR to `dev` or `main`, every push to them (merges), and a
manual dispatch. Tag pushes don't run it. A merge to `dev` that could have
been a fast-forward to a PR head whose run passed `Native OK` skips the six
jobs as `ci.yml` skips its Lean ones
([Skipping identical merge runs](#skipping-identical-merge-runs)).

**Steps.** `NATIVE_FEATURES` is the `features=` list in
[`scripts/ci/local-macos.sh`](../scripts/ci/local-macos.sh), which the
workflow reads: every optional feature except the Linux-only `serial-gpio`
and `ethernet`, including per-crate ones such as `bacnet-endpoint/sc-tls`, and
`serial` (#958) among them. Windows also leaves out `bacnet-cli/pcap`, which
needs the Npcap SDK. The Tests jobs run, with `$GROUP_ARGS` split into words:

```bash
GROUP_ARGS=$(bash scripts/ci/native-test-group.sh apps "$NATIVE_FEATURES")   # or crates
cargo nextest run $GROUP_ARGS --locked --profile ci -E "not ($STACK_GUARD_TESTS)"
# stack guard (#953): STACK_GUARD_TESTS, only here, with 1 MiB thread stacks, after
# `ulimit -s 1024` on macOS so the CLI tests' `bacnet` processes get a 1 MiB
# main thread, as on Windows
RUST_MIN_STACK=1048576 cargo nextest run $GROUP_ARGS --locked --profile ci -E "$STACK_GUARD_TESTS"
cargo test --doc $GROUP_ARGS --locked
```

[`scripts/ci/native-test-group.sh`](../scripts/ci/native-test-group.sh) picks
each group's packages: `apps` is a list in the script (the server, the
endpoint, the CLI, the MCP server, `bacnet-tool` and the integration tests) and
`crates` is every other workspace member, so a new crate is always tested. Its
arguments also name every feature each package has in a build of the whole
workspace, because selecting some packages would drop the features the others
turn on, and the tests behind them. The script also gives the
[flake hunt](#flake-hunt) its groups. `ci.yml`'s Lint job checks both sets
([`scripts/ci/test-native-test-group.sh`](../scripts/ci/test-native-test-group.sh)).
When one group's jobs become much the longer, move a package between them.
Both need the crates below them, so a half builds in about two thirds of the
time of the whole, not half.

The Lint and Python jobs run:

```bash
cargo clippy --workspace --exclude rusty-bacnet --all-targets --locked --features "$NATIVE_FEATURES" -- -D warnings
cargo clippy -p rusty-bacnet --all-targets --locked -- -D warnings
cargo clippy -p bacnet-cli --no-default-features --all-targets --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --exclude rusty-bacnet --no-deps --locked --document-private-items --features "$NATIVE_FEATURES"
RUSTDOCFLAGS="-D warnings" cargo doc -p rusty-bacnet --no-deps --locked --document-private-items
cargo nextest run -p bacnet-cli --locked --profile ci   # the CLI's feature-off tests
# Python $PYTHON_VERSION from actions/setup-python, in a fresh venv; the
# versions come from .github/ci-pins.env
python -m pip install "maturin==$MATURIN_VERSION"
maturin develop -m crates/rusty-bacnet/Cargo.toml --locked
python scripts/ci/run-python-tests.py crates/rusty-bacnet/tests
cargo nextest run -p rusty-bacnet --locked --profile ci
# Linux only (ci.yml's Python bindings job): the hand-written stub against
# the extension just built (#2930)
python -m pip install --require-hashes --only-binary :all: -r crates/rusty-bacnet/stubtest-requirements.txt
python -m mypy.stubtest rusty_bacnet --allowlist crates/rusty-bacnet/stubtest-allowlist.txt
```

When stubtest reports a difference, fix the stub (`rusty_bacnet.pyi`) to match
the module first. Add an entry to `stubtest-allowlist.txt` only for what the
stub can't express, under a group whose comment says why; stubtest also fails
on an entry that no longer matches anything, so a fixed one leaves the list.

The CLI's default-feature tests build `bacnet-cli` with its default features,
which the Tests job's build can't reuse, so they run in the shorter job.
PyO3 builds link setup-python's interpreter (`PYO3_PYTHON`), not the venv's.
Within a job every step runs even when an earlier one failed, so one run
reports each failure. `STACK_GUARD_TESTS` (in the workflow's `env`)
selects every server, client, endpoint, integration, CLI and MCP server
test, the benchmark SC mTLS tests and bacnet-transport's BACnet/SC tests; the guard step
runs `--no-run` first because rustc reads `RUST_MIN_STACK` too. The step before
it leaves those tests out: one that passes with a 1 MiB stack passes with a
larger one, and running them twice took five to six minutes of each Tests job
in December 2026. The per-crate default-feature checks
(`scripts/ci/check-default-features.sh`) aren't here: `ci.yml`'s Clippy (each published crate) job
runs them for Windows and macOS too, cross-checked (see
[Local checks](#local-checks)).

Before anything else, each Windows job stops the Microsoft Compatibility
Appraiser (#1003). Its `CompatTelRunner.exe` can take all four of the runner's
CPUs for seconds at a time, enough to blow a test's timing budget. The runner
image already disables the scheduled tasks that run it (those in
`\Microsoft\Windows\Application Experience\`). During a job, the Inventory and
Compatibility Appraisal service (`InventorySvc`) starts it instead, several
times, with its software-inventory module (`-m:aeinv.dll`). A diagnostic run
with process-creation auditing caught three launches in one job, the last of
which had used 53 s of CPU in five minutes; with this step, a second run had
none (October 2026, image windows-2025-vs2026). The step disables and stops that
service, disables any task that runs `CompatTelRunner.exe` in case a newer
image re-enables one, stops any running copy, and logs what it found. It
takes about two seconds and never fails the job.

**Toolchain and tools.** Both runner images ship rustup. The workflow reads
the channel and components from `rust-toolchain.toml`, so it has no toolchain
version to keep in step, and installs them with rustup's minimal profile. The
file's default profile would add `rust-docs`, thousands of small files that
took the step to about a minute on Windows, and up to three; without them it
takes 10 to 20 seconds. cargo-nextest is a prebuilt binary from
`taiki-e/install-action`, which checks the download against its own manifest,
and maturin comes from PyPI; their versions, and Python's, come from
[`.github/ci-pins.env`](../.github/ci-pins.env), as `ci.yml`'s do.
aws-lc-sys, which `sc-tls` pulls in, builds with the images' own C tools: on
Windows, MSVC with the NASM and CMake already on `PATH`. The SC tests make
certificates with the runner image's `openssl`.

**Efficiency.** The workflow can only read the repository
(`permissions: contents: read`; Prune caches alone can also write Actions
caches), and each job stops after 60 minutes. A newer push to a PR cancels
its running run. On `dev` each commit gets its own concurrency group, keyed by
its SHA, so no run is cancelled or replaced while pending and every merge gets
its own result. `Swatinem/rust-cache` keeps dependency builds, keyed per job
and OS on the toolchain, `Cargo.lock`, the manifests and `NATIVE_FEATURES`.
Only `dev` saves it, and only from a successful job, so a failed or cancelled
run never leaves a partial cache that later runs would restore by exact key.
GitHub lets a PR's run restore the default branch's (`dev`) cache, so every PR
starts from the last good `dev` build; see [Caches](#caches) for pruning. The
cache holds dependencies only, so most of a job is compiling the workspace and
its tests. In October 2026, with the jobs split, a run took about 11 to 12
minutes, cold or warm. The Windows Tests job, the usual floor, took 10 to 11.5
minutes; the macOS one 4.6 to 10.2, as macOS hosts vary widely in speed; the
Lint and Python jobs 6 to 8 minutes warm and 8 to 11 cold. With one job per
platform a run had taken a median 18.4 minutes, Windows being the slowest.

Two Windows build speedups were measured and left out. A ReFS Dev Drive for
the target directory, `CARGO_HOME` and `RUSTUP_HOME` made the test build two
to three minutes slower: Defender's real-time scanning is already off on the
runner image, with `C:\` and `D:\` excluded, and `D:` is a local NVMe disk, so
the virtual disk only added a layer. Linking with `rust-lld` instead of
MSVC's `link.exe` saved no more than the spread between runner VMs (the same
build took 3.6 to 5.1 minutes on different VMs).

**macOS capacity.** GitHub's free plan runs at most 5 macOS jobs at once
across the account, and the native tests already reach that cap: over 400
runs on 3 and 4 October 2026, when every pushed branch ran them, a macOS job
waited a median 0.1 minutes to start, 7.3 at the 90th percentile and up to 28.
Splitting macOS gives each run two macOS jobs and about 12% more macOS
minutes. Replaying those runs' arrival times against the caps, with each job's
time drawn from their history, the split came out ahead at 4 October's load
(median 10.9 minutes to a result against 13.0; 90th percentile 11.8 against
15.3) and at the median over both days (11.4 against 13.7). It queued longer
only in bursts of about 20 runs an hour, which fill the cap with either
layout: over both days its 90th percentile was 24.7 minutes against 22.9, and
over the busiest seven hours 36 against 29.

**Portable tests.** What the first Windows and macOS runs showed (#950):

- Text files check out with LF line endings on every OS (`.gitattributes`);
  Windows checkouts would otherwise get CRLF from `core.autocrlf`.
- Don't stand a loopback address in for a broadcast address. Windows reports
  delivery to `127.0.0.1` as unicast, and B/IP then drops an
  Original-Broadcast-NPDU. Drive a BBMD with what may arrive by unicast
  (Distribute-Broadcast-To-Network, Forwarded-NPDU), or call the handler with
  `Delivery::Broadcast`.
- Don't rely on sending to `255.255.255.255`: GitHub's macOS runners refuse it
  with `EHOSTUNREACH`.
- Compare `io::ErrorKind`, or the error the OS gives for the same call, not
  Unix error text.
- Stacks are smaller on Windows: the main thread gets 1 MiB (8 MiB on Linux
  and macOS), so `#[tokio::main]` binaries box their large futures, as
  `bacnet` does. Test threads get 2 MiB everywhere, and debug-build async
  fixtures can fill that. A debug build gives every future an async fn awaits
  at least one stack slot of its own, sized to the whole future, in that fn's
  poll frame, so a fixture or startup path that awaits many large futures has
  a large frame. Create such a future in a helper that boxes it
  (`boxed(|| step()).await`, as the server, SC and fixture code does since
  #953); `Box::pin(step())` in the caller still builds the full-size temporary
  in the caller's frame. The stack guard step catches regressions; to see how
  close a test is, bisect `RUST_MIN_STACK` (or `ulimit -s` for a binary's main
  thread). On nightly, `-Zprint-type-sizes` gives future sizes, and
  `-Cremark=prologepilog` gives each function's frame size.
- Another socket may bind `127.0.0.1:P` beside a wildcard `0.0.0.0:P` on
  Windows unless the first socket set `SO_EXCLUSIVEADDRUSE`, which an
  ephemeral B/IP or B/IPv6 socket now does. Linux refuses that bind. macOS
  refuses a plain one, but not one from a socket that sets `SO_REUSEADDR`, and
  has no option to prevent it.
- `localhost` resolves to `::1` first on Windows, and a refused loopback
  connect takes about 2 seconds there. The SC dialer races a host's
  addresses (RFC 8305 style), so a dial to `localhost` against an IPv4-only
  listener costs the 250 ms attempt delay rather than 2 seconds; a test whose
  timing depends on a dial must allow for it.

**Reading a run** (either workflow):

```bash
gh pr checks <n> -R jscott3201/rusty-bacnet   # every check on a PR's head
gh run list -R jscott3201/rusty-bacnet --workflow native-tests.yml --branch <branch>
gh run view -R jscott3201/rusty-bacnet <run id> --log-failed
gh workflow run native-tests.yml -R jscott3201/rusty-bacnet --ref <branch>  # run by hand
```

## Flake hunt

[`.github/workflows/flake-hunt.yml`](../.github/workflows/flake-hunt.yml) runs
tests over and over to catch failures too rare for a PR's single run. A
deadlock that failed about 3 runs in 1,000 got past PR CI and showed up only
as a rare macOS Python failure on `dev`. No check here is required for
merging; every job's name starts with `Hunt:`, so none can pass for `CI OK`
or `Native OK`, and the release's [CI gate](#ci-gate) reads only `ci.yml` and
`native-tests.yml` runs.

**When.** Nightly at 07:37 UTC, on the default branch (`dev`); by hand (see
below); and on a PR to `dev` or `main` that changes the workflow or its
scripts, [`scripts/ci/flake-hunt.py`](../scripts/ci/flake-hunt.py) and
[`scripts/ci/native-test-group.sh`](../scripts/ci/native-test-group.sh), with small
values (2 Python rounds, 2 minutes of stress), so that PR exercises the hunt
in about 15 minutes. A newer push to the PR cancels its older run; nightly and
manual runs are never cancelled, and a manual run waits for the one before it.

**Jobs.** **Hunt: settings** checks the values and sizes each hunt job's
timeout to fit them. Each hunt then runs on Linux x86_64 (`ubuntu-24.04`) and
macOS arm64 (`macos-latest`):

- **Hunt: Python suite** builds the extension as CI does (`ci.yml`'s Python
  bindings job on Linux, `native-tests.yml`'s Lint and Python job on macOS)
  and runs `python -m unittest discover -s crates/rusty-bacnet/tests` round
  after round, 20 by default. A round took about a minute in October 2026
  (63 s on Linux, 67 s on macOS). A failing round doesn't stop the loop:
  each failing test is recorded with its round, and the round's output goes
  in the job log and the job's artifact. The suite runs with `-v`, so a hang
  or crash names the test it happened in, and with `-X faulthandler`. A round
  still running after 10 minutes is a hang: SIGABRT makes faulthandler print
  every thread's Python stack, then the round's processes are killed. Rounds
  stop early, with a warning, when the next could overrun the job's timeout.
- **Hunt: nextest stress** runs `cargo nextest run --stress-duration 20m`
  over a quarter of the workspace, a different one each night, so four nights
  cover every crate. `native-test-group.sh`'s `hunt-` groups name the
  quarters: `requests` (the client, server, endpoint and network layer),
  `links` (the transport, `bacnet-ops`, `bacnet-tool`, the MCP server and the
  integration tests), `commands` (the CLI and the benchmarks) and `rest`,
  every other crate. It uses the `ci` profile and the features each crate has
  in CI's whole-workspace build: `LINUX_FEATURES` from `ci.yml` on Linux and
  `local-macos.sh`'s list on macOS. The profile's `fail-fast = false` keeps
  the run going through failures, and its 2-minute limit per test turns a
  hang into a `TIMEOUT`. nextest finishes the iteration that is running when
  the time is up. Each failing test is recorded with its iteration, and
  `--status-level slow` keeps passing tests out of the log. The job fails on
  any recorded failure, whatever nextest exits with: before 0.9.148 a stress
  run exited 0 unless its last iteration failed, and six nights from October
  to November 2026 passed with failing tests in their logs.

With the defaults each hunt job has a 60-minute timeout. Each job restores the
Rust cache of the CI job that builds the same way (Python bindings, Test,
Lint and Python, Tests) by naming that job in rust-cache's `key`, with
`add-job-id-key: false`, and saves nothing. rust-cache hashes every `CARGO*`,
`RUST*`, `CC*`, `CFLAGS*`, `CXX*` and `CMAKE*` variable and the feature list
into its key, so the workflow's `env` must keep matching `ci.yml`'s and
`native-tests.yml`'s; if it drifts, the jobs only build from cold.

**Bigger runs.** Dispatch it with any of four inputs:

```bash
gh workflow run flake-hunt.yml -R jscott3201/rusty-bacnet --ref dev \
  -f python_rounds=100 -f stress_duration=2h
gh workflow run flake-hunt.yml -R jscott3201/rusty-bacnet --ref dev \
  -f stress_count=50 -f stress_group=links
```

- `python_rounds`: 1 to 300 (default 20).
- `stress_duration`: `<n>s`, `<n>m` or `<n>h`, up to 5 hours (default `20m`).
- `stress_count`: 1 to 1,000 iterations, which replaces the duration
  (default empty).
- `stress_group`: `requests`, `links`, `commands` or `rest` (default
  `tonight`, the one a scheduled run would take that day).

The settings job sizes the timeouts, up to GitHub's 6-hour limit: 20 minutes
plus 2 a round for the Python jobs, and for the stress jobs 40 minutes plus
the duration, or 30 plus 3 an iteration; never under 60. `--ref` picks the
branch. A long run holds two of the account's 5 macOS slots (see
[Native tests](#native-tests-macos-and-windows), "macOS capacity") for its
whole length, so PRs' native tests queue longer meanwhile.

**Where failures go.** When a hunt job fails, or times out in a run nobody
cancelled, **Hunt: report** gathers every job's records and opens the issue
**Nightly flake hunt: failures** with the `flake-hunt` label, which it
creates the first time. While that issue is open it comments on it instead:
the oldest open issue with the label, or else with that exact title. Reports
run one at a time, so two can't open two issues. Each report gives the run's
URL, the commit, the settings, each job's result, and the failing tests, each
with its job and the Python rounds or stress iterations it failed in. Close
the issue once its failures are fixed or filed; the next failure opens a new
one.

- Only the report job can write issues (`issues: write`); every other job only
  reads the repository.
- Test names come from test output, so they reach the issue only through the
  jobs' record files and inside a code block, never a shell command or a
  `${{ }}` expression in a script.
- The artifacts, `flake-hunt-<job>-<platform>`, hold each job's records, the
  output of each failing round and the stress log, for 14 days.
- On a PR the report always runs, as a dry run: it writes the report to the
  job summary, logs what it would create or comment on, and writes nothing.

## Fuzzing

[`.github/workflows/fuzz.yml`](../.github/workflows/fuzz.yml) fuzzes the
MS/TP and B/IP codecs (#1610), the MS/TP master core (#1640), the APDU,
application value, constructed value and service codecs, the restores
of the object crate's saved state (#2180), the NPDU decoder, the router
core's network-message payloads and its engine, the transport's
BACnet/SC messages and Ethernet LLC frames, and the frame decode of
`bacnet-ops-core` (#2851) with
[cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz), which drives libFuzzer.
No check here is required for merging: every job's name starts with `Fuzz:`,
so none can pass for `CI OK` or `Native OK`, and the release's
[CI gate](#ci-gate) reads only `ci.yml` and `native-tests.yml` runs.

**Targets.** Each fuzzed crate has a fuzz crate, `crates/<crate>/fuzz`,
outside the workspace, with its own `Cargo.lock`. Its `src/lib.rs` holds what
its targets share: for the MS/TP codec, an encoder and a frame check written
from the wire layout with bit-at-a-time CRCs (the CRC-32K included) and a COBS
of its own, without calling the codec, so a fault the codec's encode and
decode share can't cancel out; for both codecs, a check that encodes through
every sink; for the core, the harness that drives it and the checker that
judges it; for the encoding crate, the round-trip check its targets share.
That fuzz crate, `crates/bacnet-encoding/fuzz`, also covers the service
codecs of `bacnet-services`, which read their fields with the encoding
crate's tag and value readers. The object crate's fuzz crate,
`crates/bacnet-objects/fuzz`, shares its restore check with the crate's
own corruption test: both build `crates/bacnet-objects/tests/support/restore.rs`.
Its main targets run the file backends in their in-memory mode (the
`test-support` feature of `bacnet-objects`, not a stable API): the same
load, slot selection, decode, encode and save code, with the octets in
memory, so no input touches the file system (#2233). Each has a `*_file`
twin that restores the same input from real files, for the file system
calls themselves, and fails unless both come to the same outcome.
Its `log_journal_restore` target (#2921) is apart from those: it replays a
log journal from the input's octets with no backend, and holds the replay
to its own consistency (`src/journal.rs`). Its `sc_port_restore` target
(#2852) decodes a BACnet/SC port's stored certificates and settings from
the input's octets the same way (`src/sc_port.rs`).
The NPDU, router core and transport fuzz crates (#2851) each hold a
reference reading of their wire layouts, written without the crate's code,
and compare the decoders against it. The transport's builds the crate
without `sc-tls`, so none of the TLS stack, and takes the BACnet/SC message
codec and its receive-admission checks from `bacnet-sc-codec`
(`bacnet_sc_codec::admission`, hidden and not a stable API).
The ops-core fuzz crate, `crates/bacnet-ops-core/fuzz`, feeds the frame
decode that the CLI, the TUI, the MCP server and Python read captures and
pasted hex through (`bacnet_ops_core::decode`): the summary, the field tree
with its octet ranges, and the bare NPDU and APDU readers. The codecs under
it have targets of their own, so it holds the decode to its own
consistency instead of a reference reading. A frame of up to 65,535
octets, or a pasted NPDU or APDU of any length, can hold more than the
10,000 elements the tag walk reads, more than libFuzzer's length bound
lets one input hold, so a selector with all three of its repeat bits set
(one input in eight) makes the rest a prefix, a chunk repeated up to
10,500 times and a tail, up to 16,384 octets in all: room for 10,500
one-octet elements beside the longest prefix and tail an input holds. A
repeat's checks read far more octets than a plain input's, which is why
it is rare and short: at one input in two and up to 65,535 octets, a
two-minute run from the seeds made about a third fewer executions a
second (#2851).
The oracle of each target is in the doc comment at the top of its file (for
the object and ops-core crates' targets, of their `src/lib.rs`; for the
NPDU, router core and transport targets, of the module in `src/` that the
target calls).

| Target | Input | Oracle |
| --- | --- | --- |
| `mstp_decode` | any octets | `decode_frame_in_place` accepts exactly the inputs that start with a whole valid frame, standard or extended, by the harness's own check, with its length, fields and decoded data, and changes only an extended frame's data field; `decode_frame` agrees without changing anything, except that a good extended header stops it with `ExtendedFrame` whatever follows; a refusal names the first check that failed, in the codec's order; an accepted frame re-encodes to the same octets unless the encoder's stricter checks refuse it or the input was an extended frame in a lenient encoding, which re-encodes to the harness's strict one |
| `mstp_encode` | any frame: every type, source and data length, up to 639 octets for a standard type and 2,099 for a COBS-encoded one | the outcome worked out from the crate docs, header checks in the codec's order. Every sink (a slice through `encode_into` and through `FrameSink`, `Vec`, `BytesMut`, `heapless::Vec`) holds exactly the expected octets, or refuses with the expected error; a refused encode leaves each sink as it was, compared before and after; each result decodes back to the frame |
| `mstp_stream` | valid standard and extended frames, frames of the reserved COBS types, frames damaged past the header, raw noise and noise without `0x55`, pushed into 1 to 2,117 octets of storage in pieces of any size, with empty pushes, drains and resets | each push checked against a shadow of the decoder's buffer and of any skip in progress: refusals, `NeedMore`, `Invalid` (one noise run), `Malformed` (error, discard, destination, and whether it skips the frame by count) and `Frame` (with its decoded data), the buffered length and the phase; never wedged; at the end, frames in order and each once, and every guaranteed generated frame delivered at its offset |
| `bip_decode`, `bip6_decode` | any octets | no panic; an accepted datagram re-encodes to itself, unless its result code is one the annex doesn't define |
| `bip_encode`, `bip6_encode` | any `Bvll` or `Bvll6`, some within 8 octets of the 65,535-octet limit on either side | the octets the Annex J.2 or U.2 layout gives, built field by field; an undefined result code and a message too long for the Length field refused; sinks as for `mstp_encode`; each result decodes back to an equal message |
| `apdu_decode` | any octets | `decode_apdu` and `encode_apdu` round trip (see below), and an APDU that encodes decodes back to an equal one; the allocation-free `ApduHeader::decode` agrees with `decode_apdu` on every PDU type it reads (same fields and service octets where it accepts, accepting every unsegmented PDU of those types the owned decoder accepts); read as a count and a run of length-prefixed APDUs, the segmented Confirmed-Requests and ComplexACKs in the input reassemble to exactly their service octets in sequence order, or are refused for a gap |
| `value_decode` | any octets | the tag walk always moves forward and stays within the input; each application value in turn round trips through `encode_property_value`; the owned decoder, the borrowed view and `validate_application_value` agree on each application-tagged value (the view also reads a character set the owned decoder can't convert, and the validator holds a Signed to its shortest form); an opening tag's element ends within the input; a `BACnetTimeStamp` round trips |
| `tag_tree_decode` | any octets | `TagReader` yields items end to end from the input's start, each with the input's octets and a depth within `MAX_TAG_TREE_DEPTH`, and nothing after its first fault; `decode_tag_tree` accepts what the reader accepts and refuses with the reader's fault, unless it first reaches an element past `MAX_TAG_TREE_NODES`; an accepted tree covers the input and encodes back to it through the tag encoders; a refusal's `valid_up_to` prefix reads again and encodes back to itself |
| `constructed_decode` | a selector octet, then any octets | the constructed-value codec it picks (65 of them: recipients and destinations, schedules and calendars, event and fault parameters, log and audit records, network port tables and the rest of `bacnet_encoding::constructed`) round trips; the value-only readers, which have no encoder of their own, only decode, and the tolerant event notification decoder agrees with the strict one (the same request, or one without the message text the strict one refused) |
| `service_decode` | a selector octet, then service parameters | the service codec it picks round trips: every confirmed request at its own service choice (0 to 33), then the unconfirmed requests, the ACKs and the formal error productions; the forwarded event notification only decodes, and the borrowed ReadProperty-ACK agrees with the owned one |
| `log_restore`, `log_restore_file` | a selector octet (Trend Log, Trend Log Multiple or Event Log), then two snapshot slots, each present or not, and sealed or not: a sealed slot gets the length field and CRC-32 of what it holds, so mutations reach the payload decoders | through `MemoryLogStorage` (or `FileLogStorage` on disk for the `_file` twin), with no journal beside the slots: no panic; a recovered snapshot (`snapshot::log::recover`) names the object, encodes and decodes back equal; a recovery that fails fails `with_storage` too; a refused `with_storage` leaves what both slots held; a log built from a snapshot reports it `reopened()` and serves its Total_Record_Count |
| `audit_restore`, `audit_restore_file` | an Audit Log's two slots, laid out as for `log_restore`; the seeds hold schema versions 1, 2 and 3 | the same through `AuditLogObject::new` on that storage, which serves the snapshot's records, Total_Record_Count, Buffer_Size and Enable; a refused build leaves both slots as they were |
| `object_file_restore`, `object_file_restore_file` | a selector octet (Notification Forwarder, Notification Class, Tags, Color, Color Temperature, Access Rights, or the Timer's or Channel's write configuration), then the file | through each one-file backend: no panic; a loaded snapshot that saves loads back equal, and saving it again writes the same octets; one that doesn't save is refused by the object; a load that fails fails the object's build; a refused build leaves the file as it was |
| `log_journal_restore` | six octets of setup (the record numbers' cycle, the image a journal follows, which checksums to write over the journal's own, and a transaction to refuse), then a log journal (`snapshot::journal`, #2921) | no panic; a journal is refused outright only as another object's or version's; the consumed length a lenient replay reports is inside the input; each transaction handed out follows the one before and builds again to the octets it was read from; a journal built from them replays to the same transactions and count and ends clean; the highest transaction number reported is no further above the last replayed, the image's or a verified mark's than the journal's octets could hold transactions; no replay allocates (the crate's allocator counts); a journal cut at a torn tail replays the same and ends clean; the strict replay accepts exactly what the lenient replay took whole, under the image's own mark (one walk in the codec, so this checks where the two part, not the framing they share); a refused transaction ends the walk before it, as damage, and finishing before it is asked for comes to the same |
| `sc_port_restore` | one octet of setup (whether to write the file's CRC-32 over its last four octets), then a BACnet/SC port's stored state (`snapshot::sc_port`, #2852) | no panic; a file that decodes is within the format's size and its certificates within their cap, encodes again to the very octets it was read from (one spelling per snapshot, nothing unread), and is refused for any other object; a decode that succeeds allocates only the three certificates (the crate's allocator counts); what encodes decodes back equal |
| `npdu_decode` | any octets, up to 1,497 | `Npdu::decode` and `decode_inline` agree with each other and with the harness's own walk over the NPCI layout: every field and the payload's offset, or the first fault in field order, with what a reject needs for an over-long DLEN or SLEN; an accepted NPDU encodes back to the input but for the reserved control bits, at the length `encoded_len` gives, and decodes to an equal view; one octet less room is refused with nothing written; addresses fit a `Mac`; `RejectMessageToNetwork` reads exactly three octets and writes them back |
| `router_message_decode` | any octets, up to 1,497, as every network-message payload at once | each fixed-length view accepts exactly its length, with its fields at their offsets, and refuses any other with `DataError::Length`; a network list accepts an even length only and writes back the same octets, refusing a buffer one octet short without writing; a routing table reads as the harness's own walk of the count and entries, and with no Port Info writes back the input |
| `router_engine` | up to 8,192 octets: a router of one to four ports (networks, MACs, limits, options, the classes the host refuses), then up to 512 timed steps: frames of any octets on any port, sweeps, egress backlogs, new port limits, the router's own requests, startup, and sends refused at once or later; time may step back | every send goes to a port the router has, decodes, carries the priority it reports, fits the port's unicast or broadcast limit, goes to a MAC of 1 to 18 octets when unicast, and has a hop count left when it has a DNET; polling ends; the router's own request to a DADR over 18 octets is refused; after each step the table holds at most its size and the route cap, ascending, without network 0 or 0xFFFF, each port keeping its direct route; searches stay within their size; nothing is dropped undrained; only a sweep moves the next deadline, past the latest time seen |
| `sc_bvlc_decode` | any octets, up to 5,705 (the default maximum BVLC length: the 16-octet envelope, 4,192 octets of options and a 1,497-octet NPDU) | `decode_sc_message` agrees with the harness's own walk of the envelope (VMACs, both option lists, payload); an accepted message encodes back to the input, two octets shorter for each option whose data flag carries no data, and decodes to an equal message; the octet scan for the first Must-Understand destination option finds the option the decoded message has first; `decode_sc_bvlc_result` reads a Result as the harness does; each receive-admission check (Connect, the control messages, Advertisement and its solicitation, Address-Resolution and its ACK's URI list, Proprietary, a missing NPDU) gives the error a table of each function's shape gives, in their documented order, and a Must-Understand refusal finds its marker in the octets; a connecting `ScConnection` takes a Connect-Accept exactly when it carries the request's message ID and the Connect check passes it, and a connected one hands up an NPDU, and changes state, only as its docs say |
| `ethernet_llc_decode` | any octets, up to 1,514 | `decode_ethernet_frame` takes exactly the frames the harness's own reading of Clause 7 takes (length field 3 to 1,500 and covered, BACnet's access points, the UI control); a taken frame encodes back to the same octets up to its length, padded with zeros to 60, and decodes back; `check_llc_control` agrees with it and with the harness (length covered too); the receive loop's decision (`classify_frame`) answers an XID or TEST command from a station only when that check gives its control, and a TEST echoes only its information field, without the padding (#2851); the responses swap the addresses and set the response bit; any NPDU of up to 1,497 octets encodes and decodes back |
| `ops_decode` | a selector octet (B/IP, B/IPv6, BACnet/SC or MS/TP, by its value modulo 4), then up to 5,705 octets (the default maximum BVLC length, which covers the longest extended MS/TP frame too), read as a frame of that link and on their own as an NPDU and an APDU; that bound leaves out longer B/IP frames and pasted NPDUs and APDUs, which can hold more elements than the tag walk reads, so with all three of the selector's repeat bits (`0x1C`) set the rest is a prefix, a chunk and its count, and a tail, which stand for up to 16,384 octets | no panic in the frame summary, the field tree or the bare NPDU and APDU readers, which reach the named service decoders and the tag walk; every field's range runs forwards inside its input and its parent field's; the NPDU the link finds lies inside the frame; the summary's parse error is set exactly when the link reports the frame malformed or the NPDU layer refuses its NPDU (for a bare NPDU, exactly when the NPDU layer refuses it); the tree's link header names the summary's link message |
| `mstp_core` | one `MasterCore`, its address, Max_Master, Max_Info_Frames, timers, extended frames and storage from the input, then up to 2,048 steps with injected time: octets, receive errors and silences; whole frames of every type for it, another station or broadcast, on the line or from a host assembler, some damaged or cut off part way; deadlines on time or late; the adapter's starts (some refused or deferred), completions with or without echo, and aborts; queued NPDUs, oversize ones included; request decisions; calls stamped in the past | after every step, by a checker that reads only the line and the adapter's side, never the core's state: no panic; data, Tokens and polls only while the station holds the token, as the frames on the line show it, or as a token retry, a successor search or token generation when Clause 9.5.6 allows them, and otherwise only answers to what was asked, once and in time; at most Max_Info_Frames data frames per token use; poll sweeps one address at a time within Max_Master; T_turnaround before every frame; owed answers sent on a quiet line in time; Tokens to NS and a use's first poll to PS + 1 or TS + 1; queues and delivery slots within their sizes; the adapter contract on every action (one frame at a time, starts only for polled frames, completion only after a start, echo ignored, payloads in the action buffers); deliveries matching frames heard; a call stamped earlier than the last doing what it would at the last |

The encoding crate's round trip: when a decoder accepts its input, ending
within it, and the encoder takes the value, the encoding decodes whole to
the same value (compared by its `Debug` text, so a NaN matches itself), and
encodes again to the same octets. An encoder may refuse what its decoder
accepts, which ends the check. libFuzzer stands in for the rest of what a
decoder of untrusted input owes: a panic, an allocation past its limit
(2,048 megabytes by default) or a stack overflow fails the target.
`service_decode` and `constructed_decode` take inputs of up to 16,384
octets (`flags/<target>` in the fuzz crate, below), so a list can reach
the caps its decoders place on it. The codec tables are indexed by a
seed's first octet: append a new codec to the end of its table, since one
inserted before the end points every later seed at another codec. A test
pins each table's length and the confirmed services' places.

A generated frame in `mstp_stream` is guaranteed when it fits the storage, no
reset falls inside it, and no `0x55` lies between it and the anchor: the end
of the last frame delivered before it, or dropped and skipped by count before
it, the last reset, or the stream's start. From there the decoder starts
fresh and nothing can start a candidate before the frame. Noise with a `0x55`
may hold a header that passes its checks and runs into the next frame, which
the decoder then has to deliver, or drop and skip, whole. A frame dropped
after a good header (too long for the storage, a reserved COBS type, or data
that fails its check) hides nothing: the decoder skips exactly the octets its
header declares (#1609).

`mstp_core`'s checker rebuilds the line with a stream decoder of its own and
follows the token through the master state machine at the level the line
shows: free, held, or passed and watched for its successor's use, with NS
and PS as far as the line shows them. It shares only the codec with the
core, to build and decode frames; the driver reads the core's `snapshot()`,
`counters()` and `next_deadline()` only to confirm that a refused call or
echo changed nothing, to schedule deadlines, and for traces
(`MSTP_CORE_FUZZ_TRACE`). Where the
line can't tell what the core did (a late deadline it didn't service, a
frame its decoder may or may not count as invalid, a waiting frame it
dropped silently on the way back to IDLE), the checker allows each choice the
core could have made, so it can miss a fault there but never fails a correct
core. A fault planted in the core, taking up a Token addressed to another
station, failed the target within two seconds from an empty corpus; one more
data frame per token use than allowed failed it within ten, and Reply
Postponed handled as an abandoned request within five.

**When.** On a PR to `dev` or `main` that changes
`crates/bacnet-mstp-codec/**`, `crates/bacnet-bip-codec/**`,
`crates/bacnet-mstp-core/**` (fuzz crates included),
`crates/bacnet-time/**`, `crates/bacnet-npdu/**`,
`crates/bacnet-router-core/**`,
`crates/bacnet-encoding/**`, `crates/bacnet-services/**`,
`crates/bacnet-types/**`, `crates/bacnet-sc-codec/**`,
the ops-core decode and what its tree formats values with (its fuzz
crate, `src/*.rs`, `src/decode/**`, `src/format/**` and its `Cargo.toml`;
the value grammar and write commands wait for the scheduled run), the transport's
BACnet/SC and Ethernet code (its fuzz crate, `src/sc_frame.rs`,
`src/sc/connection.rs`, `src/sc/source_admission.rs`, `src/sc_limits.rs`,
`src/ethernet/**`, and its `Cargo.toml`, which holds the features the fuzz
crate builds with), the object crate's persistence code (its fuzz
crate, `tests/support/restore*.rs`, `src/**/*persistence*.rs`,
`src/log_persistence/**`, `src/audit/persistence/**`, the log journal in
`src/snapshot/journal.rs` and `src/snapshot/journal/**`, the BACnet/SC
port's stored state in `src/snapshot/sc_port.rs`, the durable file
plumbing in `src/durable.rs` and `src/durable/**`, and its `Cargo.toml`,
which holds the `test-support` feature), the workflow,
`.github/ci-pins.env`, `scripts/ci/fuzz.sh` or
`scripts/ci/install-tools.sh`, each target runs for 60 seconds. Other
changes to the object and transport crates wait for the scheduled run. Twice a
week (Sundays and Wednesdays at 03:41 UTC, on `dev`) and by hand, each runs
for 10 minutes. A newer push to the PR cancels its older run; scheduled and
manual runs are never cancelled.

**Jobs.** Everything goes through
[`scripts/ci/fuzz.sh`](../scripts/ci/fuzz.sh), on the nightly in
`RUST_FUZZ_NIGHTLY` (cargo-fuzz needs nightly-only flags), with cargo-fuzz at
`CARGO_FUZZ_VERSION` from its release archive, checked against its SHA-256
(see [Tool pins](#tool-pins)). A prebuilt binary takes about a second to
fetch, so there is nothing to cache. The script passes cargo-fuzz `--target`
with the nightly's host triple: cargo-fuzz otherwise builds for the triple it
was built for itself, which for that archive is musl, where AddressSanitizer
can't work.

- **Fuzz: check and build** lists the targets from the fuzz crates'
  `[[bin]]` entries, checks each fuzz crate's lockfile
  (`cargo fetch --locked`), rustfmt and clippy with warnings denied, runs
  its tests (for `mstp_core`, the checker's own and a replay of the inputs
  saved in `crates/bacnet-mstp-core/fuzz/regressions/mstp_core/`; for the
  encoding, object, NPDU, router core, transport and ops-core crates'
  targets, a replay of their seeds), and
  builds every target.
- **Fuzz: `<target>`**, one job per target from that list, so a new
  `[[bin]]` runs without a workflow change, builds its target and runs it.
  cargo-fuzz's defaults apply: optimized, with debug assertions, overflow
  checks and AddressSanitizer. The object crate's restore targets are the
  exception (#2233): `fuzz.sh` names them and builds, runs and minimizes
  them with no sanitizer (`-s none`); any other target keeps it. They check
  for a panic and a broken round trip, which need no sanitizer, and the
  workspace crates they link (bacnet-objects, bacnet-types, bacnet-encoding,
  bacnet-npdu) build no unsafe code there: bacnet-types allows it only in a
  module built for Windows alone (#3078), and the others forbid it. AddressSanitizer would only add checks
  for memory errors in the unsafe code of their other dependencies (std,
  bytes, smallvec, tracing, once_cell, libc and libfuzzer-sys), which are
  fuzzed upstream. They run about 2.7 times faster without it, and the
  harness's own allocator keeps libFuzzer's 2,048 MB limit on one
  allocation. An input that runs for 10 seconds counts as a hang. On a
  scheduled or manual run on `dev` it then minimizes the corpus
  (`fuzz.sh cmin`) and saves it.
- **Fuzz: advisories**, on scheduled and manual runs only, checks each fuzz
  crate's lockfile against the RustSec advisories with Cargo Deny (at
  `CARGO_DENY_VERSION`). It is a job of its own, so an advisory doesn't hold
  up the fuzzing.

**Corpora.** Each job restores the newest corpus its target has, saved as
the artifact `fuzz-corpus-<target>` by a scheduled or manual run on this
repository's `dev` (failed runs included: the failing input isn't in the
corpus), and minimized before it is saved, so it doesn't grow from run to
run. A PR run replays it before fuzzing, so an input that once found new code
paths runs again on every change. An artifact lasts 90 days and doesn't count
toward GitHub's 10 GB cache limit. The corpora were cache entries until the
Rust caches filled that limit and evicted them between two scheduled runs,
in December 2026. A target with no corpus to restore starts from its seeds,
and its job says so in a warning: expected of a new target, and otherwise a
sign that the corpora are being lost again. No corpus is checked
in, only seeds: `crates/<crate>/fuzz/seeds/<target>/`, where a fuzz crate
has them, holds short raw-octet inputs (for `service_decode` and
`constructed_decode`, a codec's selector octet, then its input). A seed
named by a 40-digit hexadecimal hash was harvested once from the octets of
a unit test and is kept as found. Every other seed is generated:
`src/seeds.rs` and `src/seeds/` in the fuzz crate build each one, mostly by
encoding a value through the codec it seeds, and `cargo test` checks that
the files match what they build, that each service and constructed seed
decodes, and that every codec in both tables has a seed.
`SEEDS_WRITE=1 cargo +nightly-2026-08-15 test` in the fuzz crate writes them
again after a change. The object crate's seeds in
`crates/bacnet-objects/fuzz/seeds/<target>/` are real saved files: each
format's sample, written through its backend by `src/seeds.rs` and laid out
as its target's input (for the two-slot formats also unsealed, in both
slots at one generation, and for the Audit Log as schema versions 1 and 2),
and `cargo test` checks that each one restores. A `*_file` twin's seeds
are the same files as its in-memory target's. The `log_journal_restore`
seeds are journals built with the codec by `src/journal/seeds.rs`: sound
ones, one for each way a journal ends or is damaged, and one whose record
holds a forged transaction behind a damaged header. The `sc_port_restore`
seeds are files built with the codec by `src/sc_port.rs`: sound ones in
each slot layout, and one for each way a file is refused. `fuzz.sh run` passes the
seeds directory after the corpus, so libFuzzer reads the seeds on every run
and writes new inputs only to the corpus; `cmin` minimizes the corpus alone. `cargo test` replays
every seed file through its target's check, so a minimized failing input
saved there, under a name that says what it found, stays a regression
test.

A fuzz crate's `flags/<target>`, when there is one, holds libFuzzer flags
for that target, one per line; `fuzz.sh run` passes them before any given
on its command line, which win.

**Lockfiles.** Each fuzz crate's `Cargo.lock` is committed, and every build
checks it first, so the fuzz builds use the dependencies it names. It also
records what the root `Cargo.toml` sets for the crate it fuzzes: its version
and the workspace's requirements for its dependencies. A version bump or a
moved requirement leaves the lockfile stale, so `ci.yml`'s required Lint job
checks every lockfile too (`bash scripts/ci/fuzz.sh lock --check`, any
toolchain). `bash scripts/ci/fuzz.sh lock` brings them up to date: cargo
re-resolves only the entries the manifests no longer allow and keeps every
other dependency where it was. Run it with the release's version bump (step 1
of [the release](#trigger-and-dry-run)) and in any PR that changes a
workspace dependency of a fuzzed crate, and commit the lockfiles. When such a
change moves a dependency the fuzz crate also names itself (`bytes`,
`heapless`) to a new major version, update the fuzz crate's `Cargo.toml` to
match, or the sinks won't build.

Cargo Deny's gate doesn't cover the fuzz crates: they are unpublished CI
tools whose binaries never ship. **Fuzz: advisories** checks their
advisories; their bans and sources pass too
(`cargo deny --manifest-path crates/<crate>/fuzz/Cargo.toml check`), and
their licenses fail only because libFuzzer's `NCSA` (in `libfuzzer-sys`)
isn't on the allow list and the fuzz crates name no license.

**Running locally.** Install the pinned nightly and cargo-fuzz, then use the
script as CI does. It works on macOS (Apple Silicon) as on Linux.

```bash
rustup toolchain install nightly-2026-08-15 --profile minimal --component rustfmt,clippy  # RUST_FUZZ_NIGHTLY
cargo install cargo-fuzz --version 0.13.2 --locked    # CARGO_FUZZ_VERSION
bash scripts/ci/fuzz.sh list                          # the targets
bash scripts/ci/fuzz.sh check                         # lockfiles, rustfmt, clippy, tests
bash scripts/ci/fuzz.sh build                         # every target
bash scripts/ci/fuzz.sh run mstp_stream 60            # one target for 60 seconds
bash scripts/ci/fuzz.sh run mstp_core 600             # the master core for 10 minutes
bash scripts/ci/fuzz.sh run service_decode 60         # the service codecs, from their seeds
bash scripts/ci/fuzz.sh run log_restore 60            # the log snapshot restores, in memory
bash scripts/ci/fuzz.sh run audit_restore 60          # the Audit Log snapshot restores, in memory
bash scripts/ci/fuzz.sh run object_file_restore 60    # the one-file formats' restores, in memory
bash scripts/ci/fuzz.sh run log_restore_file 60       # the log snapshot restores from files
bash scripts/ci/fuzz.sh run log_journal_restore 60    # the log journal's replay
bash scripts/ci/fuzz.sh run sc_port_restore 60        # a BACnet/SC port's stored certificates
bash scripts/ci/fuzz.sh run router_engine 120         # the router engine, from its seeds
bash scripts/ci/fuzz.sh run sc_bvlc_decode 60         # BACnet/SC messages and their admission checks
bash scripts/ci/fuzz.sh run ops_decode 60             # the ops-core frame decode, summary and tree
FUZZ_WORK=/tmp/fuzz bash scripts/ci/fuzz.sh run bip_encode 600 -max_len=16384
```

Arguments after the seconds go to libFuzzer. Without `FUZZ_WORK`, the corpus
and anything a run finds stay in the fuzz crate's `corpus/<target>` and
`artifacts/<target>`, which git ignores. A run prints its speed at the end
(`stat::average_exec_per_sec`, inputs a second) with `stat::peak_rss_mb`,
its peak memory in megabytes. The object crate's `*_file` targets go
through the file system, with a synchronized save whenever an input
restores, so they run at a few thousand inputs a second at most; they keep
their files in a directory of their own under the system's temporary one
(`TMPDIR`). Its in-memory targets ran 4 to 14 times as fast in local runs. On macOS
every target that links `bacnet-objects` keeps all of its instrumented
code, reachable or not (the coverage tables hold it live, so the linker
strips none of it), and libFuzzer scans those 220,000 or so counters after
every input: there even a target that does nothing tops out near 20,000
inputs a second.

**Triage.** When a target fails, its job uploads the artifact
`fuzz-<target>` for 30 days (a re-run of the job replaces it): what
libFuzzer saved (`crash-*` or `timeout-*`,
which the job minimizes into `minimized-from-*`, or `oom-*` or `leak-*`,
which it doesn't) and the run's log, whose panic message names the check that
failed. To reproduce it:

```bash
gh run download <run id> -R jscott3201/rusty-bacnet -n fuzz-mstp_stream -D /tmp/fuzz-mstp_stream
bash scripts/ci/fuzz.sh build mstp_stream
cd crates/bacnet-mstp-codec
host=$(rustc +nightly-2026-08-15 -vV | sed -n 's/^host: //p')    # as fuzz.sh does
cargo +nightly-2026-08-15 fuzz fmt --target "$host" mstp_stream /tmp/fuzz-mstp_stream/minimized-from-<hash>  # the input as a Rust value
cargo +nightly-2026-08-15 fuzz run --target "$host" mstp_stream /tmp/fuzz-mstp_stream/minimized-from-<hash>  # replay it
```

`fuzz fmt` prints a structure-aware target's input (frames, noise, pushes) as
the target decoded it. Decide whether the crate or the oracle is wrong; the
oracle's reasoning is in the target's doc comment (for `mstp_core`, in its
`src/checker.rs`, and the panic names the step, the time and what the checker
believed about the token). Turn a bug into a regression test in the fuzzed
crate's own `tests/`, fix it, and check that the replay passes. A fault in
`mstp_core`'s checker instead gets its minimized input saved in the fuzz
crate's `regressions/mstp_core/`, which the crate's tests replay. `bash
scripts/ci/fuzz.sh tmin <target> <input>` minimizes an input further.

## CodeQL

[`.github/workflows/codeql.yml`](../.github/workflows/codeql.yml) runs
GitHub's CodeQL code scanning (#2166) over the workflows, the
JavaScript/TypeScript, the Python and the Rust, each with build mode `none`
(nothing is compiled) and the default query suite. It replaced the
repository's default setup, which also scanned test code, where nearly all
of its alerts were: fixture passwords and `assert!` messages. GitHub rejects
an advanced workflow's uploads while default setup is enabled, so default
setup stays off in the repository's settings.

No check here is required for merging: every job's name starts with
`CodeQL:`, so none can pass for `CI OK` or `Native OK`, and the release's
[CI gate](#ci-gate) reads only `ci.yml` and `native-tests.yml` runs.

**When.** Every PR to `dev` or `main`, every push to `dev` and `main`,
weekly on `dev` (Tuesday 05:23 UTC) and by hand. A newer push to a PR cancels
its older run. On a PR, GitHub compares the PR's alerts with its base
branch's and reports the new ones in the `CodeQL` check.

**Scope.** [`.github/codeql/codeql-config.yml`](../.github/codeql/codeql-config.yml)
keeps the code that ships in scope: each crate's `src/` (its test modules
aside), the firmware images, the website's source and build scripts, the
repository scripts and the workflows. Its `paths-ignore` leaves out:

- test code: every `tests/` directory (the crates' integration tests, the
  test module directories under `src/`, the Python suite and the website's
  tests), in-crate test files (`tests.rs`, `*_tests.rs`, `test_*.rs`,
  `*_test_*.rs`), `bacnet-ops`'s decode fixtures, and the scripts' own tests;
- code that never ships: `benchmarks/`, every `examples/` directory, the fuzz
  crates, `bacnet-integration-tests`, `bacnet-mstp-sim`, `bacnet-test-pki` and
  `bacnet-test-support`, and the website's test server and TUI screenshot lab.

With build mode `none`, `paths-ignore` decides which files CodeQL extracts at
all. It can't see `#[cfg(test)]`, so a test module written inline in a library
file (`#[cfg(test)] mod tests { ... }`) is still scanned. Put new tests in a
file the patterns match, such as `foo_tests.rs`, or dismiss what CodeQL finds
in an inline one. Check a pattern change against `git ls-files` before
merging it: a pattern that matched shipped code would silently stop scanning
it.

**Alerts.** Fix a real finding in code. Dismiss a false positive in the
repository's Security tab with the reason and a one-line comment saying why
(for example, which value the query took for a secret).

## Local checks

Use the Rust release that `rust-toolchain.toml` pins, which rustup selects in
the checkout. The [native tests](#native-tests-macos-and-windows) run the
macOS tests, clippy and rustdoc on every PR, so a local macOS run is
optional: a quicker check before pushing changes that can affect macOS
(transports, sockets, TLS, platform `cfg`, build scripts, dependencies). It
isn't merge evidence.

```bash
bash scripts/ci/local-macos.sh          # lint, clippy, rustdoc, macOS tests
bash scripts/ci/local-macos.sh --quick  # lint, clippy and rustdoc only
```

`serial-gpio` and `ethernet` are Linux-only features, so macOS uses every
other optional feature, `serial` included (#958): the serial port crates build
on all three systems, and its pseudo-terminal tests run on macOS too. The
native-tests workflow reads the same list from the script. That includes
per-crate features such as `bacnet-endpoint/sc-tls` and `bacnet-cli/{sc-tls,pcap,serial,mcp}`, which nothing else in
the workspace turns on, so a transport-only list never built them (#906). CI's
`LINUX_FEATURES` is the same list plus `bacnet-transport/{serial-gpio,ethernet}`
and `bacnet-integration-tests/ethernet`.

The script also runs the PyO3 crate's Rust tests. pyo3 links the libpython of
`PYO3_PYTHON` if it's set, else of the active venv, else of the first `python`
or `python3` on `PATH`. The Homebrew and python.org framework builds both ship
the shared library.

Clippy and rustdoc deny warnings (#902). Every public item must be documented:
`missing_docs` is `deny`, and only the unpublished `bacnet-benchmarks` opts out.
Clippy runs seven ways:

- the workspace with every feature;
- the PyO3 crate on its own;
- `bacnet-cli` with no default features (without the TUI), on Linux, macOS and Windows;
- the `no_std` crates (`bacnet-time`, `bacnet-npdu`, `bacnet-mstp-codec`,
  `bacnet-mstp-core`, `bacnet-bip-codec`, `bacnet-bip-core`,
  `bacnet-router-core`, `bacnet-sc-codec`, and `bacnet-types`,
  `bacnet-encoding` and `bacnet-services` with `alloc` in place of their
  default `std`, and with neither, and `bacnet-objects` with `alloc`,
  except on `thumbv6m-none-eabi`) on
  bare-metal targets, once per feature set
  (`scripts/ci/check-no-std.sh`). A host build always has `std` and an
  allocator, so only a target without them shows that a crate needs neither.
  CI's Portable crates and firmware job passes `NO_STD_TARGETS`: `thumbv6m-none-eabi`,
  `thumbv7em-none-eabihf` and `riscv32imac-unknown-none-elf`. On
  `thumbv6m-none-eabi`, the builds that use `bytes` bring in
  `firmware/nostd-harness` for `portable-atomic`'s backend (see
  [`no_std` checks](#no_std-checks)). It also reads each build's `cargo tree`
  and fails if any package in it has a `std` feature on, or is `tracing`,
  `tokio` or `socket2`: a dependency whose std leaks in through feature
  unification is caught even where it would still compile;
- the same crates and feature sets on `wasm32-unknown-unknown`, and the
  `std` builds of `bacnet-time`, `bacnet-types`, `bacnet-encoding`,
  `bacnet-services`, `bacnet-objects` and `bacnet-device-core` there,
  `bacnet-ops-core`, which has no build without `std`, and
  `bacnet-mstp-sim` (`scripts/ci/check-wasm.sh`; CI passes
  `WASM_TARGETS`). It fails a build whose graph chooses a `getrandom`
  backend, a JavaScript host or an atomics backend, which only the program
  that links the crates may choose, and names the crates that don't build
  there yet (see [`no_std` checks](#no_std-checks));
- `bacnet-types`, `bacnet-encoding` and `bacnet-services` with `alloc` in
  place of `std`, and with neither, and `bacnet-objects` with `alloc`, with
  `--all-targets`, on the host, so the
  tests the Test job runs without `std` are linted too;
- each published crate alone with default features, plus the `no_std` builds
  of `bacnet-types`, `bacnet-encoding`, `bacnet-services` and
  `bacnet-objects` (`scripts/ci/check-default-features.sh`). This also runs rustdoc, which is
  how docs.rs builds, a rustdoc-only run of `bacnet-cli` without the TUI,
  and rustdoc-only runs of `bacnet-mstp-core` with `alloc`, of
  `bacnet-mstp-codec` and `bacnet-bip-codec` with `alloc` alone and
  `heapless` alone (#1681), and of `bacnet-router-core` with `bip` alone
  and `mstp` alone (#1679).

The last catches code that compiles only when another crate's feature unifies
in. With no arguments it checks the host; given target triples, it checks
those, side by side in one cargo run per crate. CI's Clippy (each published crate) job passes
`DEFAULT_FEATURES_TARGETS`: Linux, `x86_64-pc-windows-msvc` and
`aarch64-apple-darwin`, whose platform `cfg`s compile different code (#981).
Neither clippy nor rustdoc links, and no C code builds with default features,
so another target needs only `rustup target add`, not cargo-xwin or zig.

Rustdoc's every-feature run and the PyO3 crate's run pass
`--document-private-items` (#1164), so a broken intra-doc link in the docs of
a private or `pub(crate)` item fails the gate too. The flag still reports a
public item whose docs link to a private item
(`rustdoc::private_intra_doc_links` fires with or without it), so the
every-feature run replaces the public-only run rather than adding a second
one. Every module of the PyO3 crate is private, so without the flag rustdoc
would check none of its docs. The per-crate default-features run and the
feature-off rustdoc runs of `check-default-features.sh` (the `no_std` crates
with `alloc`, the MS/TP and B/IP crates with one storage feature, the
router core with one glue feature, `bacnet-cli` without `tui`) pass the flag too (#1192), so private items
that exist only in one feature configuration are covered; the run takes about
2 s longer on the host.

The individual gates are also runnable anywhere. `FEATURES` is
`LINUX_FEATURES` from `ci.yml`, without the serial-gpio and ethernet entries on macOS:

```bash
FEATURES=$(sed -n 's/^  LINUX_FEATURES: //p' .github/workflows/ci.yml)
cargo fmt --all --check
cargo clippy --workspace --exclude rusty-bacnet --all-targets --locked --features "$FEATURES" -- -D warnings
cargo clippy -p rusty-bacnet --all-targets --locked -- -D warnings
cargo clippy -p bacnet-cli --no-default-features --all-targets --locked -- -D warnings
bash scripts/ci/check-default-features.sh   # the host; or pass target triples, as CI does
cargo clippy -p bacnet-types -p bacnet-encoding -p bacnet-services -p bacnet-objects -p bacnet-device-core --no-default-features --features alloc,bacnet-objects/event-reporting,bacnet-objects/durable-writes,bacnet-objects/zone-writes,bacnet-device-core/structured-writes,bacnet-device-core/cov-multiple,bacnet-device-core/event-reporting,bacnet-device-core/event-enrollment,bacnet-device-core/zone-writes --all-targets --locked -- -D warnings
cargo clippy -p bacnet-types -p bacnet-encoding -p bacnet-services --no-default-features --all-targets --locked -- -D warnings
bash scripts/ci/check-no-std.sh             # needs the bare-metal targets (rustup target add)
bash scripts/ci/check-wasm.sh               # needs wasm32-unknown-unknown (rustup target add)
bash scripts/ci/test-wasm.sh                # needs wasm32-wasip1, Node 24 and cargo-nextest
bash scripts/ci/check-firmware-link.sh      # likewise; see "Firmware link test"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --exclude rusty-bacnet --no-deps --locked --document-private-items --features "$FEATURES"
RUSTDOCFLAGS="-D warnings" cargo doc -p rusty-bacnet --no-deps --locked --document-private-items
cargo nextest run -p bacnet-cli --locked   # the CLI's feature-off tests
cargo nextest run -p bacnet-cli --no-default-features --locked   # without the TUI
cargo nextest run -p bacnet-types -p bacnet-encoding -p bacnet-services -p bacnet-objects -p bacnet-device-core --no-default-features --features alloc,bacnet-objects/event-reporting,bacnet-objects/durable-writes,bacnet-objects/zone-writes,bacnet-device-core/structured-writes,bacnet-device-core/cov-multiple,bacnet-device-core/event-reporting,bacnet-device-core/event-enrollment,bacnet-device-core/zone-writes --locked   # no_std code, alloc
cargo nextest run -p bacnet-objects -p bacnet-device-core -p firmware-link --no-default-features --features alloc,firmware-link/reporting,firmware-link/points --locked   # no_std code, capability features and structured-writes off
cargo nextest run -p firmware-link --no-default-features --features alloc,firmware-link/enrollment --locked   # the enrollment image's scenario, as it builds (#2319)
cargo test --doc -p bacnet-types -p bacnet-encoding -p bacnet-services -p bacnet-objects -p bacnet-device-core --no-default-features --features alloc,bacnet-objects/event-reporting,bacnet-objects/durable-writes,bacnet-objects/zone-writes,bacnet-device-core/structured-writes,bacnet-device-core/cov-multiple,bacnet-device-core/event-reporting,bacnet-device-core/event-enrollment,bacnet-device-core/zone-writes --locked
cargo nextest run -p bacnet-types -p bacnet-encoding -p bacnet-services --no-default-features --locked   # no_std code, no allocator
cargo test --doc -p bacnet-types -p bacnet-encoding -p bacnet-services --no-default-features --locked
cargo nextest run -p rusty-bacnet --locked # the PyO3 crate's Rust tests
bash scripts/ci/check-file-size.sh
python3 scripts/ci/check-test-modules.py    # every integration test file is in its binary
bash scripts/ci/test-check-no-secrets.sh && bash scripts/ci/check-no-secrets.sh
bash scripts/ci/test-plan-skip.sh          # the merge-run skip (#1466)
bash scripts/ci/test-prune-caches.sh       # the cache pruning (#1471), against a stub gh
cargo machete                              # unused dependencies; see "Unused dependencies"
python3 scripts/ci/test-check-msrv.py
python3 scripts/ci/test-firmware-size.py
python3 scripts/ci/test-run-python-tests.py
python3 scripts/ci/test-flake-hunt.py
python3 scripts/ci/check-named-codes.py     # the named_codes! copies match
python3 scripts/ci/check-lock-poison.py --self-test && python3 scripts/ci/check-lock-poison.py   # std locks taken poisoned or not
python3 -m unittest discover -s scripts/release
python3 -m unittest discover -s scripts -p 'test_changelog.py'
python3 -m unittest discover -s scripts -p 'test_xd_strip.py'
bash scripts/ci/test-native-test-group.sh   # the native tests' two groups cover the workspace
python3 scripts/changelog.py check
bash scripts/ci/fuzz.sh lock --check        # the fuzz crates' lockfiles; see "Fuzzing"
cargo metadata --manifest-path benchmarks/counts/Cargo.toml --locked --format-version 1 > /dev/null   # the counts harness's lockfile; refresh with: cargo update --manifest-path benchmarks/counts/Cargo.toml --workspace
actionlint .github/workflows/*.yml          # after editing a workflow
```

`changelog.py check` validates the [changelog fragments](../changelog.d/README.md)
and fails if `CHANGELOG.md`'s `[Unreleased]` section lists entries itself, so a
PR that edits it directly fails the lint job.

The no-secret scanner reports stable opaque path IDs and line numbers, never
paths or matching text, because filenames can contain credentials too. Compare
a suspected path locally with `printf '%s' "$path" | git hash-object --stdin`.
Run the file-size gate in its default strict mode, without `CHECK_FILE_SIZE_WARN=1`.

`bacnet-bip-codec` (`src/function.rs`), `bacnet-mstp-codec` (`src/frame.rs`)
and `bacnet-npdu` (`src/codes.rs`) each keep a private copy of
the `named_codes!` macro, which builds their open wire-code types
(`BvlcFunction`, `FrameType`, `NetworkMessageType` and the rest): none of them
depends on another for it (#1684). `check-named-codes.py` compares each
`macro_rules!` definition, from that line to the closing brace, with the
first, and fails with a diff when one differs, so a change to one is made to
all three. The doc comments above them may differ.

Non-test code never panics on a poisoned std `Mutex`, `RwLock` or `Condvar`
(#2559). By default it takes the lock through the extension traits in
`bacnet_types::sync` (`locked()`, `read_locked()`, `write_locked()`,
`wait_locked()`), so one panicking task doesn't make every later user of the
lock panic. Where a half-done update must not be used, it fails closed
instead and says why on the site: `// lock-poison: fail-closed (<why>)`. A
wanted panic would be marked `// lock-poison: allow (<why>)`.
`check-lock-poison.py` fails on an unwrapped lock, `get_mut()` or Condvar
wait, hand-written `PoisonError::into_inner` or `TryLockError::Poisoned`
outside that module (`try_locked()` is the poison-tolerant `try_lock`), and
a lock result looked at (`.ok()`, `.map_err(..)`, `?`, `if let Ok`, `match`
and the like) without the fail-closed marker; it lists each marked site
with its reason. It reads every tracked `.rs` file the workspace builds or ships as a
sample: the crates with their examples and build scripts, the benchmark
tools, `examples/`, `firmware/` and `website/examples/`. Tests, benches, fuzz
targets and the archived `benchmarks/results/` are left out, and so is test
code inside a source file, which may unwrap.

`scripts/ci/check-msrv.sh --linux-native` needs a native Linux GNU host with
the MSRV toolchain (`RUST_MSRV`) installed, Python 3, a C toolchain, `pkg-config`, `libpcap-dev`,
`cmake`, `perl`, `file` and `ldd`. It never installs tools or skips features.
CI runs it on PRs to `main`; on a Mac, rely on that job.

### Coverage

CI doesn't measure coverage. To find untested code in a crate, run
[cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) over its nextest
suite (`cargo install cargo-llvm-cov`, plus `rustup component add
llvm-tools`). Its instrumented build goes to `target/llvm-cov-target`, beside
the normal one:

```bash
cargo llvm-cov nextest -p bacnet-objects --summary-only        # per-file table
cargo llvm-cov report -p bacnet-objects --show-missing-lines   # the lines no test ran, from the last run
cargo llvm-cov nextest -p bacnet-objects -p bacnet-server --summary-only   # count the server's tests too
cargo llvm-cov clean --workspace                               # drop the instrumented build
```

A `const` item is evaluated at build time, so the `const fn` that fills it is
never called at run time and reports as uncovered, however many tests read
the item. The row tables of both trend objects (`trend/metadata.rs`,
`trend/multiple_metadata.rs`), of the File and Device objects
(`file/metadata.rs`, `device/metadata.rs`), the logs' BUFFER_READY rows
(`log_reporting.rs`) and the CreateObject table (`creation.rs`) are built
this way. A test beside each calls its builder at run time, with the
argument behind `core::hint::black_box` so the call can't be folded, and
checks the result against the `const` table (#2183). Nothing is excluded
from the report. A new `const fn` table gets the same kind of test, so
per-file numbers stay trustworthy.

## Merge evidence

Before merging a PR:

- `CI OK` and `Native OK`, the two required checks, are green on the PR for
  the exact head SHA being merged;
- `Docs validation` is green on that SHA too when the PR starts
  `docs-pages.yml` (its paths are under [Pipeline](#pipeline)): it isn't one of
  the two required checks, so GitHub doesn't hold the merge for it;
- existing review and merge-authorization rules are met.

A `local-macos.sh` pass is optional and isn't needed to merge.

A check that was not run, failed or does not apply is never reported as passed.
Audit and deny read mutable advisory databases, so their result for a `main`
merge comes from that PR's run, not an older one. On a PR from `dev` to
`main`, the head commit also carries the `CI OK` of `dev`'s push run, which
covers only the Lean jobs, so check that the `pull_request` run's `CI OK`,
the one with MSRV and audit and deny, is green. The release's
[CI gate](#ci-gate) requires the CI run of the tag's own push, which runs
them.

### Temporary dependency maintenance exception

Cargo Audit checks the whole workspace lockfile, fails on vulnerabilities and
reports the one accepted maintenance warning. Cargo Deny is the gate; any
exception it takes is scoped to named parents and expires.
Review the exception by **2027-01-31 UTC**. Last reviewed on 2026-12-31, before
the 0.17.0 release: `console-subscriber` 0.5.0 is still the newest release.

- **humantime (RUSTSEC-2026-0542)**. The stress-test benchmark uses
  `console-subscriber` 0.5.0 for its optional Tokio Console support.
  Cargo Deny excludes the benchmark. Cargo Audit keeps the warning visible.
  Recheck the subscriber for a release that removes humantime by the review
  date. [Tokio Console releases](https://github.com/tokio-rs/console/releases)

`bacnet-mcp` builds `rmcp` without its default `chrono` feature, so the
lockfile has no chrono (RUSTSEC-2026-0543) and Cargo Deny takes no exception
for it. Keep that feature off when changing `rmcp`'s features.

## Release

[`.github/workflows/release.yml`](../.github/workflows/release.yml) builds,
tests and publishes each release on GitHub-hosted runners (#943, #1472). Every
artifact is built on a runner of its own platform and architecture, with that
platform's own toolchain, and run there before anything is published. GitHub
Pages publication remains the manual
[`docs-pages.yml`](../.github/workflows/docs-pages.yml) dispatch.

### Trigger and dry run

- **Tag.** Pushing a `v*` tag to GitHub runs the whole release.
- **Dry run.** A manual dispatch is a dry run by default (`dry_run` is true). It
  builds, checks and smoke-tests every artifact, keeps them as workflow
  artifacts, plans the publish steps read only (see
  [Publish plan](#publish-plan-dry-run)) and publishes nothing:

  ```bash
  gh workflow run release.yml -R jscott3201/rusty-bacnet --ref dev
  ```

  `dry_run=false` is accepted only on a `v*` tag, where it runs that tag's
  release again in a new run (see
  [Re-running a partial release](#re-running-a-partial-release)).
- **Pull request.** A PR to `dev` or `main` that changes what the release
  builds with runs a dry run, so a release change is tested before it merges:
  the workflow itself, `.github/ci-pins.env`, `scripts/release/**`,
  `rust-toolchain.toml`, `crates/rusty-bacnet/pyproject.toml` and
  `scripts/changelog*.py`; or `CHANGELOG.md`, which only a release's own PR
  changes. Not `changelog.d/`, which nearly every PR changes, and not the
  Cargo manifests or `Cargo.lock`: until December 2026 those started a dry run
  on 40 of 200 PRs, each over an hour long and holding up to three of the
  account's five macOS runners. For a manifest change that could break a
  release build (a new native dependency, the `dist` profile, a new published
  crate), dispatch a dry run on the branch. A newer push to the PR cancels
  the older dry run. The check isn't required for merging.
- **Weekly.** A scheduled dry run on `dev`, every Wednesday, covers the
  manifest and lockfile changes merged since the last one.

A dry run's notes come from the workspace version's `CHANGELOG.md` section if
it has one, otherwise from the section the waiting `changelog.d/` fragments
would make, which may be empty; `changelog.py assemble --output` writes that
into a copy, so the checkout is left alone. A dry run uses no secret, never
deploys to the `release` environment and writes nothing, so a fork's PR runs
it too.

To release:

0. Nothing to do while the publisher stands: PyPI's trusted publisher for
   rusty-bacnet has named this workflow since 0.12.0. If it is ever lost, add
   it on pypi.org, under the project's Publishing settings, with
   owner `jscott3201`, repository `rusty-bacnet`, workflow `release.yml` and
   environment `release`. The
   [PyPI trusted publishing](#secrets-and-environment) job stops a release
   before crates.io if this isn't done.
1. Set the workspace version, and bump `bacnet-time` (its own `version` and
   the workspace dependency's) when its API changed since its last release:
   it versions on its own (#1768), and the release skips a name and version
   already on crates.io. Update the fuzz crates' lockfiles (see
   [Fuzzing](#fuzzing)), assemble the version's `CHANGELOG.md` section from
   the fragments, add release highlights by hand under the new heading if the
   release has any, and merge:

   ```bash
   bash scripts/ci/fuzz.sh lock                # the fuzz crates' Cargo.lock files
   python3 scripts/changelog.py preview        # what the section will hold
   python3 scripts/changelog.py assemble --version 0.16.0 [--date 2026-12-05]
   ```

   `assemble` adds `## [0.16.0] - <date>` below `[Unreleased]`, with the
   entries grouped by heading and ordered by issue number, and deletes the
   fragments it used. Each entry ends with a link to the GitHub commit that
   brought its fragment into dev, found along the first-parent history, so run
   it on a branch cut from dev's tip with full history (#1188); `preview` shows
   the same links. A tag fails if any fragment is still waiting.

   In the same PR, regenerate the website's generated references (#1989) so
   the site published from the release describes it. Run them after
   `website/src/lib/site.mjs` names the new release: the Python pages' note
   names it, and the crate map marks a crate whose Cargo.toml sets
   `[package.metadata.website] first-release` to a later release as
   unreleased, linking its source instead of docs.rs. Set that key on a
   crate that is new since the last release. Pages that link to source
   files at the release tag (`v${release}/crates/...`) follow the tag too,
   and no test checks that those paths exist; the guide prose audit below
   retargets links to files that moved since the last release. Each script
   rewrites the generated part of its pages and leaves the authored text
   around it;
   `--check` changes nothing and fails when a page is stale:

   ```bash
   node website/scripts/reference-cli.mjs       # reference/cli.md, from the clap definitions (all features; needs libpcap)
   python3 website/scripts/reference-python.py  # reference/python.md and reference/python/*.md, from rusty_bacnet.pyi
   node website/scripts/reference-rust.mjs      # reference/rust.mdx, from cargo metadata
   ```

   PR CI doesn't run the `--check` modes: concurrent PRs that add an option
   or a method would each fail on, and conflict over, the same pages. What
   it checks instead: Docs validation checks that the pages parse and link
   correctly, list every `bacnet` subcommand and list exactly the published
   crates; and bacnet-cli's tests run the CLI generator, so the generator
   can't rot, and check that the committed page has a section for every
   command. They don't compare the rendered page with the committed one.

   Regenerate the capability tables and the sample PICS too (#1496), after
   `site.mjs` names the new release, since `website/src/data/support.json`
   records the release the site describes and the sample PICS
   (`website/src/content/docs/project/sample-pics.md`) names it in its
   version fields:

   ```bash
   cargo run -p bacnet-integration-tests --features sc-tls --example support-tables  # support.json and sample-pics.md (the sample reads its TLS section from the TLS library)
   ```

   Unlike the references, both files are checked on every PR: the workspace
   test module `support_tables` in `bacnet-integration-tests` regenerates them and
   fails when a committed copy differs. A PR that adds an object type, a
   service to one of the lists the tables read, a Python client method named
   after a service, or a `bacnet-transport` feature runs the command above
   and commits the result; so does one that changes an object's property
   metadata or the PICS generator's output, which the sample shows. Check
   that the sample still opens with its banner naming the reference
   configuration. The files change rarely, so concurrent PRs seldom
   conflict over them.

   **Guide prose audit (#2798).** A PR that changes behaviour updates the
   guide pages with it, so between releases their text follows `dev` while
   their version claims (a page that "describes v0.16.0", links at the
   release tag) stay on the last release. The audit is split between two
   PRs.

   Before this PR, once the release's scope is merged, a docs PR with the
   versions unchanged:
   - reads the guide pages against `dev` as it will be released, and
     checks each flag, method, keyword, default, limit and output field
     against the code, not against the changelog fragments. Start from the
     pages changed since the last release's tag and the API the fragments
     name:

     ```bash
     git diff --stat <last tag> origin/dev -- website/src/content/docs
     ls changelog.d/
     ```
   - fixes what is wrong, and retargets links at the release tag to files
     that have moved since it (for 0.16.0, #2560 moved the `bbmd` and
     `safety` modules from `bacnet-ops` to `bacnet-tool`, and #2889 moved
     the connection doctor within `bacnet-cli`, from `tui/sc/doctor.rs` to
     `sc_doctor.rs`);
   - measures the firmware images again and updates the size table on
     `start/embedded.md` from the flash and static RAM each image prints
     (the website test only checks that each size is 80 to 100% of its
     budget; `--suggest` prints budgets, not sizes):

     ```bash
     bash scripts/ci/check-firmware-link.sh thumbv6m-none-eabi
     ```
   - lists what only the version change decides, for this PR.

   This PR then changes the version claims, folds the
   `` :::note[On `dev` after the release] `` callouts into the text,
   rewrites text that says "after this release" or "on `dev`" outside them,
   and checks that every path the pages link at the release tag exists in
   the commit to be tagged, since no test does. Run on this PR's branch,
   the check prints each missing path; the release's own copy of
   `start/python.md`, which `start/python.mdx` links until the samples are
   pinned, is expected among them before that:

   ```bash
   grep -rhoE '(blob|tree)/v(\$\{release\}|[0-9]+\.[0-9]+\.[0-9]+)/[^)`"#? ]+' website/src/content/docs \
     | sed -E 's#^(blob|tree)/v[^/]+/#HEAD:#' | sort -u \
     | git cat-file --batch-check | grep missing
   ```

   **README site links and versions (#2105).** GitHub shows the `dev`
   README, but the website is published from the release, so the README
   links only pages the live site has. In the same PR:
   - Bump the README's `[dependencies]` versions to the new release. The
     website sample tests' `Deps` check compares them with
     `website/src/lib/site.mjs`, so it fails until they match. The README's
     Rust blocks are compiled against `dev`; this is the point where the
     release catches up with them.
   - Point README links whose target the live site has since replaced at
     the new page, and do the same for `docs/rust-api.md` and
     `docs/python-api.md`, which carry the build-from-source link. 0.16.0
     did this for the pages 0.15.0's site added: the MCP row and section
     now link `guides/ai-agents/`, the shared-endpoints row
     `integrate/shared-endpoints/`, the routing row `integrate/router/` and
     `connect/across-subnets/`, the Rust server `integrate/server/`, the
     crate map `reference/rust/` and building from source
     `development/build-from-source/`. Then `curl -sI` every
     `jscott3201.github.io/rusty-bacnet/` link in the README for a 200; a
     page the release itself adds answers 404 until its Pages deploy.

   **Website samples (#2648).** The samples under `website/examples`
   (`website/src/data/samples.json`) stay on the last release while their
   files are its files; one changed since then follows the `dev` branch (a
   Rust manifest takes the BACnet crates from `dev`, a Python sample has
   `"follows": "dev"`), and its page's note (`website/src/lib/samples.mjs`)
   says so and links the release's copy. The website tests hold each state
   to the tag. After a release nothing changes until a sample diverges from
   it: the PR that changes one, or whose API change breaks one, moves it to
   `dev` with `python3 scripts/release/website_samples.py --follow-dev
   <sample>`. In the release PR, after `site.mjs` names the new release, put
   them all on it: `--pin` gives each crate its own version at that release
   (`bacnet-time` versions on its own), and the tag then carries the pinned
   manifests the next cycle's notes link. Pinning to a release not tagged
   yet also removes the `since` and `tagPage` keys, since that release ships
   each sample as a file (the website tests fail on a leftover). Rewrite
   `start/python.mdx`'s sentence that its calls are newer than the release
   (a test ties it to the script's state):

   ```bash
   python3 scripts/release/website_samples.py --pin 0.16.0
   ```
2. Optionally, dispatch a dry run on the release branch first: it runs
   everything the release does short of publishing.
3. Tag a commit on `main`'s or `dev`'s first-parent history (a merge commit,
   not one inside a merged branch), once its CI has passed:

   ```bash
   git tag -a v0.16.0 -m "Rusty BACnet 0.16.0"
   git push origin v0.16.0
   ```

   The tag push also starts CI's heavy jobs on the tagged commit, and the
   release waits for them (see [CI gate](#ci-gate)).
4. Once `release.yml` has published the crates and the wheels, check every
   website sample from the tag against them, outside the workspace. `--build`
   copies each Rust sample to a new temporary directory and builds it there
   with a target directory of its own; `--build-python` makes a virtual
   environment there, installs the release's wheel from PyPI
   (`--only-binary=:all:`) and runs each Python program (the first-read
   script through its test). Both remove what they made, run every sample and
   list each one that failed; a failure is a sample the release's readers
   can't use, to fix forward:

   ```bash
   git checkout --detach v0.16.0
   python3 scripts/release/website_samples.py --build --build-python 0.16.0   # --build needs CMake for BACnet/SC's aws-lc
   ```

   Dispatch Pages (`docs-pages.yml`, publish) only after both pass, so the
   site never says a sample pins a release before that is checked.

   Pages is dispatched at a release and not between releases. The site
   builds from `dev`, whose guide pages describe `dev` under the last
   release's version claims (see the guide prose audit in step 1) and link
   files at the release tag that may exist only from the next one, so a
   dispatch between releases would publish both. A correction that can't
   wait is the one exception: dispatch it knowing that every guide page then
   describes `dev` while it names the last release, until the next release
   is published.

### Jobs

| Job | What it does |
| --- | --- |
| Validate | Runs the release script tests (`scripts/release/test_*.py`, `scripts/test_changelog.py`). Checks, with `release_version.py`, that every publishable crate has the workspace version, except `bacnet-time`, which versions on its own, and, for a tag, that the tag is `v<version>` and the commit is on `dev`'s or `main`'s first-parent history (`git rev-list --first-parent`), so a commit inside a merged PR's branch doesn't qualify. For a tag, checks that no `changelog.d/` fragment is left unassembled. Extracts the notes with `changelog_notes.py` and writes `THIRD-PARTY-NOTICES`. |
| CI gate | `ci_gate.py` on the release commit (a PR's head on a PR's dry run). On a tag it waits for the CI run the tag's push started; a dry run checks once and only warns. See [CI gate](#ci-gate). |
| Crates and sdist | `cargo publish --workspace --dry-run --locked`, which packages every publishable crate and builds each against the others as published. Then `cargo package` for the `crates` artifact, and `maturin sdist`. |
| Build (linux-x86_64, linux-aarch64, macos-x86_64, macos-arm64, windows-x86_64) | The [abi3 wheel](#one-wheel-per-platform) and the CLI, on each platform's own runner, then the CLI's MCP bundle from that binary (`mcpb.py pack`, no second build). See [Builds](#builds) and [MCP bundles](#mcp-bundles). |
| Check the artifacts | `check_artifacts.py` over every file, then the `release-assets` artifact: what the publish jobs upload. See below. |
| Smoke test (Linux x86_64, Linux aarch64, macOS arm64, macOS x86_64, Windows x86_64) | Each platform's wheel, on CPython 3.11 to 3.14 (`PYTHONS`), and CLI, run on that platform. See [Smoke tests](#smoke-tests). |
| Publish plan (dry run) | Dry runs only, read only: `release_api.py plan`, `publish_crates.sh --dry-run`, the draft's bundle check (`mcpb.py adopt` on the unsigned bundles), and, for information, each MCP bundle's signature state and `mcpb verify`'s answer. See [Publish plan](#publish-plan-dry-run). |
| PyPI trusted publishing | Releases only, in the `release` environment, as soon as Validate passes: exchanges the job's OIDC token for a PyPI upload token, which proves PyPI's trusted publisher matches this workflow. The minted token is masked at once, never printed and discarded. See [Secrets and environment](#secrets-and-environment). |
| Sign the MCP bundles | Releases only, in the `release` environment, on macOS: when the environment holds a signing certificate, `mcpb sign` on a copy of each bundle; then the `mcpb-bundles` artifact, only the bundles, signed or not. A signing failure publishes the bundle unsigned; the job's time limit or a failed checkout, download or upload fails the job, which holds the release until it is re-run. See [Signing the MCP bundles](#signing-the-mcp-bundles). |
| GitHub draft | `mcpb.py adopt`: the `release-assets` files, with each MCP bundle replaced by its `mcpb-bundles` copy only when that is the original or the original correctly signed; it fails otherwise. Then `release_api.py stage`: makes the tag's GitHub draft hold exactly those files and their `SHA256SUMS`. See [Draft, then publish](#draft-then-publish). |
| Publish to crates.io | `publish_crates.sh`: one multi-package `cargo publish --no-verify` of the crates whose version isn't on crates.io yet. Cargo orders them and waits for the index. |
| Publish to PyPI | `pypa/gh-action-pypi-publish` with trusted publishing: the wheels and the sdist. |
| GitHub release | `release_api.py publish`: publishes the staged draft, unchanged. |

**Check the artifacts.** `check_artifacts.py` checks that there is one wheel
per platform with the right tags, version (the workspace version
in PEP 440 form) and extension module, and `THIRD-PARTY-NOTICES` in each wheel
and the sdist. For every binary it checks the architecture and linkage: ELF
with nothing above glibc 2.17 (`objdump -T`) and no dynamic libpcap; Mach-O
with the tag's minimum macOS, a code signature on arm64, only the expected
libraries, and only Python's C API left to a flat lookup (`llvm-objdump`);
PE with only the expected DLLs (`llvm-readobj`). Output that parses to
nothing fails (no bind table, no Python lookups in an extension module, no
`kernel32.dll` import). `llvm-objdump` and `llvm-readobj` come from the
pinned toolchain's `llvm-tools`. Each MCP bundle must pass `mcpb.py check`,
with its executable byte for byte the CLI binary of its platform (see
[MCP bundles](#mcp-bundles)).

**Order.** The publish jobs run only for a tag, and only after Validate, the
CI gate, the artifact check and every smoke test passed. They run one at a
time in the order above, so a failure stops the jobs after it. Signing the
MCP bundles comes first; a signing failure only leaves the bundles
unsigned, but the job's own failures stop the release before anything is
published (see [Signing the MCP bundles](#signing-the-mcp-bundles)). The
GitHub draft comes next because it is the one reversible step: it shows
that GitHub takes the release before crates.io and PyPI, which can't be
undone. crates.io also waits for the PyPI trusted publishing check, so a
PyPI publisher that doesn't match stops the release before anything is
published. The draft is published last, so the release page and `releases/latest` show the
release only once its crates and wheels are out.

Release builds use no Rust cache: every build starts from the pinned
toolchain and `Cargo.lock`, and nothing a PR's run saved can reach a tag's
build.

#### Runners

| Artifacts | Runner | Toolchain |
| --- | --- | --- |
| Linux x86_64 wheel and `bacnet-linux-amd64` | `ubuntu-24.04` | the manylinux2014 image: CentOS 7, glibc 2.17, GCC 10 |
| Linux aarch64 wheel and `bacnet-linux-arm64` | `ubuntu-24.04-arm` | the manylinux2014 image for aarch64 |
| macOS x86_64 wheel and `bacnet-macos-amd64` | `macos-26-intel` | Xcode's clang and linker |
| macOS arm64 wheel and `bacnet-macos-arm64` | `macos-26` | Xcode's clang and linker |
| Windows x86_64 wheel and `bacnet-windows-amd64.exe` | `windows-2025` | MSVC, with the image's NASM for AWS-LC |

Nothing is cross-compiled or emulated. The labels name an image version, not
`-latest`, so a move to a newer image is a reviewed change. `macos-26-intel`
is GitHub's newest Intel macOS image (`macos-15-intel` is the other one
left); if GitHub retires its Intel images, the macOS x86_64 build can move to
`macos-26` with `--target x86_64-apple-darwin`, which Xcode builds natively,
but its smoke test would then have no runner.

#### What is and isn't tested

Every file gets the static checks above, and the smoke tests run every wheel
and CLI on its own platform: Linux on both architectures, on Ubuntu 24.04 and
in CentOS 7 (glibc 2.17), macOS on Apple Silicon and Intel, and Windows. The
Python suite runs against the wheel, installed in CPython 3.12, on both Linux
architectures; on macOS and Windows, native tests run it against each PR's
own build. These tests show that the files load and work on those hosts.
They say nothing about hardware, or about older macOS and Windows versions
than the runners'.

### CI gate

The release needs CI to have passed on its commit, read from GitHub's API by
[`scripts/release/ci_gate.py`](../scripts/release/ci_gate.py): the commit's
workflow runs (`GET /repos/{o}/{r}/actions/runs?head_sha=<sha>`), and for each
run of `ci.yml` and `native-tests.yml` the check runs of its check suite
(`GET /repos/{o}/{r}/check-suites/{id}/check-runs?filter=latest`). The job
token needs `actions: read` and `checks: read`.

- **CI.** On a release, the `ci.yml` run that the tag's push started (event
  `push`, `head_branch` the tag, `head_sha` the commit; the newest if it was
  re-run) must have succeeded: its `CI OK`, `MSRV (Linux native)` and `Cargo
  Audit + Deny` check runs all `success`. CI runs those two heavy jobs on
  tags, so that run checks the commit with that day's advisory databases, and
  no other run, however heavy, stands in for it. If it skipped them, the gate
  fails at once.

  A dry run has no tag, so there the gate takes the newest `ci.yml` run on the
  commit that ran MSRV and audit-deny. CI runs them on tags, pushes to `main`,
  PRs to `main`, the weekly run and manual runs, and skips them on PRs to
  `dev` and pushes to `dev`, whose `CI OK` passes without them. A commit can
  therefore carry several `CI OK` check runs: a `dev`→`main` PR's head has
  `dev`'s lean push run and the PR's heavy run. Only a run that ran the heavy
  jobs counts, so a lean `CI OK` never stands in for MSRV, audit and deny. A
  run that skipped both, or finished without either, is lean.
- **Native.** The newest `native-tests.yml` run on the commit must have
  `Native OK` `success`. Native tests don't run on tags, so the tagged commit
  must have come through a push to `dev` or `main`, which runs them.

Only this repository's runs count, not a fork's pull request runs, and only
check runs created by GitHub Actions. Within a run the latest check run of
each name counts, so a re-run of failed jobs replaces the attempt it re-ran.
Of several runs, the newest (by the start of its latest attempt) counts, so
an older success can't hide a newer failure. `test_ci_gate.py` reads both
workflow files and fails if a job name the gate relies on, or `ci.yml`'s
trigger on `v*` tags, is gone, so a rename shows in the PR that makes it, not
after a tag's 60-minute wait.

On a tag, the gate polls every 30 seconds for up to 60 minutes while the run
that counts is still going or doesn't exist yet. It fails at once when a
named check run finished other than `success`, or is missing from a finished
run, and its message says to re-run that run's failed jobs if the failure was
transient. At the deadline it fails with what it saw. A dry run checks once
and only warns. The gate runs alongside the builds, and every publish job
needs it.

### Smoke tests

Each Smoke test job downloads its platform's `wheels-<platform>` and
`cli-<platform>` artifacts, the same files `release-assets` holds, and sets up
CPython 3.11 to 3.14 with `actions/setup-python`. The jobs are independent:
one failing doesn't cancel the others.

- **Wheel.** The wheel, installed with `pip --no-index --no-deps` into a
  fresh venv of each CPython, runs
  [`wheel_smoke.py`](../scripts/release/wheel_smoke.py): the installed version
  is the release's; `list_serial_ports()` returns a list of port names, which
  on macOS goes through IOKit and CoreFoundation, both of which must then be
  loaded, and on Windows through SetupAPI; and a loopback round trip with the
  public API, where a `BACnetServer` on 127.0.0.1 serves an analog input and
  an analog value and a `BACnetClient` reads the input's present value, reads
  it and its name with ReadPropertyMultiple, writes the value's present value
  at priority 8 and reads it back.
- **CLI.** [`cli_smoke.sh`](../scripts/release/cli_smoke.sh): `--version` must
  print `bacnet <version>`, `--help` runs, `mcp serve --stdio` without a
  profile must give the MCP server's own refusal (a build without `mcp`
  gives the rebuild advice instead; `mcp --help` parses either way), and the README quickstart `read` and
  `--json readm` run against the README server in the CPython 3.12 venv (the website sample tests check that its copy of that server matches the README). On Linux,
  `capture --read` also decodes a one-packet pcap file, through the static
  libpcap and its filter compiler, without needing capture privileges. The
  macOS and Windows builds have no packet capture.
- **MCP bundle.** `mcpb.py smoke` on the platform's bundle, with the cp312
  venv's Python: it unzips the bundle as a host does, then runs the
  manifest's command three times with `BACNET_CONFIG_DIR` set to a scratch
  directory. A missing profile and an unauthorized one must each stop the
  server by itself, with stdin still open, with a message naming `bacnet mcp
  authorize`; the authorized read-only profile
  [`mcpb/smoke-profile.toml`](../scripts/release/mcpb/smoke-profile.toml)
  must answer `initialize` with a read-only title and `tools/list` with
  exactly the manifest's tools, each annotated read-only, then exit 0 once
  its stdin closes. A server is ended by closing its stdin and waiting,
  never by a kill first: on Windows a kill that reaches a server already
  exiting returns before the process is gone, and its executable is then
  still in use (#3123). A file in the scratch directory still in use when
  it is removed fails the test, beside the failure before it, if any.
- **Python suite** (Linux): `python scripts/ci/run-python-tests.py
  crates/rusty-bacnet/tests` against the wheel installed in CPython 3.12.
- **glibc 2.17** (Linux):
  [`smoke_glibc217.sh`](../scripts/release/smoke_glibc217.sh) runs the
  wheel's `wheel_smoke.py` on the image's CPython 3.12 and the CLI's `cli_smoke.sh`, capture included, in
  the manylinux2014 image the artifacts were built in, whose CentOS 7 has
  glibc 2.17: the oldest system the Linux artifacts support.

**Reading a failed smoke test.** Each job is one platform. In **Wheel, each
CPython**, each interpreter's output is a log group named after it, and the
last one shows which CPython and which check failed: the install, the import,
the version, the serial port listing or the round trip. On macOS, an abort
with "symbol not found" or "Library not loaded" points at the links that the
artifact check lists. **CLI** shows `cli_smoke.sh`'s output, with the Python
server's log if it didn't start. A long wait for a runner, most often the
Intel macOS one, shows as a queued job, not a failure.

A failed smoke test publishes nothing. A bug in an artifact needs a new
commit, released as a new version.

### Draft, then publish

GitHub releases in this repository are immutable once published: assets can't
be added, replaced or deleted, and the tag can't be used again.
[`release_api.py`](../scripts/release/release_api.py) therefore builds each
release as a draft and publishes it last. The GitHub draft job runs `stage`:

1. Check that the tag exists and points at the release commit.
2. `GET /repos/{o}/{r}/releases` (all pages), matching `tag_name`, because
   `/releases/tags/{tag}` doesn't return drafts. GitHub lists drafts only to a
   token that can write, so the job has `contents: write`. A published
   release is only checked, read only.
3. `POST /repos/{o}/{r}/releases` with `draft: true`, `target_commitish:
   <commit>` and the notes, unless a draft exists. A pre-release version
   (`-` in the tag) makes a pre-release.
4. Make the draft hold exactly the `release-assets` files: delete what an
   interrupted upload left (any asset not in state `uploaded`), every asset
   that isn't one of the files, every copy of a name that appears twice, and
   every asset whose digest differs from this run's file; then
   `POST uploads.github.com/.../releases/{id}/assets?name=...` for each file
   the draft lacks.
5. `SHA256SUMS` for those files, uploaded the same way; an outdated one is
   deleted first.
6. The final check (below), on a fresh `GET` of the draft.

It writes the draft's id and the sha256 of its `SHA256SUMS` as job outputs.
After crates.io and PyPI, the GitHub release job runs `publish` with both: the
tag's release must be that draft, this run's files must give the same
`SHA256SUMS`, and the draft must pass the final check again. Then
`PATCH /repos/{o}/{r}/releases/{id}` with `draft: false` and `make_latest:
"legacy"` is the only write. `legacy` has GitHub pick the latest release by
date and version, so a backport published after a newer release doesn't
become the latest. A publish without both staged values, or with an empty
one, publishes nothing: the step checks, and so does `release_api.py`.

- **Final check.** The last step before the irreversible publish. The raw
  asset list, before any filtering by state, must hold exactly the expected
  names, once each, with no entry other than `uploaded`. Each asset's size
  must match, and its reported `digest` (`sha256:<hex>`) must equal the
  sha256 of this run's file (for `SHA256SUMS`, of the text this run
  computed). An asset without a digest is downloaded and hashed.
- **Resuming.** A draft left by an earlier attempt keeps its notes, but only
  if its `target_commitish` is the release commit: a draft made for another
  commit stops the run with a message to delete it. Assets it already holds
  with this run's bytes aren't sent again.
- **Published.** The script never uploads to or deletes from a published
  release. It checks that every asset and `SHA256SUMS` are there and that each
  asset matches `SHA256SUMS`, and fails with an explanation otherwise.
- **Retries.** Reads, the final `PATCH` and deletes retry on 5xx and network
  errors, including a truncated response (`http.client.HTTPException`, such
  as `IncompleteRead`). Deletes treat 404 as done, so a retried delete
  succeeds. A `POST` doesn't retry: after an uncertain upload failure, or
  GitHub's 422 `already_exists`, the script lists the draft's assets again
  and accepts the asset if it's complete and its digest matches, or deletes
  it and sends the file again. A failed create looks for the draft before
  trying again.
- **Downloads.** GitHub serves a draft's assets only through the API asset URL
  with `Accept: application/octet-stream`. The token goes in an unredirected
  header, so the redirect to storage never carries it.

#### Publish plan (dry run)

The Publish plan job runs `release_api.py plan` for the tag `v<version>`,
which makes no write: it checks the tag, finds the release, checks a
published one and downloads its smallest asset, or prints the deletions and
uploads `stage` would make (or warns that a draft for another commit would
stop it). Its token can only read, so it doesn't see drafts. While the
workspace version is already released, it reports what the published release
lacks as a warning. `publish_crates.sh --dry-run` then lists the crates whose
version isn't on crates.io yet. It runs the GitHub draft's bundle check,
`mcpb.py adopt`, on the unsigned bundles laid out as the signing job
uploads them, so every dry run exercises that command. Last, for
information, each MCP bundle's
signature state (`mcpb.py signature`: unsigned in a dry run, which has no
signing key) and `mcpb verify`'s answer are notices. Only a bundle ending in
a malformed signature block fails the job.

### Artifacts

- `release-assets`: what the publish jobs upload, which the GitHub release
  also gets with a `SHA256SUMS` file:
  - `bacnet-linux-amd64` and `bacnet-linux-arm64`, with BACnet/SC and packet
    capture;
  - `bacnet-macos-amd64`, `bacnet-macos-arm64` and `bacnet-windows-amd64.exe`,
    with BACnet/SC (no packet capture, as in 0.11.0);
  - an MCP bundle of each CLI binary, `bacnet-<platform>.mcpb`: the
    binary's asset name with `.mcpb` for `.exe` (see
    [MCP bundles](#mcp-bundles));
  - `rusty_bacnet-<version>.tar.gz`, the sdist;
  - five wheels, `rusty_bacnet-<version>-cp311-abi3-<platform>.whl`, each for
    CPython 3.11 and later, on five platforms:
    `manylinux_2_17_x86_64.manylinux2014_x86_64`,
    `manylinux_2_17_aarch64.manylinux2014_aarch64`, `macosx_10_12_x86_64`,
    `macosx_11_0_arm64` and `win_amd64`;
  - `THIRD-PARTY-NOTICES`.

  The CLI binaries keep 0.11.0's names. Until 0.17.0 there was a wheel for
  each CPython on each platform (see
  [One wheel per platform](#one-wheel-per-platform)).
- `mcpb-bundles`: only the MCP bundles, each signed when a signing
  certificate is configured, from a release's signing job. The GitHub draft
  and release jobs take `release-assets` with these bundles in place of its
  own, after `mcpb.py adopt` has checked them (see
  [Signing the MCP bundles](#signing-the-mcp-bundles)); PyPI takes the
  wheels and sdist from `release-assets`, so GitHub and PyPI publish the
  same files.
- `release-notes`: `notes.md`. Issue references such as `#1134` link to the
  GitHub issue of that number, which is the right one since the issues moved
  to GitHub (#1472). GitHub refuses bodies over 125,000 characters, so a
  longer section is cut at 120,000 with a link to the full `CHANGELOG.md`,
  closing any code block the cut leaves open.
- `notices`: `THIRD-PARTY-NOTICES`, which the sdist and wheel builds put in.
- `crates`, `sdist`, `wheels-<platform>` and `cli-<platform>`: each build
  job's output.

The repository keeps a run's artifacts for 90 days.

The Linux wheels and binaries need glibc 2.17 or newer, which covers
RHEL/CentOS 7, Debian 8, Ubuntu 14.04 and later: they are built on glibc 2.17
itself. The CLI links libpcap statically. Debian and Ubuntu name the shared
library `libpcap.so.0.8` and RHEL `libpcap.so.1`, so no single dynamically
linked binary could run on both.

### MCP bundles

Each build job packs its CLI binary into an MCP bundle for Claude Desktop
(#2304) with [`mcpb.py pack`](../scripts/release/mcpb.py), from the binary in
`out/`, so the bundle travels in the `cli-<platform>` artifact. A bundle is a
zip of the MCP Bundle format, manifest version 0.3
(`modelcontextprotocol/mcpb`): `manifest.json`, the binary as
`server/bacnet` (`server/bacnet.exe` on Windows, mode 755 either way), the
project icon `icon.png`, `LICENSE` and `THIRD-PARTY-NOTICES`. The manifest comes from
[`mcpb/manifest.json`](../scripts/release/mcpb/manifest.json) with the
release version, the entry point and the one OS the bundle is for. It runs
`bacnet mcp serve --stdio --profile <profile>`, where the profile is the
bundle's one setting. The format names the OS but not the architecture, so
there is one bundle per platform. Entries are in a fixed order with the
commit's time, so a rebuild of the same binary packs the same bytes.

No Node.js builds or checks a bundle: `mcpb.py check` holds a transcription
of the 0.3 schema plus the checks `mcpb validate` adds (the entry point exists
and is executable, and `mcp_config` uses only variables a host substitutes),
and checks that the icon is a 512x512 PNG that the manifest's `icon` names. A
signed bundle is checked without its signature block. Node.js runs only the
MCP Bundle CLI that signs (when a certificate is configured) and verifies
the bundles, installed with `npm ci
--ignore-scripts` from
[`mcpb/tool/package-lock.json`](../scripts/release/mcpb/tool/package-lock.json)
(`@anthropic-ai/mcpb` 2.1.2 and its dependencies, each pinned by version and
integrity hash).

**The icon** (#2324) is an original geometric drawing with no product, vendor
or protocol mark: a rounded square holding a vertical bus with three floors,
each a hub linking two nodes.
[`mcpb/icon.py`](../scripts/release/mcpb/icon.py) draws
[`icon.svg`](../scripts/release/mcpb/icon.svg) and its 512x512 export
[`icon.png`](../scripts/release/mcpb/icon.png) from one list of shapes, with
the standard library alone, so both change together:
`python3 scripts/release/mcpb/icon.py`.
`@anthropic-ai/mcpb` 2.1.2's `mcpb validate` accepted the manifests when this
was written; run it again by hand after a format change. The smoke profile
records an authorization, because a host can't run `bacnet mcp authorize`;
`crates/bacnet-cli/tests/mcp_stdio.rs` serves it on every CI run and compares
its tools with the manifest's, so a change to the profile format or the
tool list fails there before a release. It also checks that each server
exits 0 within 5 seconds of its stdin closing, and on Windows serves the
profile from a store made private as Python makes the smoke test's
scratch directory (#3123).

### Builds

The pins the builds read beyond `rust-toolchain.toml` are in
[`.github/ci-pins.env`](../.github/ci-pins.env): maturin's version, the
manylinux2014 images' digests, rustup-init's version and digests, and
libpcap's version and digest. To move to a newer image, take a dated tag's
`manifest_digest` for each architecture from
`https://quay.io/api/v1/repository/pypa/manylinux2014_<arch>/tag/?specificTag=<tag>`;
the PR's dry run then builds and tests with it.

**Linux** ([`build_linux.sh`](../scripts/release/build_linux.sh)). On each
architecture's own runner, the script runs itself in the
`quay.io/pypa/manylinux2014_<arch>` image, pinned by digest, with the checkout
mounted. In the image it:

- installs the toolchain that `rust-toolchain.toml` pins, through a
  rustup-init checked against its pinned SHA-256;
- builds libpcap from the pinned tarball, checked against its SHA-256
  ([`libpcap.sh`](../scripts/release/libpcap.sh)), as a static,
  position-independent archive (the CLI is a position-independent
  executable). flex and bison, from the image's package manager, only
  generate its filter parser. The pcap crate links `-lpcap`, and with only
  `libpcap.a` in `LIBPCAP_LIBDIR` the linker takes the archive. `LIBPCAP_VER`
  tells the crate's build script the version, which it would otherwise load a
  shared libpcap to ask;
- builds the wheel with the pinned maturin (see below):
  `--compatibility manylinux2014` tags it `manylinux_2_17`, and
  `--auditwheel check` fails the build on a symbol or library outside that
  policy instead of copying a library into the wheel;
- builds the CLI with `--features sc-tls,pcap,serial,mcp`. MS/TP (`serial`) is
  in the Linux CLI only, until a USB RS-485 adapter has been tested on macOS and
  Windows (#969). `mcp` (the MCP server) is in every release CLI from 0.15.0.

AWS-LC (`aws-lc-sys`, for BACnet/SC) builds with the image's GCC 10 through
its default builder, which needs no CMake. Its build checks the compiler for
GCC's `memcmp` bug, which GCC 10.2 doesn't have.

**macOS and Windows** ([`build_native.sh`](../scripts/release/build_native.sh)).
The job installs the pinned toolchain and CPython 3.12, and the script
builds the wheel with the pinned maturin, in a venv, then the CLI with
`--features sc-tls,mcp`.

Both scripts install maturin with `pip install --require-hashes --only-binary
:all: -r` [`maturin-requirements.txt`](../scripts/release/maturin-requirements.txt),
which names its version and the sha256 of each wheel the five build hosts can
pick (manylinux x86_64 and aarch64, macOS x86_64 and universal2, Windows
x86_64), from `https://pypi.org/pypi/maturin/<version>/json`.
`test_maturin_requirements.py` fails if that version differs from
`MATURIN_VERSION` in `.github/ci-pins.env`; bump them together.

- **Minimum macOS.** 10.12 on x86_64 and 11.0 on arm64, as in 0.11.0's wheel
  tags (`macosx_10_12_x86_64`, `macosx_11_0_arm64`) and Rust's defaults.
  `MACOSX_DEPLOYMENT_TARGET` sets it for Rust and the C code, and maturin
  takes the wheel tag from it. The x86_64 binaries carry
  `LC_VERSION_MIN_MACOSX` 10.12 and the arm64 ones `LC_BUILD_VERSION` with
  `minos 11.0`; the artifact check compares each with its tag.
- **Frameworks.** The CLI links no framework: BACnet/SC runs its own TLS
  handshake against its configured trust anchors and never uses the system's
  root certificates. The extension module links IOKit and CoreFoundation,
  for `serialport`'s port listing (MS/TP). Apple's linker binds their symbols
  to the frameworks; only Python's C API is left to a flat lookup at load
  time, since maturin links extension modules with `-undefined
  dynamic_lookup`. An arm64 file must carry a code signature
  (`LC_CODE_SIGNATURE`), which macOS requires on Apple Silicon; Apple's
  linker signs ad hoc.
- **Windows C runtime.** The CLI links it statically
  (`-C target-feature=+crt-static`), so it imports only Windows system DLLs
  and needs no Visual C++ Redistributable, which 0.11.0's did
  (`VCRUNTIME140.dll`). The wheel links it dynamically, like other extension
  modules: Python for Windows ships `VCRUNTIME140.dll`, and the Universal CRT
  (`api-ms-win-crt-*`) is part of Windows 10 and later. The artifact check
  enforces both.
- **Windows linking.** Both link with `-DEBUG:NONE` and `-Brepro` (link.exe's
  `/DEBUG:NONE` and `/Brepro`, spelled with `-` so that Git Bash doesn't take
  them for paths and convert them): the release ships no PDB, whose path and
  build ID change with every build, and `-Brepro` puts a hash of the output
  where the timestamps go. PyO3 links
  the extension module to the stable ABI's `python3.dll` with raw-dylib, so no
  import library is needed; the artifact check makes sure the `.pyd` imports
  that DLL and no CPython version's own. AWS-LC assembles its x86_64 assembly with the
  runner image's NASM.

`SOURCE_DATE_EPOCH`, the commit time, pins the sdist's and the wheels'
timestamps.

#### One wheel per platform

`crates/rusty-bacnet` turns on pyo3's `abi3-py311` feature, so the extension
module uses only CPython's stable ABI as of 3.11, the oldest version the
package supports, and one wheel per platform runs on that version and every
later one, a new CPython included. Every build of the bindings has the
feature, so CI tests what the release ships. Until 0.17.0 the release built a
wheel for each of four CPythons: in December 2026 the three after the first
took about 28 of the 67 minutes of the Intel macOS build.

- **Limits.** The stable ABI leaves out some of what a class can ask for.
  `immutable_type`, which stops Python code from setting attributes on a
  class, needs 3.14 there, so `WritePolicy` doesn't have it; its instances
  are still frozen. pyo3 refuses such an option when it compiles.
- **Not covered.** Free-threaded CPython has no abi3 and never had a wheel
  here.
- **Raising the minimum.** Change the feature, `requires-python` and the
  classifiers in `crates/rusty-bacnet/pyproject.toml`, and the first version in
  `release.yml`'s `PYTHONS`, which the artifact check reads, together.
- **A new CPython.** The published wheel already installs on it. Add it to
  `PYTHONS` and to the smoke job's setup steps to test it.

#### Release profile

Both build scripts build the wheel and the CLI with `--profile dist`
(#973), which the root `Cargo.toml` defines as `release` plus
whole-program LTO (`lto = "fat"`) and one codegen unit. It keeps the
symbol table (`strip = "debuginfo"`, which is also what `release` does by
default), so a panic run with `RUST_BACKTRACE=1` still names its
functions; with `strip = "symbols"` the backtrace comes out empty and only
the panic's file and line remain. `release` itself is unchanged, so
`cargo build --release`, the benchmark suites (the `bench` profile inherits
`release`) and `maturin develop --release` build as fast as before and the
numbers in `Benchmarks.md` still hold. `dist` lands in `target/<triple>/dist/`.

Measured on an Apple Silicon Mac (10 cores) with the pinned toolchain,
for the CLI with the release workflow's macOS features (`--features
sc-tls`, plus the default `tui`) and for one CPython wheel. A clean build is
from an empty profile directory, dependencies included; a rebuild is after
touching `crates/bacnet-cli/src/main.rs`. Another build shared the machine,
so build times vary by about a third between runs; sizes are exact. MB is
10⁶ bytes.

| Artifact | Profile | Size | Clean build | Rebuild |
| --- | --- | --- | --- | --- |
| CLI, macOS arm64 | `release` (before #973) | 18.9 MB | 48–60 s | 21–24 s |
| | `release` + `strip = true` | 15.5 MB (−18%) | 50–77 s | 24–27 s |
| | `release` + `strip = true` + `lto = "thin"` | 15.8 MB (−16%) | 46–58 s | 23–24 s |
| | `release` + `lto = "thin"` | 19.1 MB (+1%) | 47 s | 22 s |
| | **`dist`** (fat LTO, one codegen unit) | **12.4 MB (−34%)** | 114 s | 64 s |
| | `dist` + `strip = true` | 10.6 MB (−44%) | 87 s | 62 s |
| CLI, macOS x86_64 (built on arm64) | `release` (before #973) | 20.6 MB | 45 s | 20 s |
| | `release` + `strip = true` | 17.2 MB (−17%) | 71 s | 25 s |
| | `release` + `strip = true` + `lto = "thin"` | 17.5 MB (−15%) | 53 s | 29 s |
| | **`dist`** | **14.5 MB (−30%)** | 83 s | 63 s |
| Wheel, macOS arm64 (`.whl`; its `.so`) | `release` (before #973) | 10.4 MB; 34.1 MB | 69 s | |
| | **`dist`** | **7.4 MB (−29%); 20.0 MB** | 149 s | |
| | `dist` + `strip = true` | 6.8 MB; 15.7 MB | 142 s | |

Thin LTO doesn't pay here: cargo's default for `release` already runs
thin LTO within each crate, and across crates it made the binary slightly
larger. Fat LTO with one codegen unit is what shrinks it, at about twice the
build time. On the release runners that is a few minutes more per build job,
well inside its 60-minute timeout. Each job's `ls -l dist out` prints the
sizes for Linux and Windows.

- **Code signature.** Apple's linker signs the arm64 binaries ad hoc after
  LTO, and `strip`, if used, re-signs them: every arm64 binary above passed
  `codesign -v`. The x86_64 ones carry no signature, which macOS doesn't
  require there and the artifact check doesn't ask for.
- **The TUI's share.** With `release`, the arm64 CLI was 13.4 MB on dev just
  before #974 made `tui` a default feature (09c332ce7) and 18.9 MB after.
  On today's dev, `--no-default-features` gives 12.7 MB under `release`
  and 8.9 MB under `dist`, so `tui` adds 6.2 MB and 3.5 MB respectively.

### Third-party notices

`scripts/release/third_party_notices.py` writes `THIRD-PARTY-NOTICES`: Rusty
BACnet's own licence, then every third-party component in the release
binaries with the licence files it ships, identical texts printed once.

- The crates come from `cargo tree --locked --offline -e normal,no-proc-macro`
  for the CLI (`-p bacnet-cli --features sc-tls,pcap,serial,mcp` on Linux, `--features
  sc-tls,mcp` on macOS and Windows) and the Python extension (`-p rusty-bacnet`) on
  each of the five release targets, so build scripts, proc-macros,
  dev-dependencies and crates for other platforms, which no release binary
  contains, are left out. Platform crates such as `windows-sys` and
  `io-kit-sys` are in because a release binary contains them. The licence
  files are the ones at each crate's root, plus three for the C library that
  `aws-lc-sys` bundles: `aws-lc/LICENSE`, fiat-crypto's
  `aws-lc/third_party/fiat/LICENSE` (MIT), and the licence comment of
  jitterentropy's `jitterentropy.h`, which is built on Linux and Windows and
  whose BSD-3-Clause terms AWS-LC elects (the crate doesn't ship
  jitterentropy's `LICENSE`).
- Every component's row gives where its source is: a crate's crates.io page
  for that version (`https://crates.io/crates/{name}/{version}`), or its
  repository if it isn't from crates.io; libpcap's release tarball on
  tcpdump.org. MPL-2.0 needs this for `serialport`, which is in the wheels.
- Generation fails if a crate ships no licence file while its licence
  expression has any identifier other than `0BSD`, `BSL-1.0`, `CC0-1.0`,
  `MIT-0`, `Unlicense` and `WTFPL`, whose terms don't ask for the notice in a
  binary (so MIT, BSD-*, ISC, Apache-2.0, MPL-2.0 and unknown ones all count),
  unless `ALLOW_NO_LICENSE_FILE` in the script names it with the reason. The
  list is empty: every such crate ships a licence file. A crate under one of
  those exempt licences that ships none would be listed at the end with its
  reason; none does since the shell and rustyline went (#974), which took
  `clipboard-win` (BSL-1.0) with them.
- libpcap's licence and version come from the pinned tarball, which Validate
  fetches with `libpcap.sh`, as the Linux builds do.
- The file depends only on `Cargo.lock`, the crate sources and libpcap, so a
  rebuild writes the same file.

It's attached to each release, and `pyproject.toml`'s `license-files` puts it
in each wheel's `.dist-info/licenses/` and in the sdist; the artifact check
checks both. Local builds have no such file, and maturin skips it.

cargo-audit and cargo-deny don't cover libpcap, so its advisories need
tracking by hand: watch the [tcpdump/libpcap
releases](https://www.tcpdump.org/) and their security fixes, and bump
`LIBPCAP_VERSION` and `LIBPCAP_SHA256` in `.github/ci-pins.env` together.

### Signing the MCP bundles

Signing is optional (#2324): a release signs its MCP bundles only when the
`release` environment holds a signing certificate, and publishes them
unsigned otherwise, as before. No signing failure stops a release:

- **No certificate.** Without `MCPB_SIGNING_KEY` and `MCPB_SIGNING_CERT`, it
  signs nothing, says so in a notice, and the release publishes the unsigned
  bundles.
- **A certificate.** It runs `mcpb sign` on a copy of each bundle, outside
  `release/`. `mcpb sign` appends a block: the header `MCPB_SIG_V1`, a 4-byte
  length, a detached PKCS#7 signature (SHA-256) over the bundle's bytes with
  the certificate and any intermediates, and the footer `MCPB_SIG_END`. A
  signer that fixes mcpb#278 also raises the comment length in the zip's
  end-of-central-directory record to count the block, so that strict zip
  readers take it. That field sits before the block, and nothing else in
  the zip may change. The job checks both: the bundle before the block, with
  the comment length put back to the comment it holds, must have the sha256
  it had before signing (`mcpb.py signature`), and a strict zip reader must
  take the signed bundle (`mcpb.py trailer`: the comment length counts every
  byte after the record). Only a copy that passes both replaces the bundle
  in `release/`. One whose signing fails, changes more than that, or fails
  the zip check is dropped, and the unsigned bundle is published, with a
  warning. `mcpb verify`'s answer is a notice, never a failure.
- **A failing tool step** (Node.js, the tool install, the signing step,
  each with its own time limit) leaves the bundles unsigned. A signing step
  that stops part way can leave a mix: the bundles it finished are signed,
  and the rest unsigned, since `release/` takes a signed copy only after its
  checks. The GitHub draft's check accepts that mix.
- **What fails the job.** The job's time limit, or a failed checkout,
  download or upload. The job then fails closed: the GitHub draft and every
  job after it don't run, nothing is published, and re-running the failed
  jobs resumes the release (see
  [Re-running a partial release](#re-running-a-partial-release)).
- **What the GitHub draft takes.** The signing job runs the npm tree with
  the key, so the release trusts nothing it leaves behind but the bundles,
  and those only after a check. It uploads only the `.mcpb` files, as
  `mcpb-bundles`. The GitHub draft job, on a fresh runner that never ran
  the npm tree, downloads the untouched `release-assets` and `mcpb-bundles`,
  and runs `mcpb.py adopt` from the tag's checkout. Each bundle must be
  byte for byte its original in `release-assets`, or that original signed
  as above with a block a strict zip reader takes; `mcpb-bundles` must hold
  one file for each of the release's bundles and nothing else. Only then
  does it copy the signed ones over their originals; every other file comes
  from `release-assets` alone, the same files PyPI takes. Otherwise it
  changes nothing and fails the job, which stops the release before
  anything is published; a re-run of the signing job and the jobs after it
  resumes it. The GitHub release job repeats the same steps before it
  checks the draft against those files.

Dry runs, forks' runs and PR runs never reach the `release` environment.
Their Publish plan reports each bundle's state, `mcpb verify`'s answer and the
zip check's as notices, and fails only on a malformed signature block; a
tool that doesn't install is a warning.

**Signing stays off in practice** until upstream
(`modelcontextprotocol/mcpb`) releases fixes for two issues that 2.1.2,
the version the job pins, has:

- **#278, installability.** `mcpb sign` 2.1.2 appends its block after the
  zip's end-of-central-directory record without declaring it in the
  record's comment length, and strict zip readers refuse the result, Claude
  Desktop's among them ("Invalid comment length"). The zip check catches
  this, so the job publishes such a bundle unsigned rather than one that
  can't be installed; it never rewrites the record itself. Upstream fixed
  it on its main branch (PR #204, not in a release after 2.1.2) by raising
  the comment length to count the block. The job's checks accept that, so
  once the pin in `scripts/release/mcpb/tool/` moves to a release with the
  fix, a bundle signed that way is published signed.
- **#277 (and #260), verification.** `mcpb verify` succeeds on no platform:
  node-forge's `PkcsSignedData.verify()` isn't implemented and throws, and
  the tool reports the throw as "not signed".
- **Linux** has a third problem, behind #277: the purpose name below.

**What `mcpb` 2.1.2 takes and checks** (`src/node/sign.ts`):

- **Key and certificate.** PEM files: the certificate (`--cert`), its
  private key (`--key`, unencrypted; node-forge reads RSA keys only, so the
  key must be RSA, PKCS#1 or PKCS#8) and any intermediates (`--intermediate`,
  one certificate per file).
- **Verification.** `mcpb verify` checks the signature and the digest, then
  the certificate chain against the operating system's trust store for code
  signing: `security verify-cert -p codeSign` on macOS, an `X509Chain` with
  online revocation checks and the code-signing policy on Windows, and
  `openssl verify -purpose codesigning -CApath /etc/ssl/certs` on Linux. A
  chain the OS doesn't trust makes it report the bundle "not signed". A
  self-signed certificate passes only where it is trusted (it then reports
  "self-signed").
- **Linux can't verify.** OpenSSL has no purpose named `codesigning` (OpenSSL
  3.2 added `codesign`; 3.0 and 3.5 both refuse `codesigning`), so with mcpb
  2.1.2 `mcpb verify` reports every bundle unsigned on Linux, whatever signed
  it. The signing job runs on macOS for that reason.

**Which certificate.** For `mcpb verify` to pass on a user's machine, the
certificate must be a code-signing certificate (extended key usage
`codeSigning`) that chains to a root the user's OS trusts for code signing.

- An Apple Developer ID certificate is the practical choice: its key can be
  exported, so it can live in a CI secret. macOS trusts it; Windows doesn't,
  and Linux can't verify any.
- Public certificate authorities issue code-signing certificates only with
  keys held in hardware (a token or an HSM), which a CI secret can't hold, so
  they don't fit this job.
- A self-signed certificate signs, but `mcpb verify` reports it unsigned
  wherever it isn't trusted.

**Handling the key.** GitHub masks the secrets in logs. The job writes the
key to a temporary directory only its user can read (`umask 077`) and
removes it when the step ends; no command prints it.

**Setting it up** (the maintainer, when signing is wanted):

1. Get a code-signing certificate with an exportable RSA key (3072 bits or
   more), such as an Apple Developer ID, and keep the key off shared
   machines.
2. Export the PEM files: the certificate, the unencrypted private key, and
   the intermediate certificates, concatenated.
3. In the repository's Settings, Environments, `release`, add the environment
   secrets (or `gh secret set NAME --env release < FILE`):
   `MCPB_SIGNING_KEY` (the key PEM), `MCPB_SIGNING_CERT` (the certificate
   PEM) and `MCPB_SIGNING_CHAIN` (the intermediates PEM; leave it out when
   there are none). Never add them as repository secrets.
4. Keep the `release` environment protected: deployments only from tags
   matching `v*` (as it is), and optionally required reviewers.
5. Delete the exported key files.
6. Check the next release's Sign the MCP bundles log: a notice per bundle
   says it is signed and what `mcpb verify` answered. Renew the certificate
   before it expires and replace the secrets the same way; remove them to
   stop signing.

A re-run signs again: the signature holds the signing time, so a re-signed
bundle has other bytes, which the GitHub draft takes (see
[Re-running a partial release](#re-running-a-partial-release)).

### Re-running a partial release

Every publish job is safe to run again:

- **GitHub draft** resumes the tag's draft and leaves it holding exactly this
  run's files; on a published release it only checks.
- **crates.io**: `publish_crates.sh` publishes only the crate versions that
  aren't on crates.io yet.
- **PyPI trusted publishing** only mints and discards a token, so it can run
  any number of times.
- **PyPI** uploads without `skip-existing`. PyPI takes a file it already has
  with the same bytes as a no-op, and refuses a file of the same name with
  other bytes, so a re-run finishes a partial upload, and a rebuilt wheel that
  differs from the one on PyPI stops the release there.
- **GitHub release** publishes the staged draft, or only checks a release that
  is already published.

To finish a release after a failure, for example a network error, use
**"Re-run failed jobs"** on the tag's run. GitHub keeps the run's artifacts
and the outputs of the jobs that passed, so nothing is rebuilt: the jobs that
failed, and the ones after them, run again with the same files, and the
publish jobs pick up where they stopped. The CI gate runs again only if it
failed. The artifacts expire after 90 days.

"Re-run all jobs", or a `dry_run=false` dispatch on the tag, rebuilds every
artifact. Hosted runner images change every week or so, so a rebuild can give
other bytes than the first build. Before anything reached PyPI that is
harmless: the draft then takes the rebuilt files. Once PyPI has some of the
files, it refuses rebuilt ones that differ, and the release stops there with
the GitHub release still a draft. Finishing it then needs a new version.

### Secrets and environment

The release uses no repository secret. Each job's `GITHUB_TOKEN` has only the
permissions it declares (the workflow's default is none):

| Job | Token permissions | Also |
| --- | --- | --- |
| Validate, Crates and sdist, Build, Check the artifacts, Smoke test, Publish plan | `contents: read` | |
| CI gate | `actions: read`, `checks: read`, `contents: read` | |
| GitHub draft, GitHub release | `contents: write` | |
| Sign the MCP bundles | `contents: read` | the `release` environment's optional `MCPB_SIGNING_KEY`, `MCPB_SIGNING_CERT` and `MCPB_SIGNING_CHAIN` |
| Publish to crates.io | `contents: read` | the `release` environment's `CARGO_REGISTRY_TOKEN` |
| PyPI trusted publishing, Publish to PyPI | `id-token: write` only | the `release` environment, for trusted publishing |

- **The `release` environment.** Only tags matching `v*` may deploy to it (a
  custom deployment policy since 2026-10-04; before, only protected branches
  could). It holds `CARGO_REGISTRY_TOKEN`, and the MCP bundle signing secrets
  once the maintainer adds them (see
  [Signing the MCP bundles](#signing-the-mcp-bundles)). Only the jobs
  above that name it deploy to it, so a dry run, whatever started it, gets
  no secret.
- **`CARGO_REGISTRY_TOKEN`**: a crates.io token that can publish new crates
  and update existing ones. 0.13.0 is the first release of `bacnet-time`,
  `bacnet-mstp-codec`, `bacnet-bip-codec`, `bacnet-mstp-core`,
  `bacnet-bip-core` and `bacnet-router-core`, which a token scoped to
  existing crates couldn't publish, as 0.12.0 was for `bacnet-endpoint` and
  `bacnet-cli`. 0.15.0 is the first release of `bacnet-ops` and
  `bacnet-mcp`, so its token must be able to publish new crates too, as
  must 0.17.0's for `bacnet-sc-codec` and `bacnet-ops-core`.
  crates.io trusted publishing may replace it later.
- **PyPI trusted publishing.** PyPI accepts the PyPI job's OIDC token for
  `rusty-bacnet` when the project's trusted publisher names owner
  `jscott3201`, repository `rusty-bacnet`, workflow `release.yml` and
  environment `release`, as it has since 0.12.0 (step 0 of
  [To release](#trigger-and-dry-run) says how to add it again). No PyPI token
  is stored anywhere. The PyPI
  trusted publishing job checks this before crates.io: it requests the job's
  OIDC token for PyPI's audience (`https://pypi.org/_/oidc/audience`),
  exchanges it at `https://pypi.org/_/oidc/mint-token`, masks the minted
  token with `::add-mask::` at once, never prints it and discards it (it
  expires after 15 minutes). If PyPI refuses, the job prints PyPI's reason and
  fails, and nothing is published.
- **Fork PRs** run the dry run with a read-only token and no secret, as GitHub
  gives every fork's `pull_request` run.
- The actions are pinned to full commit SHAs, as the repository requires, and
  no step expands an input or event field into its script: they reach the
  scripts as environment variables.

### macOS and Windows

The macOS and Windows artifacts are built on GitHub's macOS and Windows
runners and smoke-tested there before a release publishes anything. These
checks do not establish hardware qualification, support for macOS or Windows
versions older than the runners', or release readiness.
