#!/usr/bin/env bash
# Local macOS checks, optional. The native-tests workflow on GitHub runs the
# macOS tests, clippy and rustdoc for every pushed branch, and that is the merge
# evidence (see docs/ci.md). Run this on a Mac for a quicker answer before
# pushing changes that can affect macOS (transports, sockets, TLS, platform cfg,
# build scripts, dependencies). Usage, from anywhere in the repo:
#
#   bash scripts/ci/local-macos.sh          # lint + clippy + macOS tests
#   bash scripts/ci/local-macos.sh --quick  # skip the test suite
#
# ethernet, serial-gpio and bacnet-integration-tests/ethernet are Linux-only,
# so macOS uses every other optional feature, serial included (#958; and
# bacnet-cli/serial, experimental there, #969), including those crates gate on
# their own features (#906). bacnet-cli/tui is a default feature (#974).
# Clippy and rustdoc deny warnings, as CI does. The no_std and wasm32 clippy
# steps and the firmware link test need their targets once: `rustup target add
# thumbv6m-none-eabi thumbv7em-none-eabihf riscv32imac-unknown-none-elf
# thumbv7m-none-eabi riscv32imc-unknown-none-elf wasm32-unknown-unknown`.
# Tests need cargo-nextest 0.9.151 or later (`cargo install cargo-nextest
# --locked`). The PyO3 crate's Rust tests link libpython from PYO3_PYTHON,
# the active venv, or `python` / `python3` on PATH, in that order (#919).
# .github/workflows/native-tests.yml reads the features= line below, so keep
# it a single line.
set -euo pipefail

cd "$(dirname "$0")/../.."
[ "$(uname -s)" = Darwin ] || { echo "error: run this on macOS" >&2; exit 1; }

quick=false
case "${1:-}" in
  "") ;;
  --quick) quick=true ;;
  *) echo "usage: local-macos.sh [--quick]" >&2; exit 2 ;;
esac

step() { printf '\n==> %s\n' "$*"; }

