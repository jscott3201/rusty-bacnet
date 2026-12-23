#!/usr/bin/env python3
"""Every integration test file of a one-binary crate is in its binary.

A crate that sets ``autotests = false`` and keeps ``tests/all.rs`` compiles
only the files that file declares and the ``[[test]]`` targets its manifest
lists. A ``tests/<name>.rs`` in neither never runs, and nothing else says so.
This fails on one. See docs/ci.md, "Test binaries".

    python3 scripts/ci/check-test-modules.py [<repository root>]
"""
import pathlib
import re
import sys
import tomllib

MODULE = re.compile(r'^#\[path = "([a-z0-9_]+)\.rs"\]\nmod ([a-z0-9_]+);$', re.MULTILINE)


def problems(crate):
    """What is wrong with one crate's tests/all.rs, as a list of lines."""
    manifest = tomllib.loads((crate / "Cargo.toml").read_text(encoding="utf-8"))
    found = []
    if manifest["package"].get("autotests", True):
        found.append(f"{crate.name}: has tests/all.rs but not autotests = false")
    targets = {test.get("path") for test in manifest.get("test", [])}
    if "tests/all.rs" not in targets:
        found.append(f"{crate.name}: no [[test]] target for tests/all.rs")
    declared = MODULE.findall((crate / "tests/all.rs").read_text(encoding="utf-8"))
    for path, module in declared:
        if path != module:
            found.append(f"{crate.name}: module {module} names tests/{path}.rs")
    modules = {path for path, _ in declared}
    for file in sorted((crate / "tests").glob("*.rs")):
        listed = (file.stem in modules) + (f"tests/{file.name}" in targets)
        if listed == 0:
            found.append(f"{crate.name}: tests/{file.name} never runs; add it to tests/all.rs")
        elif listed == 2:
            found.append(f"{crate.name}: tests/{file.name} runs twice")
    return found


def main():
    root = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else ".")
    crates = [path.parent.parent for path in sorted(root.glob("crates/*/tests/all.rs"))]
    if not crates:
        print("error: no crates/*/tests/all.rs", file=sys.stderr)
        return 1
    found = [line for crate in crates for line in problems(crate)]
    for line in found:
        print(f"::error::{line}")
    if not found:
        print(f"OK: every integration test file is in its binary ({len(crates)} crates).")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
