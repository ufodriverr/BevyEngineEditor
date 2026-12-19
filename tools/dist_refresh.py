#!/usr/bin/env python3
"""Fill a packaged editor's folder from the repository, in one go.

    python tools/dist_refresh.py                 # dist/BevyEngineEditor
    python tools/dist_refresh.py --dist <folder>

Run `cargo build --workspace --release --no-default-features` first (the
self-contained editor: the default features link Bevy as a shared library
for the dev build's code reload, which a packaged editor must not need). Steps:

1. the four executables from target/release;
2. `engine/`: the engine's source (tools/engine_snapshot.py);
3. `rust_sample/`: the sample project under its own package name (tools/dist_rust_sample.py);
4. `templates/`: the New Project templates (the repository's templates/ without build output);
5. `RUST_SCRIPTING.md`: the scripting guide.

It never touches a project the owner made in that folder (it writes only the names above). Files that left a template
are removed from the copy through tools/discard.py (to a trash folder where the checked delete tool is; listed for you otherwise). After a refresh, open
`<dist>/rust_sample` once with the packaged editor so the engine's changed crates are compiled
before the owner's first build (TODO.md, "A dist refresh"). Python standard library only.
"""

import argparse
import filecmp
import os
import shutil
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from discard import discard, report_left  # noqa: E402

REPO = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
EXECUTABLES = ["bevy-editor.exe", "bevy-player.exe", "bevy-editor-mcp.exe", "attach-demo.exe"]
# Never copied from a template: build output, the editor's state, per-computer cargo files.
SKIP_DIRS = {"target", "build", ".editor", ".cargo", ".git", "screenshots"}
SKIP_FILES = {"Cargo.lock"}


def copy_if_changed(src, dst):
    if os.path.isfile(dst) and filecmp.cmp(src, dst, shallow=False):
        return False
    os.makedirs(os.path.dirname(dst), exist_ok=True)
    shutil.copy2(src, dst)
    return True


def wanted_files(folder):
    out = []
    for root, dirs, files in os.walk(folder):
        dirs[:] = [d for d in dirs if d not in SKIP_DIRS]
        out.extend(os.path.relpath(os.path.join(root, name), folder) for name in files if name not in SKIP_FILES)
    return out


def sync_templates(dist):
    """Mirror REPO/templates into <dist>/templates; returns (copied, removed)."""
    src_root, dst_root = os.path.join(REPO, "templates"), os.path.join(dist, "templates")
    if not os.path.isdir(src_root):
        return 0, 0
    wanted = set(wanted_files(src_root))
    copied = sum(copy_if_changed(os.path.join(src_root, rel), os.path.join(dst_root, rel)) for rel in sorted(wanted))
    removed = 0
    if os.path.isdir(dst_root):
        for rel in wanted_files(dst_root):
            if rel not in wanted:
                removed += discard(os.path.abspath(os.path.join(dst_root, rel)))
    return copied, removed


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--dist", default=os.path.join(REPO, "dist", "BevyEngineEditor"), help="The packaged editor's folder.")
    args = parser.parse_args()
    dist = os.path.abspath(args.dist)
    if not os.path.isdir(dist):
        sys.exit(f"{dist} does not exist")

    release = os.path.join(REPO, "target", "release")
    missing = [exe for exe in EXECUTABLES if not os.path.isfile(os.path.join(release, exe))]
    if missing:
        sys.exit(f"not built: {', '.join(missing)} (run cargo build --workspace --release --no-default-features)")
    for exe in EXECUTABLES:
        changed = copy_if_changed(os.path.join(release, exe), os.path.join(dist, exe))
        print(f"{exe}: {'copied' if changed else 'unchanged'}")

    tools = os.path.dirname(os.path.abspath(__file__))
    for script in ("engine_snapshot.py", "dist_rust_sample.py"):
        subprocess.run([sys.executable, os.path.join(tools, script), "--dist", dist], check=True)

    copied, removed = sync_templates(dist)
    print(f"templates: {copied} files copied, {removed} removed")
    guide = copy_if_changed(os.path.join(REPO, "docs", "RUST_SCRIPTING.md"), os.path.join(dist, "RUST_SCRIPTING.md"))
    print(f"RUST_SCRIPTING.md: {'copied' if guide else 'unchanged'}")
    report_left()


if __name__ == "__main__":
    main()
