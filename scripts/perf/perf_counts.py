#!/usr/bin/env python3
"""Runs the counting harness's matrix in Docker and applies its gates
(Benchmarks.md section 10.4; the rules are in count_analysis.py).

  perf_counts.py run --baseline REF --candidate REF [options]   # A, A' and B
  perf_counts.py run --noise REF [options]                      # A and A'
  perf_counts.py run --baseline v0.13.0 --candidate REF --baseline-compat v013 --workloads codec
  perf_counts.py run --baseline REF --candidate REF --aim none --allow rpm/ct:21   # an attributed rise
  perf_counts.py analyze OUT [--aim rp,... | --aim none] [--allow ROW:BOUND,...]
  perf_counts.py attribute OUT [--workload rp] [--runtime ct]   # calls first

Each workload and runtime is a row. Its figure is the median, over six
ordinals per build, of the instructions per request (per iteration for a
codec workload) without the allocators' work; its noise floor is the range
(highest minus lowest) of the twelve values of the baseline's two builds,
A and A'. A row aimed at must fall by at least 100 instructions per
request (round trips) and by more than three floors, every A and B pair
lower; any other row may rise by no more than its floor; no row may add
more than 0.01 allocation calls per request. `--aim none` is the
no-regression check: no row is aimed at, so it is accepted when no row
rises above its noise floor and no allocation calls are added.

`--allow ROW:BOUND[,ROW:BOUND]` is the override for a rise that `attribute`
has explained and the PR accepts without a code fix (#2591): a named row
that isn't aimed at passes a rise above its floor up to BOUND instructions
per request. Rows not named are judged as always, a named row that passed
anyway reports the override as unused, and allocation calls are never
covered. The summary says "Accepted with override" and lists each
override's row, bound, rise and floor. An unknown row, an aimed row, a
repeated row or a bound that isn't a number above zero stops the run
before any build.

`run`:
1. builds the image from scripts/perf/Dockerfile (tag rb-perf-counts:<hash
   of the Dockerfile and its build arguments>) unless it exists, and records
   its libc6, valgrind and gcc package versions;
2. exports each ref with `git archive` into OUT/trees/<label>, and replaces
   its benchmarks/counts/ with one harness (the candidate's, or --harness);
   with --baseline-compat NAME, the baseline trees (A and A') get the
   harness's compat/NAME_setup.rs as src/setup.rs, for a baseline whose
   setup API predates the harness's; in each tree, `cargo update
   --workspace` refreshes only the stack's path packages in the harness
   lock, and the run stops if any third-party package would be added or
   change version (one the tree no longer uses may drop out; the manifest
   records it);
3. builds each tree in a fresh Docker volume at the same paths (/wt, /target)
   with --locked and CARGO_INCREMENTAL=0; a comparison builds the baseline
   twice (A and A'), so its noise floor comes from the same matrix;
4. runs each workload and runtime in the order A B A' A' B A (A A' A' A for
   a noise run), --blocks times, each position at the short and the long
   loop length under callgrind; every run first checks its binary's SHA-256
   and runs without a network, with the glibc allocator settings and the
   harness's hash seed (--hash-seed, #2591) in its environment, and records
   its total, the harness's counting allocator's share, the system
   allocator's (#2555) and whether the harness fixed its hash-map keys;
5. writes callgrind_annotate's per-function view of every run, then
   analyzes: OUT/summary.json, OUT/summary.md (the verdict table),
   OUT/profiles/*.md (per-function and per-line slopes) and OUT/items.md;
6. removes the volumes and trees (unless --keep).

A comparison exits 1 when it isn't accepted, 2 on a usage error; any run
exits 3 when a tree doesn't build the node binary (below). A run of fewer
round trips than rp, wp and rpm on both runtimes judges its rows but isn't
accepted, however they come out; its summary says so.

Node round trips (#2617): `--workloads node` (or node-rp, node-wp,
node-rpm) adds rows for the same requests between two nodes, the harness's
`node-counts` binary. `all` leaves them out: it is rp, wp, rpm and the
codec workloads, as before them, so its run time and its older baselines
stay as they were. The node binary builds only with the harness's `node`
feature, so step 3 builds it, in a second `cargo build`, only for these
workloads, and the `counts` and `codec-counts` binaries are the same with
or without it. Both trees then need the node's seats, and the harness its
node binary (from #2617 on): a harness without it stops the run before any
tree builds, and a tree whose node binary doesn't build (one from before
the seats) stops it at that build, with a line saying so (exit 3). A
comparison with node rows is accepted only with all six of them and all
six standalone ones; one planned without them says so in a warning before
it builds, then runs, since its rows are still judged.

Hash-map keys (#2591): `std` seeds each process's hash maps at random, and
the server's object map then probes more slots in about one process in
twelve, enough to set the ReadPropertyMultiple and WriteProperty floors
anywhere from 6 to 300 instructions per request. The harness fixes the
keys from --hash-seed (default 1) in every run, through the `getrandom`
that `std` lets a measurement put in place (benchmarks/counts/src/
hash_keys.rs); production builds are untouched. A harness from before
#2591, which an older candidate brings, can't, and each row says which
keys its runs had; a harness that should have fixed them and didn't stops
the run.

Quick mode (--noise-floors FILE) skips the A' build and takes the floors
from an earlier noise run on the same machine, with the same allocator
settings and hash seed; use it only for local iteration. The manifest
records which figure those floors are of, and both `run` and
`analyze` refuse floors of another (a noise run before #2555, or before its
fix round). `analyze` of a run recorded before then takes the system
allocator's share from the run's raw callgrind files. `attribute` marks the
system allocator's functions and lists them alone, with the block copies
and atomic helpers it calls: the share the gate leaves out.
"""

import argparse
import datetime
import gzip
import hashlib
import json
import re
import shlex
import shutil
import subprocess
import sys
import uuid
from pathlib import Path

import count_analysis as ca

REPO = Path(__file__).resolve().parents[2]
DOCKERFILE = REPO / "scripts/perf/Dockerfile"
HARNESS_FILES = ("Cargo.toml", "Cargo.lock", "src")
# What `cargo build --bins` builds in every tree, and the node round trips'
# binary (#2617), built with the harness's `node` feature only when they run.
BINARIES = ("counts", "codec-counts")
NODE_BINARY = "node-counts"
NODE_SOURCE = "src/bin/node_counts.rs"
# When the node binary doesn't build, the build script prints why it most
# likely didn't and exits NODE_BUILD_FAILED (beside a run's 97 for a binary
# whose hash changed); `main` then prints it again and exits NODE_BUILD_EXIT.
NODE_BUILD_FAILED = 96
NODE_BUILD_EXIT = 3
NODE_BUILD_HINT = (f"{NODE_BINARY} did not build: the tree predates the node seats (#2617), or the node harness "
                   "does not compile against it; node rows need both trees from after the seats")
