#!/usr/bin/env bash
# Prints the cargo arguments that build and test one group of the workspace's
# packages. Usage:
#
#   native-test-group.sh apps|crates FEATURES
#   native-test-group.sh hunt-requests|hunt-links|hunt-commands|hunt-rest FEATURES
#
# FEATURES is the --features list of a whole-workspace run. `apps` and `crates`
# are the halves native-tests.yml gives a job each per platform; the `hunt-`
# groups are the quarters flake-hunt.yml stresses in turn, one a night. The
# lists below are picked so that the groups of a set take about as long, and
# the last group of a set is every workspace member the others don't name, so
# a new crate is always in one of them. The PyO3 crate, rusty-bacnet, is in
# none: the Python jobs test it.
#
# The arguments name every feature each package has when cargo resolves the
# whole workspace, with those another package turns on. Selecting packages alone
# would lose them, and with them the tests they gate (ten of bacnet-ops's need
# sc-tls, which bacnet-cli turns on). test-native-test-group.sh checks this.
set -euo pipefail

apps="bacnet-cli bacnet-endpoint bacnet-integration-tests bacnet-mcp bacnet-server bacnet-tool"
requests="bacnet-client bacnet-endpoint bacnet-network bacnet-server"
links="bacnet-integration-tests bacnet-mcp bacnet-ops bacnet-tool bacnet-transport"
commands="bacnet-benchmarks bacnet-cli"

group=${1:-} features=${2:-}
# `named` is the packages the group's list names, or, for the last group of a
# set, those it leaves to the others.
last=false
case "$group" in
  apps) named=$apps ;;
  crates) named=$apps last=true ;;
  hunt-requests) named=$requests ;;
  hunt-links) named=$links ;;
  hunt-commands) named=$commands ;;
  hunt-rest) named="$requests $links $commands" last=true ;;
  *) echo "usage: native-test-group.sh apps|crates|hunt-requests|hunt-links|hunt-commands|hunt-rest FEATURES" >&2; exit 2 ;;
esac
named=" $named "
[ -n "$features" ] || { echo "error: no feature list" >&2; exit 2; }

cd "$(dirname "$0")/../.."
# One `name version (path)|feature,feature` line per member.
members=$(cargo tree --workspace --exclude rusty-bacnet --locked --depth 0 --prefix none \
  --format '{p}|{f}' --features "$features")

packages="" enabled=""
while IFS='|' read -r package list; do
  [ -n "$package" ] || continue
  name=${package%% *}
  # A name found is taken off the list, so what is left is no package's.
  found=false
  case "$named" in *" $name "*) found=true; named=${named/ $name / } ;; esac
  [ "$found" != "$last" ] || continue
  packages="$packages -p $name"
  list=${list%% *} # cargo marks a repeated package with (*)
  [ -z "$list" ] || enabled="$enabled,$name/${list//,/,$name/}"
done <<<"$members"
[ -z "${named// /}" ] || { echo "error: not in the workspace:$named" >&2; exit 1; }
echo "--features ${enabled#,}$packages"
