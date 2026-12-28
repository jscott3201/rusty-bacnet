#!/usr/bin/env bash
# Fetch the C bacnet-stack at the pinned commit, build its example server,
# start it on loopback, and run the probe (probe.rs here) against it. Exits
# non-zero when a case fails, and removes everything it made. A manual check
# (#3263): on GitHub only the workflow_dispatch workflow
# .github/workflows/interop-bacnet-stack.yml runs it. See README.md here.
set -euo pipefail

url=https://github.com/bacnet-stack/bacnet-stack
# On the branch feature/bacnet-segementation-for-large-replies, 2025-11-18.
# Neither master nor a release can send an answer in segments (#3263).
pin=d34782cc03c97a3fbccb47f103f8edfa25f4244f
device=1234

case $(uname -s) in
  Linux) loopback=lo ;;
  Darwin) loopback=lo0 ;;
  *)
    echo "error: this check runs on Linux and macOS" >&2
    exit 2
    ;;
esac
for tool in git cmake cc python3 cargo; do
  if ! command -v "$tool" >/dev/null; then
    echo "error: this check needs $tool" >&2
    exit 2
  fi
done

cd "$(dirname "$0")/../../.."

# With an exported GIT_DIR, as a git hook has one, the commands below would
# work on the caller's repository instead of the script's own.
git_variables=$(git rev-parse --local-env-vars)
for name in $git_variables; do
  unset "$name"
done

work=$(mktemp -d "${TMPDIR:-/tmp}/bacnet-stack.XXXXXX")
server=
cleanup() {
  status=$?
  trap - EXIT
  if [ -n "$server" ]; then
    kill "$server" 2>/dev/null || true
    wait "$server" 2>/dev/null || true
  fi
  if [ "$status" -ne 0 ] && [ -s "$work/log" ]; then
    echo "--- the end of the last step's log" >&2
    tail -n 20 "$work/log" >&2
  fi
  rm -rf "$work"
  exit "$status"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

echo "--- fetch $pin"
git init --quiet "$work/src"
if ! git -C "$work/src" fetch --quiet --depth 1 "$url" "$pin"; then
  echo "error: can't fetch the pinned commit; if it is gone, say so on #3263" >&2
  exit 1
fi
git -C "$work/src" checkout --quiet --detach FETCH_HEAD
fetched=$(git -C "$work/src" rev-parse HEAD)
if [ "$fetched" != "$pin" ]; then
  echo "error: fetched $fetched, which is not the pinned commit" >&2
  exit 1
fi

echo "--- build its server"
# It sends an answer in at most 32 segments by default, and the first window
# of 32 to fill after segment 0 needs 33. 44 is enough for the 41 of the largest
# answer here, and the most whose buffer size still fits the server's 16 bits.
cmake -S "$work/src" -B "$work/build" \
  -DCMAKE_C_FLAGS=-DBACNET_MAX_SEGMENTS_ACCEPTED=44 \
  -DBACNET_SEGMENTATION_ENABLED=ON -DBACDL_BIP=ON \
  -DBACDL_BIP6=OFF -DBACDL_ZIGBEE=OFF -DBACDL_MSTP=OFF >"$work/log" 2>&1
cmake --build "$work/build" --target server >"$work/log" 2>&1
: >"$work/log"

echo "--- build the probe"
probe=(--locked -p bacnet-integration-tests --example interop-bacnet-stack)
cargo build "${probe[@]}"

# The server shares its port with SO_REUSEADDR, so it wouldn't notice one in
# use: ask the system for a free one.
port=$(python3 -I -c '
import socket
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as free:
    free.bind(("", 0))
    print(free.getsockname()[1])')
# No other variable: BACNET_* ones would change what the server does.
env -i BACNET_IFACE="$loopback" BACNET_IP_PORT="$port" \
  "$work/build/server" "$device" >"$work/log" 2>&1 &
server=$!

echo "--- probe"
echo "ours: $(git describe --always --dirty --abbrev=40 --exclude='*' 2>/dev/null || echo unknown), $(uname -sm)"
cargo run --quiet "${probe[@]}" -- "$port" "$device"