VALGRIND = ["valgrind", "--tool=callgrind", "--compress-pos=no"]
# The glibc allocator settings every counted run uses (#2314; Benchmarks.md
# section 10.4). A per-thread cache of 32 chunks per size, not 7, and fixed
# mmap, trim and top-pad thresholds, not glibc's adaptive ones: with the
# defaults, which free chunk a request finds depends on how the tasks
# interleaved, and two builds of one commit differed by up to 978
# instructions per ReadPropertyMultiple. With these the range is about 30,
# and the ReadProperty slope is unchanged.
GLIBC_TUNABLES = ":".join([
    "glibc.malloc.tcache_count=32",
    "glibc.malloc.mmap_threshold=1048576",
    "glibc.malloc.trim_threshold=1048576",
    "glibc.malloc.top_pad=1048576",
])


# The harness's hash-seed variable (benchmarks/counts/src/hash_keys.rs) and
# the seed every counted run gets unless --hash-seed says otherwise (#2591).
# Any fixed seed makes A, A' and B probe their maps alike; another seed can
# move a row's absolute count by a few dozen instructions per request.
HASH_SEED_VAR = "BACNET_COUNTS_HASH_SEED"
HASH_SEED = "1"


def log(*parts):
    print(*parts, flush=True)


def sh(command, **kwargs):
    return subprocess.run(command, check=True, text=True, **kwargs)


def out_of(command):
    return sh(command, stdout=subprocess.PIPE).stdout.strip()


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat()


# ---------------------------------------------------------------- inputs


def image_build_args():
    pins = {}
    for line in (REPO / ".github/ci-pins.env").read_text().splitlines():
        if "=" in line and not line.startswith("#"):
            key, _, value = line.partition("=")
            pins[key] = value
    channel = None
    for line in (REPO / "rust-toolchain.toml").read_text().splitlines():
        if line.startswith("channel = "):
            channel = line.split('"')[1]
    return {
        "RUSTUP_VERSION": pins["RUSTUP_VERSION"],
        "RUSTUP_AARCH64_SHA256": pins["RUSTUP_AARCH64_SHA256"],
        "RUST_TOOLCHAIN": channel,
    }


def ensure_image(tag=None):
    args = image_build_args()
    digest = hashlib.sha256(DOCKERFILE.read_bytes() + json.dumps(args, sort_keys=True).encode()).hexdigest()
    tag = tag or f"rb-perf-counts:{digest[:12]}"
    probe = subprocess.run(["docker", "image", "inspect", tag], capture_output=True)
    if probe.returncode != 0:
        log("BUILD IMAGE", tag)
        command = ["docker", "build", "--platform", "linux/arm64", "-t", tag, "-f", str(DOCKERFILE)]
        for key, value in args.items():
            command += ["--build-arg", f"{key}={value}"]
        sh(command + [str(DOCKERFILE.parent)])
    image_id = out_of(["docker", "image", "inspect", tag, "--format", "{{.Id}}"])
    packages = out_of(["docker", "run", "--rm", "--network", "none", image_id,
                       "dpkg-query", "-W", "-f", "${Package} ${Version}\\n", "libc6", "valgrind", "gcc"])
    return {"tag": tag, "id": image_id, "build_args": args, "dockerfile_sha256": sha256(DOCKERFILE),
            "packages": dict(line.split(" ", 1) for line in packages.splitlines() if " " in line)}


def resolve(ref):
    return out_of(["git", "-C", str(REPO), "rev-parse", "--verify", f"{ref}^{{commit}}"])


def export_tree(sha, dest):
    dest.mkdir(parents=True)
    archive = subprocess.Popen(["git", "-C", str(REPO), "archive", "--format=tar", sha], stdout=subprocess.PIPE)
    sh(["tar", "-x", "-C", str(dest)], stdin=archive.stdout)
    if archive.wait() != 0:
        raise RuntimeError(f"git archive {sha} failed")


def harness_hashes(directory):
    out = {}
    for path in sorted(directory.rglob("*")):
        if path.is_file() and "target" not in path.relative_to(directory).parts:
            out[str(path.relative_to(directory))] = sha256(path)
    return out


def install_harness(source, tree):
    target = tree / "benchmarks/counts"
    if target.exists():
        shutil.rmtree(target)
    target.mkdir(parents=True)
    for name in HARNESS_FILES:
        path = source / name
        if path.is_dir():
            shutil.copytree(path, target / name)
        else:
            shutil.copy2(path, target / name)
    return harness_hashes(target)


def compat_setup(harness, name):
    """The harness's compat/NAME_setup.rs, or a ValueError naming the ones
    there are."""
    path = harness / "compat" / f"{name}_setup.rs"
    if not path.is_file():
        known = sorted(p.name.removesuffix("_setup.rs") for p in (harness / "compat").glob("*_setup.rs"))
        raise ValueError(f"no compat setup {name!r} in {harness / 'compat'} (have {known})")
    return path


def install_compat(harness, name, manifest):
    """Puts compat/NAME_setup.rs in place of src/setup.rs in the baseline
    trees (A and A') only, never the candidate's, and records its hash with
    them. A compat setup only lets the older tree compile: `plan` allows it
    with codec workloads alone, whose binary never calls the setup."""
    source = compat_setup(harness, name)
    for label in ("A", "P"):
        variant = manifest["variants"].get(label)
        if variant is not None:
            shutil.copy2(source, Path(variant["root"]) / "benchmarks/counts/src/setup.rs")
            variant["setup_compat"] = {"name": name, "sha256": sha256(source)}


# ---------------------------------------------------------------- docker


def third_party(lock_text):
    """{(name, version, source)} of the registry packages in a Cargo.lock."""
    out = set()
    for block in lock_text.split("[[package]]")[1:]:
        fields = dict(re.findall(r'^(name|version|source) = "([^"]*)"', block, re.M))
        if "source" in fields:
            out.add((fields["name"], fields["version"], fields["source"]))
    return out


def lock_drift(before, after):
    """The registry packages a lock refresh added (or moved to another
    version), and those it only dropped, as sorted lists."""
    old, new = third_party(before), third_party(after)
    added = sorted(new - old)
    changed = {name for name, _version, _source in added}
    dropped = sorted(p for p in old - new if p[0] not in changed)
    return added, dropped


