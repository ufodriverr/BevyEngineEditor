#!/usr/bin/env python3
"""Smoke test for reloading a project's Rust game code inside the running editor.

Start the editor on a project with Rust code, then run this against it:

    cargo run --bin bevy-editor -- --project games/arena_test
    python tools/reload_smoke_test.py

It edits one source file of the game (by default the `src/lib.rs` of the crate
the editor loaded) and checks, through the editor's remote API, that:

  1. the game's code is loaded (hot reload is on);
  2. an edit that changes no type reloads (an incremental build);
  3. an edit that adds a type reloads (a full build of the game's crates);
  4. a compile error is reported and leaves the loaded code running;
  5. an edit made while the game plays waits and loads on Stop.

The file is put back as it was at the end, also after a failure, and the game's
code is built once more so the editor ends on the original code. Each step
prints how long the build and the swap took. Exit code 0 when everything
passed. Python standard library only; works on Windows, Linux and macOS.
"""

import argparse
import json
import os
import sys
import time
import urllib.error
import urllib.request

URL = "http://127.0.0.1:15702"
_next_id = 0


class RpcError(Exception):
    pass


def rpc(method, params=None, timeout=120):
    global _next_id
    _next_id += 1
    body = {"jsonrpc": "2.0", "id": _next_id, "method": method}
    if params is not None:
        body["params"] = params
    request = urllib.request.Request(
        URL, data=json.dumps(body).encode("utf-8"), headers={"Content-Type": "application/json"}
    )
    with urllib.request.urlopen(request, timeout=timeout) as response:
        reply = json.loads(response.read().decode("utf-8"))
    if reply.get("error"):
        raise RpcError(reply["error"].get("message", str(reply["error"])))
    return reply.get("result")


def game_code():
    return rpc("editor.info")["game_code"]


def wait_until_built(timeout):
    """Wait for the running (or just requested) build; returns game_code."""
    deadline = time.time() + timeout
    while True:
        time.sleep(0.25)
        code = game_code()
        if not code.get("compiling"):
            # The library is swapped in on the frame after it arrives.
            time.sleep(0.2)
            return game_code()
        if time.time() > deadline:
            raise RuntimeError(f"still compiling after {timeout:.0f} s")


def recompile(timeout):
    """Build now and wait; returns (game_code, seconds)."""
    started = time.time()
    rpc("editor.recompile")
    code = wait_until_built(timeout)
    return code, time.time() - started


class Checks:
    def __init__(self):
        self.failed = 0

    def check(self, ok, what, detail=""):
        print(("PASS  " if ok else "FAIL  ") + what + (f"  ({detail})" if detail else ""))
        if not ok:
            self.failed += 1
        return ok


def timings(code, seconds):
    reload = code.get("last_reload") or {}
    return (
        f"{seconds:.1f} s in all: build {reload.get('build_seconds', 0):.1f} s, "
        f"swap {reload.get('swap_seconds', 0) * 1000:.0f} ms"
    )


def main():
    global URL
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--url", default=os.environ.get("BEVY_EDITOR_URL", URL), help="the editor's remote URL")
    parser.add_argument("--file", help="the game source file to edit (default: src/lib.rs of the loaded crate)")
    parser.add_argument("--timeout", type=float, default=900, help="seconds to wait for one build (default 900)")
    args = parser.parse_args()
    URL = args.url
    checks = Checks()

    try:
        code = game_code()
    except (urllib.error.URLError, OSError) as e:
        print(f"The editor is not reachable at {URL} ({e}). Start it on a project with Rust code first.")
        return 2
    if code is None or code.get("mode") != "hot_reload":
        print(
            "This editor does not reload game code in place (game_code.mode is "
            f"{None if code is None else code.get('mode')!r}): it needs a project with Rust code and an editor "
            "built with hot reload (the default: cargo run --bin bevy-editor -- --project <folder>)."
        )
        return 2

    path = args.file or os.path.join(code["crate_dir"], "src", "lib.rs")
    with open(path, "r", encoding="utf-8", newline="") as f:
        original = f.read()
    print(f"Editing {path}")

    def write(text):
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(text)

    try:
        # 1. The code is loaded.
        code = wait_until_built(args.timeout)
        if not checks.check(code.get("loaded") and not code.get("last_error"), "the game's code is loaded", str(code.get("last_error") or "")):
            return 1
        if code.get("needs_restart"):
            print("The editor asks for a restart (the engine's crates were rebuilt): restart it and run this again.")
            return 2
        generation = code["generation"]

        # 2. An edit that changes no type.
        write(original + "\n// reload smoke test: an edit that changes no type\n")
        code, seconds = recompile(args.timeout)
        ok = code["generation"] == generation + 1 and not code.get("last_error")
        checks.check(ok, "an edit without a type change reloads", timings(code, seconds) if ok else str(code.get("last_error")))
        generation = code["generation"]

        # 3. An edit that adds a type: a new identity, a full build.
        probe = "\n#[allow(dead_code)]\npub struct ReloadSmokeTestProbe(pub u8);\n"
        write(original + probe)
        code, seconds = recompile(args.timeout)
        ok = code["generation"] == generation + 1 and not code.get("last_error")
        checks.check(ok, "an edit that adds a type reloads", timings(code, seconds) if ok else str(code.get("last_error")))
        generation = code["generation"]

        # 4. A compile error.
        write(original + probe + '\n#[allow(dead_code)]\nfn reload_smoke_test_broken() -> u32 {\n    "not a number"\n}\n')
        code, seconds = recompile(args.timeout)
        errors = [e for e in rpc("editor.code_errors").get("errors", []) if e.get("kind") == "rust"]
        ok = code["generation"] == generation and code.get("last_error") and len(errors) >= 1
        detail = f"{len(errors)} error(s), first: {errors[0]['message']}" if errors else f"last_error {code.get('last_error')!r}"
        checks.check(bool(ok), "a compile error is reported and nothing is loaded", detail)

        # 5. While playing: the build waits for Stop.
        write(original + probe)
        code, _ = recompile(args.timeout)
        checks.check(code["generation"] == generation + 1 and not code.get("last_error"), "the fixed code reloads")
        generation = code["generation"]
        rpc("editor.play")
        time.sleep(1.0)
        write(original + probe + "\n// reload smoke test: edited while playing\n")
        code, _ = recompile(args.timeout)
        waiting = code["generation"] == generation and code.get("pending") and not code.get("last_error")
        checks.check(bool(waiting), "a build made while playing waits", f"generation {code['generation']}, pending {code.get('pending')}")
        rpc("editor.stop")
        deadline = time.time() + 30
        while time.time() < deadline and game_code()["generation"] == generation:
            time.sleep(0.2)
        code = game_code()
        checks.check(code["generation"] == generation + 1 and not code.get("pending"), "and loads when Play stops")
    finally:
        write(original)
        try:
            rpc("editor.stop")
        except Exception:
            pass
        try:
            code, _ = recompile(args.timeout)
            checks.check(not code.get("last_error"), "the original code is back", f"generation {code['generation']}")
        except Exception as e:  # the editor went away
            checks.check(False, "the original code is back", str(e))

    print("All passed." if checks.failed == 0 else f"{checks.failed} check(s) failed.")
    return 0 if checks.failed == 0 else 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except RpcError as e:
        print(f"FAIL  the editor answered with an error: {e}")
        sys.exit(1)
