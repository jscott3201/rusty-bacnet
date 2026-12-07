#!/usr/bin/env bash
# Clippy for the portable crates on WebAssembly, denying warnings, once per
# feature set, and a check of each build's dependency graph (#2995).
#
#   check-wasm.sh               for the default target below
#   check-wasm.sh <triple>...   for those targets; cargo checks them side by
#                               side, in one run per crate and feature set
#
# wasm32-unknown-unknown is a 32-bit target whose std is mostly stubs: its
# files, sockets and threads fail or panic at run time, and so does reading
# its clock. The cores take the time and their I/O from the caller, so they
# are the part of the stack a wasm host can run, and this keeps them
# building there. The lines are check-no-std.sh's, in its order, then the
# std builds of bacnet-time, bacnet-types, bacnet-encoding, bacnet-services,
# bacnet-objects and bacnet-device-core: hosted 32-bit builds, which bare
# metal never compiles. Only lib targets build: tests and their
# dev-dependencies need what this target lacks. The target needs only
# `rustup target add`, since clippy doesn't link.
#
# The graph checks read `cargo tree` for each crate, feature set and target.
# A library may not choose for the program that links it. getrandom's wasm
# backend is that program's choice, so no getrandom with its `wasm_js`
# feature (or 0.2's `js`) on, and nothing that binds the build to a
# JavaScript host (wasm-bindgen, js-sys). Nor may it choose atomics, as in
# check-no-std.sh: no portable-atomic or critical-section, and no bytes with
# extra-platforms. Nothing here sets RUSTFLAGS, so no getrandom_backend cfg
# either. check-no-std.sh checks the no_std lines' graphs for std on bare
# metal; this script doesn't repeat that.
#
# The crates in `not_yet` don't build for wasm32-unknown-unknown yet, each
# for the reason given. The script names them rather than passing them over
# in silence; move a crate into `checks` once it builds.
#
# To cover another crate or feature set, add a line to `checks`: a new
# portable crate gets here the lines it gets in check-no-std.sh. The script
# fails, before it builds anything, while check-no-std.sh has a line that
# `checks` lacks and whose crate isn't in `not_yet`.
set -euo pipefail

# One line each: the crate, then its features as a comma-separated list, or
# `-` for none. Every line builds with --no-default-features.
checks=(
  # check-no-std.sh's lines.
  "bacnet-time -"
  "bacnet-npdu -"
  "bacnet-mstp-codec -"
  "bacnet-mstp-codec alloc"
  "bacnet-mstp-codec heapless"
  "bacnet-mstp-codec bytes,heapless"
  "bacnet-mstp-codec crc32k-table"
  "bacnet-mstp-core -"
  "bacnet-mstp-core alloc"
  "bacnet-bip-codec -"
  "bacnet-bip-codec alloc"
  "bacnet-bip-codec heapless"
  "bacnet-bip-codec bytes,heapless"
  "bacnet-bip-core -"
  "bacnet-router-core -"
  "bacnet-router-core bip"
  "bacnet-router-core mstp"
  "bacnet-router-core bip,mstp"
  "bacnet-types -"
  "bacnet-types alloc"
  "bacnet-types qudt"
  "bacnet-types serde"
  "bacnet-encoding -"
  "bacnet-encoding heapless"
  "bacnet-encoding alloc"
  "bacnet-encoding alloc,heapless"
  "bacnet-services -"
  "bacnet-services alloc"
  "bacnet-objects alloc"
  "bacnet-objects alloc,durable-writes"
  "bacnet-objects alloc,event-reporting"
  "bacnet-objects alloc,event-reporting,durable-writes"
  "bacnet-objects alloc,zone-writes"
  "bacnet-objects alloc,event-reporting,durable-writes,zone-writes"
  "bacnet-device-core alloc"
  "bacnet-device-core alloc,structured-writes"
  "bacnet-device-core alloc,cov-multiple"
  "bacnet-device-core alloc,event-reporting"
  "bacnet-device-core alloc,event-enrollment"
  "bacnet-device-core alloc,zone-writes"
  "bacnet-device-core alloc,structured-writes,cov-multiple,event-reporting,event-enrollment,zone-writes,test-support"
  # The std builds. bacnet-objects' and bacnet-device-core's std turn on
  # their capability features.
  "bacnet-time std"
  "bacnet-types std"
  "bacnet-types std,serde,qudt"
  "bacnet-encoding std"
  "bacnet-encoding std,heapless"
  "bacnet-services std"
  "bacnet-objects std"
  "bacnet-device-core std"
)
# The crates above the cores that don't build for wasm32-unknown-unknown
# yet, each with its reason: `crate: reason`.
not_yet=(
  "bacnet-transport: Tokio's net feature, whose mio has no backend for this target; socket2, which has none either; and getrandom, whose backend here only the final program may choose"
  "bacnet-network: Tokio's net feature, and bacnet-transport"
  "bacnet-endpoint-core: Tokio's net feature, and bacnet-transport"
  "bacnet-client: bacnet-transport"
  "bacnet-server: bacnet-transport"
  "bacnet-endpoint: bacnet-transport"
  "bacnet-ops: bacnet-transport"
  "bacnet-tool: bacnet-transport"
)
default_targets=(wasm32-unknown-unknown)