def refresh_lock(image, variant, registry):
    """Re-resolves the tree's path packages in its copy of the harness lock
    and refuses any third-party package added or at another version, so
    both trees build the same third-party versions. A package the tree no
    longer uses drops out of its lock; that's recorded, since it can't
    change what the trees share (an older baseline, #1979 S1)."""
    lock = Path(variant["root"]) / "benchmarks/counts/Cargo.lock"
    before = lock.read_text()
    sh([
        "docker", "run", "--rm", "-v", f"{variant['root']}:/wt", "-v", f"{registry}:/opt/cargo/registry",
        image["id"], "sh", "-c", "cd /wt/benchmarks/counts && cargo update --workspace --quiet",
    ])
    after = lock.read_text()
    added, dropped = lock_drift(before, after)
    if added:
        raise RuntimeError(
            f"{variant['label']}: refreshing the harness lock for {variant['sha'][:12]} would add or change "
            f"third-party packages ({added}); update benchmarks/counts/Cargo.lock so it serves both trees"
        )
    variant["lock_dropped"] = [f"{name} {version}" for name, version, _source in dropped]
    variant["lock_sha256"] = sha256(lock)
    variant["lock_refreshed"] = after != before


def binaries_for(workloads):
    """The binaries a run of `workloads` builds and hashes."""
    return BINARIES + ((NODE_BINARY,) if any(w in ca.NODE for w in workloads) else ())


def build_script(binaries):
    """The build each tree gets, under `set -e`: every binary without
    features, then the node binary with the `node` feature when it is among
    `binaries`. The second build makes only that binary, so it leaves the
    first build's binaries as they were. When it fails, the script prints
    NODE_BUILD_HINT and exits NODE_BUILD_FAILED."""
    node = (
        f"cargo build --release --locked --features node --bin {NODE_BINARY} "
        f"|| {{ echo {shlex.quote(NODE_BUILD_HINT)} >&2; exit {NODE_BUILD_FAILED}; }}; "
    )
    return (
        "set -e; cd /wt/benchmarks/counts; rustc -vV; "
        "cargo build --release --locked --bins; "
        + (node if NODE_BINARY in binaries else "")
        + "cd /target/release && sha256sum " + " ".join(binaries)
    )


def check_harness(files, workloads):
    """Node workloads need a harness with the node binary (#2617): one from
    before it would build every tree and then fail at the first node run."""
    node = [w for w in workloads if w in ca.NODE]
    if node and NODE_SOURCE not in files:
        raise ValueError(f"the harness has no {NODE_SOURCE}, so it can't run {', '.join(node)}; count them with a "
                         "harness from #2617 on (--harness, or the workflow's harness: workflow), in trees that "
                         "have the node's seats")


class NodeBuildError(RuntimeError):
    """A tree that didn't build the node binary (#2617): `main` prints it
    and exits NODE_BUILD_EXIT."""


def build_variant(image, variant, registry, binaries=BINARIES):
    """Builds the harness in a fresh volume; returns the binaries' hashes."""
    sh(["docker", "volume", "create", variant["volume"]], stdout=subprocess.DEVNULL)
    script = build_script(binaries)
    try:
        result = sh(
            [
                "docker", "run", "--rm",
                "-v", f"{variant['root']}:/wt:ro",
                "-v", f"{variant['volume']}:/target",
                "-v", f"{registry}:/opt/cargo/registry",
                "-e", "CARGO_TARGET_DIR=/target", "-e", "CARGO_INCREMENTAL=0",
                image["id"], "sh", "-c", script,
            ],
            stdout=subprocess.PIPE,
        ).stdout
    except subprocess.CalledProcessError as error:
        if NODE_BINARY in binaries and error.returncode == NODE_BUILD_FAILED:
            raise NodeBuildError(f"{variant['label']} ({variant['ref']}, {variant['sha'][:12]}): "
                                 f"{NODE_BUILD_HINT}") from error
        raise
    hashes, rustc = build_output(result, binaries)
    if rustc:
        variant["rustc"] = rustc
    if set(hashes) != set(binaries):
        raise RuntimeError(f"build of {variant['label']} reported no hashes for {sorted(set(binaries) - set(hashes))}")
    return hashes


def build_output(text, binaries):
    """The hashes `sha256sum` printed for `binaries`, and rustc's release."""
    hashes, rustc = {}, None
    for line in text.splitlines():
        parts = line.split()
        if len(parts) == 2 and parts[1] in binaries:
            hashes[parts[1]] = parts[0]
        elif line.startswith("release:"):
            rustc = line.split()[1]
    return hashes, rustc


def run_command(image, variant, raw, name, binary, args, environment=None, valgrind_extra=()):
    expected = variant["binaries"][binary]
    script = (
        f'test "$(sha256sum /target/release/{binary} | cut -d " " -f 1)" = "{expected}" '
        f"|| {{ echo 'binary hash mismatch' >&2; exit 97; }}; "
        f"{' '.join([*VALGRIND, *valgrind_extra])} --callgrind-out-file=/out/{name}.cg /target/release/{binary} {' '.join(args)}; "
        # Valgrind creates its output readable by its owner only, and in the
        # container that owner is root. Docker Desktop hides that; a Linux
        # runner then can't read the file, so open it up and keep the status.
        f'status=$?; chmod a+r /out/{name}.cg 2>/dev/null; exit "$status"'
    )
    env = [arg for key, value in sorted((environment or {}).items()) for arg in ("-e", f"{key}={value}")]
    return [
        "docker", "run", "--rm", "--network", "none", *env,
        "-v", f"{variant['volume']}:/target:ro", "-v", f"{raw}:/out",
        image["id"], "sh", "-c", script,
    ]


def workload_command(workload, runtime, n):
    if workload in ca.NODE:
        return NODE_BINARY, [workload, runtime, str(n)]
    if workload in ca.ROUND_TRIP:
        return "counts", [workload, runtime, str(n)]
    return "codec-counts", [workload, str(n)]


def run_matrix(manifest, out, save):
    raw = out / "raw"
    raw.mkdir(exist_ok=True)
    image = manifest["image"]
    order = list(manifest["order"])
    for workload in manifest["workloads"]:
        runtimes = manifest["runtimes"] if workload in ca.ROUND_TRIP else ["none"]
        for runtime in runtimes:
            counts = {label: 0 for label in manifest["variants"]}
            for position, label in enumerate(order, 1):
                counts[label] += 1
                variant = manifest["variants"][label]
                for n in ca.lengths(workload):
                    name = f"{workload}-{runtime}-{position:02}-{label}{counts[label]}-{n}"
                    binary, args = workload_command(workload, runtime, n)
                    record = {
                        "name": name, "workload": workload, "runtime": runtime, "position": position,
                        "label": label, "ordinal": counts[label], "n": n, "started": now(),
                    }
                    manifest["runs"].append(record)
                    command = run_command(image, variant, raw, name, binary, args, manifest.get("environment"))
                    with open(raw / f"{name}.out", "w") as stdout, open(raw / f"{name}.err", "w") as stderr:
                        status = subprocess.run(command, stdout=stdout, stderr=stderr).returncode
                    record.update(exit_code=status, ended=now())
                    if status:
                        save()
                        raise RuntimeError(f"{name} exited {status}; see {raw / (name + '.err')} (no retry)")
                    result = ca.parse_result((raw / f"{name}.err").read_text())
                    if (result["workload"], result["runtime"], result["n"]) != (workload, runtime, n):
                        raise RuntimeError(f"{name}: RESULT line doesn't match the run")
                    record.update(hash_keys=result["hash_keys"], hash_check=result["hash_check"])
                    check_hash_keys(manifest, record)
                    cg_text = (raw / f"{name}.cg").read_text()
                    files, object_edges = {}, {}
                    _lines, functions, edges = ca.parse_callgrind(cg_text, files, object_edges)
                    record.update(
                        instructions=ca.parse_summary(cg_text),
                        harness_ir=ca.harness_ir(functions, edges),
                        **ca.allocator_record(functions, files, edges, object_edges),
                        allocs=result["allocs"],
                        bytes=result["bytes"],
                    )
                    save()
                    ca.check_harness_ir(record)
                    ca.check_allocator_ir(record)
                    log("RUN", name, record["instructions"], record["allocator_ir"], record["allocs"], record["bytes"])


