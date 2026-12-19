#!/usr/bin/env python3
"""Put the engine's source next to a packaged editor, so projects can compile Rust code.

A project's game code is built against an *engine folder* (see
crates/runtime/src/project_code.rs): `engine/` next to `bevy-editor.exe` when
there is one, else the repository the editor was compiled from. The packaged
editor in dist/ gets its own copy, so the owner's projects never compile the
half-done engine edits of the working tree and never wait for its builds.

    python tools/engine_snapshot.py                 # dist/BevyEngineEditor/engine
    python tools/engine_snapshot.py --dist <folder> # another packaged editor
    python tools/engine_snapshot.py --seed-cache    # also copy the compiled crates

What it copies: Cargo.toml, Cargo.lock, .cargo/config.toml, crates/, vendor/
(no games/, no build output). Files that left the repository are removed from
the copy through tools/discard.py (to a trash folder where the checked delete tool is; listed for you otherwise).

--seed-cache copies the repository's release build folder (the `build-dir` of
.cargo/config.toml, about 17 GB) into the snapshot when the snapshot has none:
cargo then reuses Bevy's compiled crates and only compiles the engine's own
crates again (their identity includes the folder they are in). Without it the
first build against the snapshot compiles Bevy (about 30 minutes at 2 jobs).

Python standard library only. It never touches a project.
"""

import argparse
import filecmp
import os
import shutil
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from discard import discard, report_left  # noqa: E402

REPO = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
FILES = ["Cargo.toml", "Cargo.lock", os.path.join(".cargo", "config.toml")]
FOLDERS = ["crates", "vendor"]
# Folder names never copied (build output, git data, editor sessions).
SKIP_DIRS = {"target", ".git", ".editor", "node_modules", "__pycache__"}


def build_dir_name(config_path):
    """`build-dir` of a cargo config ([build] section), else "target-build" (project_code's default)."""
    section = ""
    try:
        with open(config_path, encoding="utf-8") as f:
            for line in f:
                line = line.strip()
                if line.startswith("["):
                    section = line.strip("[]").strip()
                elif section == "build" and line.split("=")[0].strip() == "build-dir":
                    return line.split("=", 1)[1].split("#")[0].strip().strip('"')
    except OSError:
        pass
    return "target-build"


def wanted_files(folder):
    """Paths under `folder`, relative to it, that belong in the snapshot."""
    out = []
    for root, dirs, files in os.walk(folder):
        dirs[:] = [d for d in dirs if d not in SKIP_DIRS and not d.startswith("target-")]
        for name in files:
            out.append(os.path.relpath(os.path.join(root, name), folder))
    return out


def copy_if_changed(src, dst):
    if os.path.isfile(dst) and filecmp.cmp(src, dst, shallow=False):
        return False
    os.makedirs(os.path.dirname(dst), exist_ok=True)
    shutil.copy2(src, dst)
    return True


def sync_folder(name, engine):
    """Mirror REPO/<name> into <engine>/<name>; returns (copied, removed)."""
    src_root, dst_root = os.path.join(REPO, name), os.path.join(engine, name)
    wanted = set(wanted_files(src_root))
    copied = sum(copy_if_changed(os.path.join(src_root, rel), os.path.join(dst_root, rel)) for rel in sorted(wanted))
    removed = 0
    if os.path.isdir(dst_root):
        for rel in wanted_files(dst_root):
            if rel not in wanted:
                removed += discard(os.path.abspath(os.path.join(dst_root, rel)))
    return copied, removed


def seed_cache(engine):
    name = build_dir_name(os.path.join(REPO, ".cargo", "config.toml"))
    src = os.path.join(REPO, name, "release")
    dst = os.path.join(engine, name, "release")
    if os.path.isdir(dst):
        print(f"build cache: {dst} exists, left as it is")
        return
    if not os.path.isdir(src):
        print(f"build cache: nothing to copy ({src} does not exist)")
        return
    print(f"build cache: copying {src} -> {dst} (this is large) ...")
    # Not the incremental caches: they belong to the working tree's own crates.
    shutil.copytree(src, dst, ignore=shutil.ignore_patterns("incremental"))
    print("build cache: copied")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--dist", default=os.path.join(REPO, "dist", "BevyEngineEditor"), help="The packaged editor's folder.")
    parser.add_argument("--seed-cache", action="store_true", help="Copy the repository's compiled release crates when the snapshot has none.")
    args = parser.parse_args()

    dist = os.path.abspath(args.dist)
    if not os.path.isdir(dist):
        sys.exit(f"{dist} does not exist")
    engine = os.path.join(dist, "engine")
    os.makedirs(engine, exist_ok=True)

    copied = sum(copy_if_changed(os.path.join(REPO, rel), os.path.join(engine, rel)) for rel in FILES)
    removed = 0
    for name in FOLDERS:
        c, r = sync_folder(name, engine)
        copied += c
        removed += r
    print(f"engine snapshot: {engine}")
    print(f"  {copied} files copied, {removed} removed")
    if not os.path.isfile(os.path.join(engine, "crates", "engine", "Cargo.toml")):
        sys.exit("  crates/engine/Cargo.toml is missing: the editor would not accept this folder as an engine")
    if args.seed_cache:
        seed_cache(engine)
    print("  projects opened with this editor now build against it; the first build compiles the engine's own crates")
    report_left()


if __name__ == "__main__":
    main()
