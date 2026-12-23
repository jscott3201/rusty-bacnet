#!/usr/bin/env python3
"""Run a unittest directory's test modules in parallel, one process each.

The bindings' suite mostly waits on loopback sockets and short timeouts, so
one process leaves most of the machine idle. This starts a fresh interpreter
per ``test_*.py`` module, a few at a time, each with
``python -m unittest discover -s <directory> -p <module>``. It prints one line
per module and the whole output of each that failed, then the totals.

    python scripts/ci/run-python-tests.py crates/rusty-bacnet/tests [--jobs N]

It exits 1 when a module fails, runs out of time, or runs no test (a module
that skips all of its tests passes), and 2 when the directory has no module.
"""
import argparse
import concurrent.futures
import os
import pathlib
import re
import subprocess
import sys
import time

# Two per CPU: the tests wait far more than they compute.
DEFAULT_JOBS = 2 * (os.cpu_count() or 2)
RAN = re.compile(r"^Ran (\d+) tests? in ", re.MULTILINE)


def run_module(directory, module, timeout):
    """Run one module; return (module, tests run, seconds, problem, output)."""
    environment = dict(os.environ)
    environment["PYTHONIOENCODING"] = "utf-8"
    started = time.monotonic()
    try:
        done = subprocess.run(
            [sys.executable, "-m", "unittest", "discover",
             "-s", str(directory), "-p", f"{module}.py"],
            env=environment, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            stdin=subprocess.DEVNULL, timeout=timeout, check=False,
        )
        output, status = done.stdout, done.returncode
    except subprocess.TimeoutExpired as expired:
        output, status = expired.stdout or b"", None
    seconds = time.monotonic() - started
    text = output.decode("utf-8", "replace")
    ran = RAN.findall(text)
    count = int(ran[-1]) if ran else 0
    if status is None:
        problem = f"timed out after {timeout:g} s"
    elif status != 0:
        problem = f"exit status {status}"
    elif count == 0 and "skipped=" not in text:
        problem = "ran no tests"
    else:
        problem = None
    return module, count, seconds, problem, text


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.partition("\n")[0])
    parser.add_argument("directory", type=pathlib.Path)
    parser.add_argument("--jobs", type=int, default=DEFAULT_JOBS)
    parser.add_argument("--timeout", type=float, default=600,
                        help="seconds one module may take (default 600)")
    arguments = parser.parse_args(argv)
    if arguments.jobs < 1:
        parser.error("--jobs must be at least 1")
    directory = arguments.directory.resolve()
    # Largest first, so a long module doesn't start last and run alone.
    files = sorted(directory.glob("test_*.py"),
                   key=lambda path: (-path.stat().st_size, path.name))
    if not files:
        print(f"error: no test_*.py in {arguments.directory}", file=sys.stderr)
        return 2

    started = time.monotonic()
    total, failed = 0, []
    with concurrent.futures.ThreadPoolExecutor(arguments.jobs) as pool:
        runs = [pool.submit(run_module, directory, path.stem, arguments.timeout)
                for path in files]
        for run in concurrent.futures.as_completed(runs):
            module, count, seconds, problem, text = run.result()
            total += count
            print(f"{'FAIL' if problem else 'ok':4} {seconds:6.1f}s {count:4} {module}"
                  + (f": {problem}" if problem else ""), flush=True)
            if problem:
                failed.append(module)
                print(text, flush=True)
    seconds = time.monotonic() - started
    print(f"Ran {total} tests in {len(files)} modules in {seconds:.1f}s, "
          f"{arguments.jobs} at a time")
    if failed:
        print("failed modules: " + " ".join(sorted(failed)))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