def check_hash_keys(manifest, record):
    """Stops a seeded matrix whose harness knows the seed (it reports its
    keys) but didn't fix them alike in every process: random keys mean
    `std` never asked the harness's `getrandom`, and a check value unlike
    the first run's means it drew the keys some other way (a toolchain
    whose `std` changed). Either would let the rows go back to per-process
    keys unnoticed. A harness from before #2591 (no `src/hash_keys.rs`)
    reports nothing, and its rows say so; one with the module that reports
    nothing stops too. The first run's check value goes into the manifest."""
    name, state, check = record["name"], record.get("hash_keys"), record.get("hash_check")
    source = "benchmarks/counts/src/hash_keys.rs"
    hooked = "src/hash_keys.rs" in ((manifest.get("harness") or {}).get("files") or {})
    if HASH_SEED_VAR not in (manifest.get("environment") or {}) or (state is None and not hooked):
        return
    if state is None:
        raise RuntimeError(f"{name}: the harness has {source} but its RESULT line reports no hash-map keys")
    if state != "fixed" or check is None:
        raise RuntimeError(f"{name}: the harness was given {HASH_SEED_VAR} but reports random hash-map keys, so std "
                           f"didn't take them from the harness's getrandom ({source})")
    first = manifest.setdefault("hash_check", check)
    if check != first:
        raise RuntimeError(f"{name}: hash-map keys check {check}, not the first run's {first}: the processes drew "
                           f"different keys from one seed, so std no longer takes them from the harness ({source})")


CALLER_DEPTH = 8


def caller_split(manifest, out):
    """Item 2a's semaphore cost by caller, per round trip and runtime, from an
    extra pair of build A runs with --separate-callers (not gated)."""
    raw = out / "raw"
    variant = manifest["variants"]["A"]
    result, md = {}, ["# Semaphore cost by caller (build A, self instructions per request)", ""]
    for workload in [w for w in manifest["workloads"] if w in ca.ROUND_TRIP]:
        for runtime in manifest["runtimes"]:
            split = {}
            for n in ca.lengths(workload):
                name = f"callers-{workload}-{runtime}-{n}"
                binary, args = workload_command(workload, runtime, n)
                command = run_command(manifest["image"], variant, raw, name, binary, args, manifest.get("environment"),
                                      (f"--separate-callers={CALLER_DEPTH}",))
                with open(raw / f"{name}.out", "w") as stdout, open(raw / f"{name}.err", "w") as stderr:
                    if subprocess.run(command, stdout=stdout, stderr=stderr).returncode:
                        raise RuntimeError(f"{name} failed; see {raw / (name + '.err')}")
                split[n] = ca.split_by_caller(ca.parse_callgrind((raw / f"{name}.cg").read_text())[1])
            short, long = ca.lengths(workload)
            groups = sorted(set(split[short]) | set(split[long]))
            per = {g: ca.slope(split[short].get(g, 0), split[long].get(g, 0), short, long) for g in groups}
            result[f"{workload}/{runtime}"] = per
            md += [f"## {workload} / {runtime}", "", ca.table(["Group", "Self instructions per request"], [
                [g, ca.fmt(v)] for g, v in sorted(per.items(), key=lambda kv: -kv[1])]), ""]
            log("CALLERS", workload, runtime, {g: round(v, 1) for g, v in per.items()})
    (out / "callers.md").write_text("\n".join(md) + "\n")
    (out / "callers.json").write_text(json.dumps(result, indent=2) + "\n")
    manifest["callers"] = result


def annotate(manifest, out):
    """callgrind_annotate's per-function self Ir for every run."""
    script = (
        "set -e; for f in /out/*.cg; do "
        'callgrind_annotate --auto=no --inclusive=no --threshold=100 "$f" > "${f%.cg}.sym.txt"; done'
    )
    sh(["docker", "run", "--rm", "--network", "none", "-v", f"{out / 'raw'}:/out", manifest["image"]["id"],
        "sh", "-c", script])


# ---------------------------------------------------------------- analysis