# One line per package of the graph for <cargo tree args...>: `name vX.Y.Z
# [feature,...]`. Proc macros run on the host, so they're left out.
graph() {
  cargo tree --locked "$@" -e normal,no-proc-macro --prefix none --format '{p} [{f}]'
}

# Fails if <tree>, the graph of <crate> with <features> on <target>, makes a
# choice that only the final program may make: a getrandom backend, a
# JavaScript host, or an atomics backend.
check_backend() {
  local crate=$1 features=$2 triple=$3 tree=$4 bad
  bad=$(grep -E \
    -e "^getrandom v.*\[([^]]*,)?(wasm_js|js)(,[^]]*)?\]$" \
    -e "^(wasm-bindgen|js-sys|portable-atomic|critical-section) v" \
    -e "^bytes v.*\[([^]]*,)?extra-platforms(,[^]]*)?\]$" \
    <<<"$tree" || true)
  if [ -n "$bad" ]; then
    echo "error: $crate (features: $features; $triple) chooses for the program that links it:" \
      "only that program may turn on getrandom's wasm_js (or js) feature, bring in wasm-bindgen," \
      "js-sys, portable-atomic or critical-section, or turn on bytes' extra-platforms feature:" >&2
    sort -u <<<"$bad" >&2
    return 1
  fi
}

# check-no-std.sh's lines, each of which `checks` holds too unless its crate
# is in `not_yet`.
no_std_lines=$(sed -n '/^checks=(/,/^)/s/^  "\(.*\)"$/\1/p' "$(dirname "$0")/check-no-std.sh")
[ -n "$no_std_lines" ] || { echo "error: found no checks in check-no-std.sh" >&2; exit 1; }
ours=$(printf '%s\n' "${checks[@]}")
missing=
while read -r line; do
  case " ${not_yet[*]} " in *" ${line%% *}:"*) continue ;; esac
  grep -qxF "$line" <<<"$ours" || missing+="  $line"$'\n'
done <<<"$no_std_lines"
if [ -n "$missing" ]; then
  echo "error: check-no-std.sh checks these and this script doesn't; add them to checks:" >&2
  printf '%s' "$missing" >&2
  exit 1
fi

if [ $# -gt 0 ]; then targets=("$@"); else targets=("${default_targets[@]}"); fi
for triple in "${targets[@]}"; do
  case $triple in -*|'') echo "usage: $0 [<target triple>...]" >&2; exit 2 ;; esac
done

if command -v rustup >/dev/null; then
  installed=$(rustup target list --installed)
  for triple in "${targets[@]}"; do
    grep -qxF "$triple" <<<"$installed" \
      || { echo "error: target $triple is not installed; rustup target add $triple" >&2; exit 1; }
  done
fi

for check in "${checks[@]}"; do
  read -r crate features <<<"$check"
  feature_args=(--no-default-features)
  [ "$features" = - ] || feature_args+=(--features "$features")
  target_args=()
  for triple in "${targets[@]}"; do
    tree=$(graph -p "$crate" "${feature_args[@]}" --target "$triple")
    check_backend "$crate" "$features" "$triple" "$tree"
    target_args+=(--target "$triple")
  done
  echo "==> $crate (features: $features; ${targets[*]})"
  cargo clippy -p "$crate" --locked "${feature_args[@]}" "${target_args[@]}" -- -D warnings
done

for entry in "${not_yet[@]}"; do
  echo "==> ${entry%%:*}: not checked; on wasm32-unknown-unknown it needs${entry#*:}"
done
