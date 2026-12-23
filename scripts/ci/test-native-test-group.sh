#!/usr/bin/env bash
# Checks native-test-group.sh: each set of its groups (the native tests' and
# the flake hunt's) holds every workspace member but rusty-bacnet once, and
# each member resolves to the same features in its group as in a
# whole-workspace run, so splitting the tests loses none.
set -euo pipefail

cd "$(dirname "$0")/../.."
features=$(sed -n 's/^features=//p' scripts/ci/local-macos.sh)
[ -n "$features" ] || { echo "error: no features= line in local-macos.sh" >&2; exit 1; }

resolve() {
  cargo tree --locked --depth 0 --prefix none --format '{p}|{f}' "$@" | sed -e '/^$/d' -e 's/ (\*)$//'
}

whole=$(resolve --workspace --exclude rusty-bacnet --features "$features" | sort)
for set in "apps crates" "hunt-requests hunt-links hunt-commands hunt-rest"; do
  split=$(
    for group in $set; do
      args=$(bash scripts/ci/native-test-group.sh "$group" "$features")
      read -ra args <<<"$args"
      resolve "${args[@]}"
    done | sort
  )
  if ! diff <(echo "$whole") <(echo "$split"); then
    echo "error: the test groups $set (>) don't match the workspace (<)" >&2
    exit 1
  fi
done
for args in "" "other $features" "apps"; do
  # shellcheck disable=SC2086
  if bash scripts/ci/native-test-group.sh $args >/dev/null 2>&1; then
    echo "error: native-test-group.sh accepted: '$args'" >&2
    exit 1
  fi
done
echo "OK: each set of test groups holds all $(wc -l <<<"$whole" | tr -d ' ') packages, with the workspace's features."