def write_profiles(manifest, out, summary):
    """Per-symbol and per-line slopes, and the #1978 items, per workload."""
    runs = [r for r in manifest["runs"] if r.get("instructions") is not None]
    raw = out / "raw"
    profiles = out / "profiles"
    profiles.mkdir(exist_ok=True)
    items_md = ["# #1978 items by self instructions per request (variant A)", ""]
    items_json = {}
    for workload, runtime in sorted({(r["workload"], r["runtime"]) for r in runs}):
        selected = [r for r in runs if (r["workload"], r["runtime"]) == (workload, runtime)]
        symbols, lines, calls = {}, {}, {}
        for run in selected:
            sym_path = raw / f"{run['name']}.sym.txt"
            if sym_path.exists():
                symbols[run["name"]] = ca.parse_annotate(sym_path.read_text())
            cg_text = read_cg(raw, run["name"])
            if cg_text is not None:
                line_costs, _functions, edges = ca.parse_callgrind(cg_text)
                lines[run["name"]] = line_costs
                calls[run["name"]] = ca.calls_in(edges)
        other = "B" if "B" in manifest["variants"] else "P"
        per = {}
        for label in ("A", other):
            per[label] = {
                "symbols": ca.symbol_slopes(symbols, selected, workload, runtime, label),
                "lines": ca.line_slopes(lines, selected, workload, runtime, label),
                "calls": ca.symbol_slopes(calls, selected, workload, runtime, label),
            }
        unit = "request" if workload in ca.ROUND_TRIP else "iteration"
        md = [f"# {workload} / {runtime}: self instructions per {unit}", ""]
        md += [f"Median slope over the ordinals; the second column is {ca.LABELS[other]}.",
               "Calls in counts calls from other functions (a recursion level calling itself isn't one).", ""]
        sym_a, sym_b = per["A"]["symbols"], per[other]["symbols"]
        top = sorted(sym_a, key=lambda s: -abs(sym_a[s]))[:60]
        md += ["## Functions (callgrind_annotate, hash suffixes stripped)", ""]
        md.append(ca.table(["A", "B", "B - A", "Calls in (A)", "Function"], [
            [ca.fmt(sym_a[s]), ca.fmt(sym_b.get(s, 0)), ca.fmt(sym_b.get(s, 0) - sym_a[s]),
             f"{per['A']['calls'].get(s, 0):.2f}", f"`{s[:160]}`"] for s in top]))
        moved = sorted(set(sym_a) | set(sym_b), key=lambda s: -abs(sym_b.get(s, 0) - sym_a.get(s, 0)))[:30]
        md += ["", "## Largest function changes, B - A", ""]
        md.append(ca.table(["A", "B", "B - A", "Function"], [
            [ca.fmt(sym_a.get(s, 0)), ca.fmt(sym_b.get(s, 0)), ca.fmt(sym_b.get(s, 0) - sym_a.get(s, 0)),
             f"`{s[:160]}`"] for s in moved]))
        line_a, line_b = per["A"]["lines"], per[other]["lines"]
        top_lines = sorted(line_a, key=lambda k: -abs(line_a[k]))[:60]
        md += ["", "## Source lines (line tables; inlined code counts at its own line)", ""]
        md.append(ca.table(["A", "B", "B - A", "File:line"], [
            [ca.fmt(line_a[k]), ca.fmt(line_b.get(k, 0)), ca.fmt(line_b.get(k, 0) - line_a[k]),
             f"`{short_path(k[0])}:{k[1]}`"] for k in top_lines]))
        (profiles / f"{workload}-{runtime}.md").write_text("\n".join(md) + "\n")
        if workload in ca.ROUND_TRIP:
            items = ca.item_costs(sym_a, line_a)
            items_json[f"{workload}/{runtime}"] = items
            items_md += [f"## {workload} / {runtime}", ""]
            ranked = sorted(items.items(), key=lambda kv: -kv[1]["by_symbol"])
            items_md.append(ca.table(["Item", "By function", "By source file", "What"], [
                [item, ca.fmt(v["by_symbol"]), ca.fmt(v["by_file"]), v["title"]] for item, v in ranked]))
            for item, v in ranked:
                items_md += ["", f"Item {item}, largest functions:", ""]
                items_md += [f"- {ca.fmt(cost)}: `{symbol[:150]}`" for symbol, cost in v["top_symbols"]]
            items_md.append("")
    (out / "items.md").write_text("\n".join(items_md) + "\n")
    (out / "items.json").write_text(json.dumps(items_json, indent=2) + "\n")


def attribute(out, workload, runtime, top=25, threshold=0.5):
    """Calls first, then self instructions: per-function changes per request
    between A and B (A and A' in a noise run), medians over the ordinals.
    Unchanged call counts with changed instructions point at codegen."""
    manifest = ca.load_json(out / "manifest.json")
    runs = [r for r in manifest["runs"] if (r["workload"], r["runtime"]) == (workload, runtime)
            and r.get("instructions") is not None]
    if not runs:
        raise ValueError(f"no runs of {workload}/{runtime} in {out}")
    other = "B" if "B" in manifest["variants"] else "P"
    selves, calls, part_calls, part_ir = {}, {}, {}, {}
    for run in runs:
        if run["label"] not in ("A", other):
            continue
        text = read_cg(out / "raw", run["name"])
        if text is None:
            raise ValueError(f"{run['name']}: no callgrind file")
        files, object_edges = {}, {}
        _lines, functions, edges = ca.parse_callgrind(text, files, object_edges)
        selves[run["name"]], calls[run["name"]] = functions, ca.calls_in(edges)
        record = ca.allocator_record(functions, files, edges, object_edges)
        part_calls[run["name"]] = {COPY_PART: record["allocator_copy_calls"]}
        part_ir[run["name"]] = {COPY_PART: record["allocator_copy_ir"], HELPER_PART: record["allocator_helpers_ir"]}
    parts = [ca.symbol_slopes(data, runs, workload, runtime, label)
             for label in ("A", other) for data in (part_calls, part_ir)]
    lines = []
    slopes = {}
    for title, data in (("Calls in per request", calls), ("Self instructions per request", selves)):
        a = ca.symbol_slopes(data, runs, workload, runtime, "A")
        b = ca.symbol_slopes(data, runs, workload, runtime, other)
        slopes[title] = (a, b)
        changes = ca.function_changes(a, b, threshold)
        lines += [f"## {title}, {workload}/{runtime}: {ca.LABELS[other]} - A "
                  f"(total over the {len(changes)} functions that moved by {threshold:g} or more: "
                  f"{sum(r[0] for r in changes):+.1f}; the largest {min(top, len(changes))} listed)", ""]
        lines.append(ca.table(["A", ca.LABELS[other], "Change", "Function"], [
            [f"{x:,.2f}", f"{y:,.2f}", f"{d:+,.2f}", function_cell(name)] for d, x, y, name in changes[:top]]))
        lines.append("")
    lines += allocator_attribution(*slopes["Calls in per request"], *slopes["Self instructions per request"],
                                   workload, runtime, other, *parts)
    text = "\n".join(lines)
    print(text)
    return text


def function_cell(name):
    """A function in the attribution tables; the system allocator's are
    marked, since the gated figure leaves them out (#2555)."""
    return f"`{name[:150]}`" + (" (allocator)" if ca.ALLOCATOR_RE.match(name) else "")


# The allocator's share that isn't a function's self cost (count_analysis.py).
COPY_PART = "block copies: memcpy/memmove called by _int_malloc and _int_realloc"
HELPER_PART = "atomic helpers: libc's __aarch64_* called by the allocator's functions"