step "rev $(git rev-parse --short HEAD)$(git diff --quiet HEAD || echo ' (+ uncommitted changes)'), $(rustc --version), macOS $(sw_vers -productVersion) $(uname -m)"
step "rustfmt";          cargo fmt --all --check
step "file-size cap";    bash scripts/ci/check-file-size.sh
step "no-secret scan";   bash scripts/ci/test-check-no-secrets.sh && bash scripts/ci/check-no-secrets.sh
step "MSRV script regressions"; python3 scripts/ci/test-check-msrv.py
step "firmware size script regressions"; python3 scripts/ci/test-firmware-size.py
step "named_codes! copies match"; python3 scripts/ci/check-named-codes.py
step "lock-poison policy"; python3 scripts/ci/check-lock-poison.py --self-test && python3 scripts/ci/check-lock-poison.py
step "changelog fragments"; python3 -m unittest discover -s scripts -p 'test_changelog.py' && python3 scripts/changelog.py check
features=bacnet-types/serde,bacnet-encoding/heapless,bacnet-mstp-codec/bytes,bacnet-mstp-codec/heapless,bacnet-mstp-core/alloc,bacnet-bip-codec/bytes,bacnet-bip-codec/heapless,bacnet-router-core/bip,bacnet-router-core/mstp,bacnet-transport/ipv6,bacnet-transport/sc-tls,bacnet-transport/serial,bacnet-client/ipv6,bacnet-client/sc-tls,bacnet-server/sc-tls,bacnet-endpoint/sc-tls,bacnet-integration-tests/ipv6,bacnet-integration-tests/sc-tls,bacnet-ops/serial,bacnet-cli/sc-tls,bacnet-cli/pcap,bacnet-cli/serial,bacnet-cli/mcp,firmware-link/reporting-multiple
step "clippy (every macOS feature)"
cargo clippy --workspace --exclude rusty-bacnet --all-targets --locked --features "$features" -- -D warnings
step "clippy (PyO3 bindings)"; cargo clippy -p rusty-bacnet --all-targets --locked -- -D warnings
step "clippy (bacnet-cli, no default features: without the TUI)"
cargo clippy -p bacnet-cli --no-default-features --all-targets --locked -- -D warnings
step "clippy and rustdoc (each published crate, default features; no_std types, encoding and services)"
bash scripts/ci/check-default-features.sh
step "clippy (no_std crates, bare-metal targets)"; bash scripts/ci/check-no-std.sh
step "clippy (portable crates, wasm32)"; bash scripts/ci/check-wasm.sh
step "clippy (no_std types, encoding and services with alloc, all targets)"
cargo clippy -p bacnet-types -p bacnet-encoding -p bacnet-services -p bacnet-objects -p bacnet-device-core --no-default-features --features alloc,bacnet-objects/event-reporting,bacnet-objects/durable-writes,bacnet-device-core/structured-writes,bacnet-device-core/cov-multiple,bacnet-device-core/event-reporting,bacnet-device-core/event-enrollment --all-targets --locked -- -D warnings
step "clippy (no_std types, encoding and services without alloc, all targets)"
cargo clippy -p bacnet-types -p bacnet-encoding -p bacnet-services --no-default-features --all-targets --locked -- -D warnings
step "firmware link test (bare-metal images, size budgets)"; bash scripts/ci/check-firmware-link.sh
# The firmware images under QEMU: a manual check, never part of this run.
# Uncomment to opt in; it needs Docker running (or add --native for a
# Homebrew QEMU), and checks the stack budgets in
# firmware/link/stack-budget.toml. See docs/ci.md, "Emulation (manual)".
# step "firmware images under QEMU (manual)"; bash scripts/emu/emulate-firmware.sh
step "rustdoc (every macOS feature, private items)"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --exclude rusty-bacnet --no-deps --locked --document-private-items --features "$features"
step "rustdoc (PyO3 bindings, private items)"
RUSTDOCFLAGS="-D warnings" cargo doc -p rusty-bacnet --no-deps --locked --document-private-items
if ! "$quick"; then
  cargo nextest --version >/dev/null 2>&1 \
    || { echo "error: cargo-nextest not found; cargo install cargo-nextest --locked" >&2; exit 1; }
  step "tests (every macOS feature)"
  cargo nextest run --workspace --exclude rusty-bacnet --locked --features "$features"
  # A server without sc-tls refuses certificate File writes (#2852); $features compiles those tests out.
  step "bacnet-server certificate File tests (without sc-tls)"
  cargo nextest run -p bacnet-server --lib --locked -E 'test(/files_unjudged/)'
  step "doctests"
  cargo test --doc --workspace --exclude rusty-bacnet --locked --features "$features"
  step "bacnet-cli tests (default features)"
  cargo nextest run -p bacnet-cli --locked
  step "bacnet-cli tests (no default features: without the TUI)"
  cargo nextest run -p bacnet-cli --no-default-features --locked
  step "no_std crates' tests (alloc, without std)"
  cargo nextest run -p bacnet-types -p bacnet-encoding -p bacnet-services -p bacnet-objects -p bacnet-device-core --no-default-features --features alloc,bacnet-objects/event-reporting,bacnet-objects/durable-writes,bacnet-device-core/structured-writes,bacnet-device-core/cov-multiple,bacnet-device-core/event-reporting,bacnet-device-core/event-enrollment --locked
  step "bacnet-objects and bacnet-device-core tests (alloc, capability features and structured-writes off)"
  cargo nextest run -p bacnet-objects -p bacnet-device-core -p firmware-link --no-default-features --features alloc,firmware-link/reporting,firmware-link/points --locked
  step "firmware-link enrollment scenario (as its image builds it)"
  cargo nextest run -p firmware-link --no-default-features --features alloc,firmware-link/enrollment --locked
  step "no_std crates' doctests (alloc, without std)"
  cargo test --doc -p bacnet-types -p bacnet-encoding -p bacnet-services -p bacnet-objects -p bacnet-device-core --no-default-features --features alloc,bacnet-objects/event-reporting,bacnet-objects/durable-writes,bacnet-device-core/structured-writes,bacnet-device-core/cov-multiple,bacnet-device-core/event-reporting,bacnet-device-core/event-enrollment --locked
  step "no_std crates' tests (without alloc)"
  cargo nextest run -p bacnet-types -p bacnet-encoding -p bacnet-services --no-default-features --locked
  step "PyO3 crate Rust tests"
  cargo nextest run -p rusty-bacnet --locked
fi
step "OK: macOS checks passed"
