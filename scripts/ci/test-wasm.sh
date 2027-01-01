#!/usr/bin/env bash
# Runs the portable crates' tests on WebAssembly (#2995).
#
# check-wasm.sh shows that these crates compile for wasm32-unknown-unknown.
# This shows that they also give the right answers on a 32-bit wasm target:
# usize is 32 bits there, and no 64-bit host test covers that.
#
# The target is wasm32-wasip1, not wasm32-unknown-unknown, whose std can't
# print, read a file or tell the time, so the test harness can't run on it.
# The programs run under Node's built-in WASI (wasi-runner.mjs). A panic ends
# the program there, so nextest, which gives each test a process of its own,
# is needed as well as faster: under `cargo test`, the first panic would hide
# every test after it. For the same reason libtest skips #[should_panic] tests.
#
# Needs Node 24 or later, cargo-nextest and `rustup target add wasm32-wasip1`.
# Node 22 itself crashes (SIGSEGV) while compiling some of these programs.
# Arguments go to nextest: `test-wasm.sh round_trip` runs the tests so named.
set -euo pipefail

node_major=$(node -p 'process.versions.node.split(".")[0]')
if [ "$node_major" -lt 24 ]; then
  echo "error: needs Node 24 or later, not $(node --version); Node 22 crashes on some of the tests" >&2
  exit 1
fi

# Left out: bacnet-objects, whose tests start threads and write temporary
# files, neither of which WASI has; bacnet-mstp-sim, whose tests bring in
# bacnet-transport; and the crates in check-wasm.sh's `not_yet`.
crates=(
  bacnet-time
  bacnet-npdu
  bacnet-types
  bacnet-encoding
  bacnet-services
  bacnet-bip-codec
  bacnet-bip-core
  bacnet-sc-codec
  bacnet-mstp-codec
  bacnet-mstp-core
  bacnet-router-core
  bacnet-device-core
  bacnet-ops-core
)

# Tests of what the target lacks: files (durable), and going on after a panic
# (poisoned locks, and callbacks whose panic the test catches).
unsupported='
  (package(bacnet-types) & test(/^(durable|sync)::tests::/))
  | (package(bacnet-router-core) & test(/^a_panicking_(expiry|purge)_callback_/))
'

package_args=()
for crate in "${crates[@]}"; do package_args+=(-p "$crate"); done
runner=$(cd "$(dirname "$0")" && pwd)/wasi-runner.mjs
export CARGO_TARGET_WASM32_WASIP1_RUNNER="node --no-warnings $runner"
# Each test loads its whole program, and debug info is most of a program's size.
export CARGO_PROFILE_DEV_DEBUG=0
cargo nextest run --locked --target wasm32-wasip1 --profile ci "${package_args[@]}" \
  --ignore-default-filter -E "not ($unsupported)" "$@"