def allocator_attribution(calls_a, calls_b, self_a, self_b, workload, runtime, other,
                          part_calls_a=None, part_ir_a=None, part_calls_b=None, part_ir_b=None):
    """The system allocator's share alone: every function of it that ran,
    with its calls in and self instructions per request, then the block
    copies and atomic helpers it calls (inclusive instructions per request),
    and the total the gated figure leaves out (#2555)."""
    names = sorted({f for f in set(self_a) | set(self_b) if ca.ALLOCATOR_RE.match(f)},
                   key=lambda f: (-abs(self_b.get(f, 0.0) - self_a.get(f, 0.0)), f))
    part_calls_a, part_ir_a = part_calls_a or {}, part_ir_a or {}
    part_calls_b, part_ir_b = part_calls_b or {}, part_ir_b or {}
    parts = [p for p in (COPY_PART, HELPER_PART) if p in part_ir_a or p in part_ir_b]
    total_a = sum(self_a.get(f, 0.0) for f in names) + sum(part_ir_a.get(p, 0.0) for p in parts)
    total_b = sum(self_b.get(f, 0.0) for f in names) + sum(part_ir_b.get(p, 0.0) for p in parts)
    label = ca.LABELS[other]
    lines = [f"## System allocator, {workload}/{runtime}: {label} - A (reported, not gated; instructions "
             f"{total_a:,.1f} / {total_b:,.1f}, change {total_b - total_a:+.1f})", ""]
    rows = [[f"{calls_a.get(f, 0.0):,.2f}", f"{calls_b.get(f, 0.0):,.2f}", f"{self_a.get(f, 0.0):,.2f}",
             f"{self_b.get(f, 0.0):,.2f}", f"{self_b.get(f, 0.0) - self_a.get(f, 0.0):+,.2f}", f"`{f}`"]
            for f in names]
    for part in parts:
        a, b = part_ir_a.get(part, 0.0), part_ir_b.get(part, 0.0)
        calls = [f"{d[part]:,.2f}" if part in d else "-" for d in (part_calls_a, part_calls_b)]
        rows.append([*calls, f"{a:,.2f}", f"{b:,.2f}", f"{b - a:+,.2f}", part])
    lines.append(ca.table(["Calls in A", f"Calls in {label}", "Instructions A", f"Instructions {label}", "Change",
                           "Function (self) or call (inclusive)"], rows))
    lines += ["", "Counted as the system allocator: " + (", ".join(f"`{f}`" for f in names) or "none")
              + "".join(f"; {p}" for p in parts), ""]
    return lines


def read_cg(raw, name):
    path = raw / f"{name}.cg"
    if path.exists():
        return path.read_text()
    if path.with_suffix(".cg.gz").exists():
        with gzip.open(path.with_suffix(".cg.gz"), "rt") as compressed:
            return compressed.read()
    return None


def short_path(path):
    if not path:
        return "???"
    for marker in ("/library/", "index.crates.io-", "/crates/"):
        if marker in path:
            return path[path.index(marker) + (1 if marker != "index.crates.io-" else 0):]
    return path


def summary_markdown(summary):
    variants = summary["variants"]
    lines = [f"# Counting harness: {summary['mode']} run", ""]
    for label, variant in variants.items():
        binaries = ", ".join(f"{k} `{v[:16]}`" for k, v in sorted((variant.get("binaries") or {}).items()))
        lines.append(f"- {ca.LABELS[label]}: `{variant['sha']}` ({variant['ref']}); binaries {binaries}")
    lines += [
        "",
        "Instructions are callgrind instruction reads per request (per iteration for the codec",
        "workloads): the median over six ordinals of the slope between the short and the long run.",
        "The gated figure (the gated medians, their change and the floor) leaves out the harness's",
        "counting allocator and the system allocator's work (#2555): glibc's malloc, free and their",
        "internals, the copy a moving realloc makes, and the atomic helpers they call in libc.",
        "Allocator is that share, reported only; Total is the two together, the figure gated before",
        "#2555, with its own A vs A' floor, reported only. Calls are allocator calls per request",
        "(gated); bytes are requested bytes per request (reported only).",
        "",
        ca.verdict_table(summary),
        "",
    ]
    notes = summary.get("allocator_notes") or []
    lines += notes + ([""] if notes else [])
    lines += [hash_keys_line(summary), ""]
    if "baseline_builds_identical" in summary:
        lines.append(f"Baseline builds (A and A') byte-identical: {summary['baseline_builds_identical']}")
    if summary["mode"] != "noise":
        partial = not summary["accepted"] and summary["rows"] and all(r["verdict"] == "PASS" for r in summary["rows"])
        verdict = ("Accepted with override." if summary.get("accepted_with_override")
                   else f"Accepted: {summary['accepted']}"
                   + (" (every row passed; the reasons this run can't accept follow)" if partial else ""))
        lines.append(f"Gates aimed at: {', '.join(summary['aimed'])}. {verdict}")
        lines += [f"- Not acceptable as run: {problem}" for problem in summary["coverage_problems"]]
        lines += [override_line(o) for o in summary.get("overrides") or []]
    return "\n".join(lines) + "\n"


def override_line(override):
    """One override under the verdict: used, unused, or exceeded."""
    row, bound, rise, floor = override["row"], override["bound"], override["rise"], override["floor"]
    figures = f"rise {ca.fmt(rise)}, floor {ca.fmt(floor)}, bound {bound:g} instructions per request"
    if override["used"]:
        return f"- Override used on {row}: {figures}; the rise is above the floor and within the bound."
    if rise <= max(floor, ca.EXACT):
        return f"- Override unused on {row}: {figures}; the row passed without it."
    return f"- Override exceeded on {row}: {figures}; the rise is past the bound, so the row fails."


def hash_keys_line(summary):
    """What the runs' hash-map keys were (#2591), under the table."""
    state = summary.get("hash_keys", ca.PER_PROCESS)
    seed = (summary.get("environment") or {}).get(HASH_SEED_VAR)
    if state == ca.FIXED_KEYS:
        return f"Hash-map keys: fixed by the harness in every run (seed {seed})."
    if state == ca.MIXED_KEYS:
        return "Hash-map keys: fixed in some runs and not in others, so the builds didn't probe alike."
    return ("Hash-map keys: per process, as in production (a harness before #2591, or no seed), so the "
            "ReadPropertyMultiple and WriteProperty floors can reach a few hundred instructions per request.")


def fill_allocator(manifest, raw):
    """A run recorded before #2555, or before its fix round added the block
    copies and atomic helpers, lacks some of the system-allocator fields:
    take them all from the run's callgrind file, kept in raw/ (gzipped or
    not), in memory only. A run without one keeps what it has, and the
    analysis refuses it."""
    for run in manifest["runs"]:
        if run.get("instructions") is None or all(run.get(k) is not None for k in ca.ALLOCATOR_FIELDS):
            continue
        text = read_cg(raw, run["name"])
        if text is not None:
            run.update(ca.allocator_record_of(text))


