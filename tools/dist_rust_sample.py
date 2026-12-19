#!/usr/bin/env python3
"""Put the sample project with its 12 Rust scripts next to a packaged editor, as `rust_sample`.

    python tools/dist_rust_sample.py                 # dist/BevyEngineEditor/rust_sample
    python tools/dist_rust_sample.py --dist <folder>

The packaged build has one sample, this one (its older Rhai `sample_project` was removed on
2026-11-11 on the owner's word; a `sample_project` folder found there is still left alone). This copies
the repository's `sample_project` (assets, src, Cargo.toml, project.ron, credits) to
`<dist>/rust_sample` under another package name, so a project the owner calls "Sample Project"
(package `sample_project`) and this one never share a name in the engine's build folder.

Scenes store component types as `package::file::Type`, so the copy's scenes are rewritten from
`sample_project::` to `rust_sample::` together with the package name. It also writes
`Open Rust Sample.bat` next to the editor.

Files that left the repository's sample are removed from the copy through tools/discard.py
(to a trash folder where the checked delete tool is; listed for you otherwise). Build output, the editor's session and this computer's cargo files are not
copied. Python standard library only.
"""

import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from discard import discard, report_left  # noqa: E402

REPO = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
SOURCE = os.path.join(REPO, "sample_project")
OLD, NEW = "sample_project", "rust_sample"
# Never copied: build output, sessions, per-computer cargo files, test leftovers.
SKIP_DIRS = {"target", "build", ".editor", ".cargo", "screenshots", "_smoke", "_imported", ".cache"}
SKIP_FILES = {"Cargo.lock"}
# Text files where the package name is part of the content.
REWRITE_SUFFIXES = (".scn.ron", ".rs", "Cargo.toml", ".md")


def wanted():
    out = []
    for root, dirs, files in os.walk(SOURCE):
        dirs[:] = [d for d in dirs if d not in SKIP_DIRS]
        for name in files:
            if name in SKIP_FILES or name.endswith(".png") and root == SOURCE:
                continue
            out.append(os.path.relpath(os.path.join(root, name), SOURCE))
    return out


def content(rel):
    """The file's bytes for the copy: the package name replaced where it is part of the text."""
    with open(os.path.join(SOURCE, rel), "rb") as f:
        data = f.read()
    if not rel.replace("\\", "/").endswith(REWRITE_SUFFIXES):
        return data
    text = data.decode("utf-8")
    text = text.replace(OLD + "::", NEW + "::").replace(f'name = "{OLD}"', f'name = "{NEW}"')
    if rel == "Cargo.toml":
        text = text.replace(f"[profile.release.package.{OLD}]", f"[profile.release.package.{NEW}]")
    return text.encode("utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--dist", default=os.path.join(REPO, "dist", "BevyEngineEditor"), help="The packaged editor's folder.")
    args = parser.parse_args()
    dist = os.path.abspath(args.dist)
    if not os.path.isdir(dist):
        sys.exit(f"{dist} does not exist")
    target = os.path.join(dist, NEW)

    files = set(wanted())
    written = 0
    for rel in sorted(files):
        data = content(rel)
        if rel == "project.ron":
            data = data.decode("utf-8").replace('name: "Sample Project"', 'name: "Rust Sample"').encode("utf-8")
        dst = os.path.join(target, rel)
        if os.path.isfile(dst):
            with open(dst, "rb") as f:
                if f.read() == data:
                    continue
        os.makedirs(os.path.dirname(dst), exist_ok=True)
        with open(dst, "wb") as f:
            f.write(data)
        written += 1

    removed = 0
    if os.path.isdir(target):
        for root, dirs, names in os.walk(target):
            dirs[:] = [d for d in dirs if d not in SKIP_DIRS]
            for name in names:
                rel = os.path.relpath(os.path.join(root, name), target)
                if rel not in files and name not in SKIP_FILES and name != ".gitignore":
                    removed += discard(os.path.abspath(os.path.join(root, name)))

    bat = os.path.join(dist, "Open Rust Sample.bat")
    with open(bat, "w", encoding="ascii", newline="\r\n") as f:
        f.write('@echo off\nrem Opens the sample project that has its scripts in Rust (rust_sample\\src).\n')
        f.write('start "" "%~dp0bevy-editor.exe" --project "%~dp0rust_sample"\n')

    print(f"rust sample: {target}")
    print(f"  {written} files written, {removed} removed; {len(files)} in the copy")
    print(f"  start it with: {bat}")
    report_left()


if __name__ == "__main__":
    main()
