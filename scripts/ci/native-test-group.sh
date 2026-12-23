#!/usr/bin/env bash
# Prints the cargo arguments that build and test one half of the workspace for
# native-tests.yml, which gives each half a job of its own per platform. Usage:
#
#   native-test-group.sh apps|crates FEATURES
#
# FEATURES is the --features list of a whole-workspace run. `apps` is the
# packages listed below, picked so that the halves take about as long; `crates`
# is every other workspace member, so a new crate is always in one of them. The
# PyO3 crate, rusty-bacnet, is in neither: the Lint and Python job tests it.
#
# The arguments name every feature each package has when cargo resolves the
# whole workspace, with those another package turns on. Selecting packages alone
# would lose them, and with them the tests they gate (ten of bacnet-ops's need
# sc-tls, which bacnet-cli turns on). test-native-test-group.sh checks this.
set -euo pipefail

apps=" bacnet-cli bacnet-endpoint bacnet-integration-tests bacnet-mcp bacnet-server bacnet-tool "

group=${1:-} features=${2:-}
case "$group" in
  apps | crates) ;;
  *) echo "usage: native-test-group.sh apps|crates FEATURES" >&2; exit 2 ;;
esac
[ -n "$features" ] || { echo "error: no feature list" >&2; exit 2; }

cd "$(dirname "$0")/../.."
# One `name version (path)|feature,feature` line per member.
members=$(cargo tree --workspace --exclude rusty-bacnet --locked --depth 0 --prefix none \
  --format '{p}|{f}' --features "$features")

packages="" enabled=""
while IFS='|' read -r package list; do
  [ -n "$package" ] || continue
  name=${package%% *}
  in=crates
  case "$apps" in *" $name "*) in=apps; apps=${apps/ $name / } ;; esac
  [ "$in" = "$group" ] || continue
  packages="$packages -p $name"
  list=${list%% *} # cargo marks a repeated package with (*)
  [ -z "$list" ] || enabled="$enabled,$name/${list//,/,$name/}"
done <<<"$members"
[ -z "${apps// /}" ] || { echo "error: not in the workspace:$apps" >&2; exit 1; }
echo "--features ${enabled#,}$packages"