def analyze(out, aim=("rp",), allow=None):
    """Analyzes a completed matrix in OUT and writes its tables there. A
    quick comparison's floors are those its manifest recorded, and only
    when they are of the figure gated now."""
    manifest = ca.load_json(out / "manifest.json")
    if not manifest.get("completed"):
        raise RuntimeError("the matrix didn't complete; no verdict")
    fill_allocator(manifest, out / "raw")
    floors = dict(manifest.get("recorded_floors") or {})
    if floors:
        ca.check_floors_figure(manifest.get("recorded_floors_figure"), f"{out / 'manifest.json'} (quick mode)")
    # An override as given on the command line (a spec string), the run's
    # own when none is given, or already parsed ({row: bound}).
    if allow is None or isinstance(allow, str):
        spec = manifest.get("allow") if allow is None else allow
        allow = ca.parse_allow(spec, {f"{r['workload']}/{r['runtime']}" for r in manifest["runs"]}, aim)
    summary = ca.analyze(manifest, floors, aim, allow)
    (out / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    (out / "summary.md").write_text(summary_markdown(summary))
    write_profiles(manifest, out, summary)
    print(summary_markdown(summary))
    return summary


# ---------------------------------------------------------------- main


def expand_workloads(spec):
    out = []
    for part in spec.split(","):
        part = part.strip()
        if part == "all":
            # What it meant before the node rows (#2617): they are asked
            # for by name or as `node`.
            out += list(ca.STANDALONE) + list(ca.CODEC)
        elif part == "codec":
            out += list(ca.CODEC)
        elif part == "node":
            out += list(ca.NODE)
        elif part in ca.ROUND_TRIP or part in ca.CODEC:
            out.append(part)
        elif part:
            raise ValueError(f"unknown workload {part!r}")
    return list(dict.fromkeys(out))


def run_environment(args):
    """The environment every counted run gets: the glibc allocator settings
    and the harness's hash seed, each unless turned off."""
    environment = {"GLIBC_TUNABLES": args.glibc_tunables} if args.glibc_tunables else {}
    seed = getattr(args, "hash_seed", HASH_SEED)
    if seed != "none":
        environment[HASH_SEED_VAR] = seed
    return environment


def check_hash_seed(seed):
    """--hash-seed is a decimal u64, as the harness reads it, or none."""
    if seed != "none" and not (seed.isascii() and seed.isdigit() and int(seed) < 2**64):
        raise ValueError(f"--hash-seed must be a decimal number below 2^64 or none, not {seed!r}")


def plan(args):
    """Mode, refs per label, matrix order and floors, checked before any build."""
    workloads = expand_workloads(args.workloads)
    runtimes = [r.strip() for r in args.runtimes.split(",") if r.strip()]
    bad = [r for r in runtimes if r not in ca.RUNTIMES]
    if bad or not runtimes:
        raise ValueError(f"runtimes must be ct and/or mt, not {args.runtimes!r}")
    aim = tuple(a.strip() for a in args.aim.split(",") if a.strip())
    if args.blocks < 3:
        raise ValueError("--blocks must be at least 3 (six runs per build)")
    check_hash_seed(getattr(args, "hash_seed", HASH_SEED))
    floors = {}
    if getattr(args, "baseline_compat", None) and any(w in ca.ROUND_TRIP for w in workloads):
        raise ValueError("--baseline-compat is for codec workloads only: the compat setup is compile-only, "
                         "and round trips through it wouldn't compare with the candidate's setup")
    if args.noise:
        if args.baseline or args.candidate or args.noise_floors:
            raise ValueError("--noise takes no --baseline, --candidate or --noise-floors")
        refs, order = {"A": args.noise, "P": args.noise}, "APPA"
        mode = "noise"
    else:
        if not (args.baseline and args.candidate):
            raise ValueError("give --noise REF, or --baseline and --candidate")
        ca.validate_aim(aim, workloads)
        mode = "compare"
        if args.noise_floors:
            refs, order = {"A": args.baseline, "B": args.candidate}, "ABBA"
            environment = run_environment(args)
            for path in args.noise_floors:
                recorded = ca.load_json(path)
                # A file without an environment was recorded with glibc's
                # defaults (perf-s0 and earlier), one without the hash seed
                # with per-process hash-map keys (before #2591).
                if recorded.get("environment", {}) != environment:
                    raise ValueError(f"{path} was recorded with allocator settings and hash seed "
                                     f"{recorded.get('environment', {})}, not this run's {environment}; its floors "
                                     "don't apply")
                # Floors from before #2555 hold the system allocator's spread.
                ca.check_floors_figure(recorded.get("figure"), str(path))
                floors.update(recorded["noise_floors"])
            missing = [f"{w}/{r}" for w in workloads for r in (runtimes if w in ca.ROUND_TRIP else ["none"])
                       if f"{w}/{r}" not in floors]
            if missing:
                raise ValueError(f"no recorded floor for {', '.join(missing)}")
        else:
            refs, order = {"A": args.baseline, "P": args.baseline, "B": args.candidate}, "ABPPBA"
    rows = {f"{w}/{r}" for w in workloads for r in (runtimes if w in ca.ROUND_TRIP else ["none"])}
    allow = ca.parse_allow(getattr(args, "allow", None), rows, aim)
    if allow and mode == "noise":
        raise ValueError("--allow is for a comparison: a noise run has no candidate")
    return mode, refs, order * args.blocks, workloads, runtimes, aim, allow, floors


def node_coverage_warning(mode, workloads, runtimes):
    """The warning a planned comparison with node rows (#2617) gets when it
    lacks rows an acceptance needs: with any node row, that is all six
    standalone and all six node rows (count_analysis.coverage_problems). It
    runs anyway, since its rows are judged and their floors measured, but
    its summary can't accept it. None when it has them, or isn't a
    comparison."""
    if mode != "compare" or not any(w in ca.NODE for w in workloads):
        return None
    planned = {(w, r) for w in workloads for r in runtimes}
    missing = [f"{w}/{r}" for w in ca.ROUND_TRIP for r in ca.RUNTIMES if (w, r) not in planned]
    if not missing:
        return None
    return (f"warning: a comparison with node rows is accepted only beside rp, wp and rpm, with all three node rows, "
            f"on ct and mt (--workloads rp,wp,rpm,node); this one lacks {', '.join(missing)}, so it judges its rows "
            "but can't be accepted")


def run(args):
    mode, refs, order, workloads, runtimes, aim, allow, floors = plan(args)
    warning = node_coverage_warning(mode, workloads, runtimes)
    if warning:
        print(warning, file=sys.stderr, flush=True)
    out = Path(args.out).resolve()
    out.mkdir(parents=True, exist_ok=False)
    run_id = uuid.uuid4().hex[:8]
    manifest = {
        "mode": mode,
        "started": now(),
        "workloads": workloads,
        "runtimes": runtimes,
        "order": order,
        "lengths": ca.LENGTHS,
        "recorded_floors": floors,
        # The figure quick mode's floors are of; `analyze` checks it again.
        "recorded_floors_figure": ca.GATED_FIGURE if floors else None,
        "environment": run_environment(args),
        # The override spec as given; `analyze` applies it again.
        "allow": getattr(args, "allow", None) or "",
        "variants": {},
        "runs": [],
    }

    def save():
        (out / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")

    registry = f"rb-perf-{run_id}-registry"
    volumes = [registry]
    try:
        manifest["image"] = ensure_image(args.image)
        for label, ref in refs.items():
            sha = resolve(ref)
            root = out / "trees" / label
            export_tree(sha, root)
            manifest["variants"][label] = {
                "label": label, "ref": ref, "sha": sha, "root": str(root), "volume": f"rb-perf-{run_id}-{label}",
            }
        harness = Path(args.harness).resolve() if args.harness else None
        if harness is None:
            last = list(manifest["variants"])[-1]
            candidate = Path(manifest["variants"][last]["root"]) / "benchmarks/counts"
            harness = candidate if (candidate / "Cargo.lock").exists() else REPO / "benchmarks/counts"
        staged = out / "harness"
        staged.mkdir()
        for name in HARNESS_FILES:
            (shutil.copytree if (harness / name).is_dir() else shutil.copy2)(harness / name, staged / name)
        manifest["harness"] = {"source": str(harness), "files": harness_hashes(staged)}
        check_harness(manifest["harness"]["files"], workloads)
        for variant in manifest["variants"].values():
            if install_harness(staged, Path(variant["root"])) != manifest["harness"]["files"]:
                raise RuntimeError("harness copy differs")
        if args.baseline_compat:
            install_compat(harness, args.baseline_compat, manifest)
        save()
        sh(["docker", "volume", "create", registry], stdout=subprocess.DEVNULL)
        for variant in manifest["variants"].values():
            refresh_lock(manifest["image"], variant, registry)
            log("BUILD", variant["label"], variant["sha"])
            volumes.append(variant["volume"])
            variant["binaries"] = build_variant(manifest["image"], variant, registry, binaries_for(workloads))
            save()
        run_matrix(manifest, out, save)
        manifest["completed"] = True
        manifest["ended"] = now()
        save()
        if args.callers:
            caller_split(manifest, out)
            save()
        annotate(manifest, out)
        summary = analyze(out, aim, allow)
        if args.gzip_raw:
            for path in (out / "raw").glob("*.cg"):
                with open(path, "rb") as src, gzip.open(f"{path}.gz", "wb") as dst:
                    shutil.copyfileobj(src, dst)
                path.unlink()
    except BaseException as error:
        manifest["failure"] = repr(error)
        save()
        raise
    finally:
        if not args.keep:
            subprocess.run(["docker", "volume", "rm", *volumes], capture_output=True)
            shutil.rmtree(out / "trees", ignore_errors=True)
    return summary


def exit_code(summary):
    """0 for a noise run or an accepted comparison, 1 otherwise."""
    return 0 if summary["mode"] == "noise" or summary["accepted"] else 1


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    run_parser = commands.add_parser("run", help="build the trees and run the matrix")
    run_parser.add_argument("--baseline")
    run_parser.add_argument("--candidate")
    run_parser.add_argument("--noise", metavar="REF", help="A vs A': two clean builds of REF")
    run_parser.add_argument("--workloads", default="rp,wp,rpm",
                            help="rp,wp,rpm; node-rp,node-wp,node-rpm or node (between two nodes, #2617; not in "
                                 "all); codec workload names or codec; or all (rp,wp,rpm and codec)")
    run_parser.add_argument("--runtimes", default="ct,mt")
    run_parser.add_argument("--blocks", type=int, default=3, help="order blocks, at least 3 (six runs per build)")
    run_parser.add_argument("--out", required=True, help="a new directory for the outputs")
    run_parser.add_argument("--harness", help="benchmarks/counts directory to build (default: the candidate's)")
    run_parser.add_argument("--image", help="image tag to use or build (default: from the Dockerfile's hash)")
    run_parser.add_argument("--baseline-compat", metavar="NAME",
                            help="build the baseline trees with the harness's compat/NAME_setup.rs as src/setup.rs "
                                 "(v013: a v0.13.0 baseline); compile-only, so codec workloads only")
    run_parser.add_argument("--noise-floors", action="append",
                            help="quick mode, local only: skip the A' build and use this noise run's floors "
                                 "(summary.json; repeatable)")
    run_parser.add_argument("--aim", default="rp",
                            help="workloads judged on the saving gate (default rp), or none: the no-regression check")
    run_parser.add_argument("--glibc-tunables", default=GLIBC_TUNABLES,
                            help=f"GLIBC_TUNABLES for every counted run (default {GLIBC_TUNABLES!r}; empty for none)")
    run_parser.add_argument("--allow", default="", metavar="ROW:BOUND,...",
                            help="override for an attributed rise: a named row that isn't aimed at passes a rise "
                                 "above its floor up to BOUND instructions per request (rpm/ct:21); never covers "
                                 "allocation calls")
    run_parser.add_argument("--hash-seed", default=HASH_SEED,
                            help=f"the harness's fixed hash-map keys for every counted run (default {HASH_SEED}; "
                                 "none for per-process keys, as in production: the ReadPropertyMultiple and "
                                 "WriteProperty floors then swing, #2591)")
    run_parser.add_argument("--callers", action="store_true",
                            help=f"also split item 2a's semaphore cost by caller (--separate-callers={CALLER_DEPTH}) "
                                 "from an extra pair of build A runs per round trip; not gated")
    run_parser.add_argument("--gzip-raw", action="store_true", help="gzip the callgrind files afterwards")
    run_parser.add_argument("--keep", action="store_true", help="keep the build volumes and trees")
    analyze_parser = commands.add_parser("analyze", help="re-analyze a completed run")
    analyze_parser.add_argument("out")
    analyze_parser.add_argument("--aim", default="rp")
    analyze_parser.add_argument("--allow", default=None, metavar="ROW:BOUND,...",
                                help="override for an attributed rise (default: the run's own)")
    attribute_parser = commands.add_parser(
        "attribute", help="per-function changes of a completed run: calls in first, then self instructions")
    attribute_parser.add_argument("out")
    attribute_parser.add_argument("--workload", default="rp")
    attribute_parser.add_argument("--runtime", default="ct")
    attribute_parser.add_argument("--top", type=int, default=25)
    args = parser.parse_args(argv)
    try:
        if args.command == "run":
            summary = run(args)
        elif args.command == "attribute":
            attribute(Path(args.out).resolve(), args.workload, args.runtime, args.top)
            return 0
        else:
            aim = tuple(a.strip() for a in args.aim.split(",") if a.strip())
            summary = analyze(Path(args.out).resolve(), aim, args.allow)
    except ValueError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    except NodeBuildError as error:
        print(f"error: {error}", file=sys.stderr)
        return NODE_BUILD_EXIT
    return exit_code(summary)


if __name__ == "__main__":
    sys.exit(main())
