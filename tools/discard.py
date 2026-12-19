"""Take a stale file out of a folder that one of these tools mirrors.

The tools here never delete on their own. Where the checked delete tool `saferm` is installed
(`~/.claude/tools/saferm.py`: it moves a file to a trash folder and logs it, so a wrong path costs
nothing) a stale file goes through it. Everywhere else the file stays where it is and the tool lists
it, for you to remove by hand. Python standard library only.
"""

import os
import sys

SAFERM_DIR = os.path.expanduser("~/.claude/tools")

# Stale files that stayed where they were (no delete tool on this machine), for the tool's last lines.
left_in_place = []


def discard(path):
    """Move `path` to the trash when this machine can; returns whether it went."""
    if not os.path.exists(path):
        return True
    if not os.path.isfile(os.path.join(SAFERM_DIR, "saferm.py")):
        left_in_place.append(os.path.abspath(path))
        return False
    if SAFERM_DIR not in sys.path:
        sys.path.insert(0, SAFERM_DIR)
    import saferm

    saferm.remove(os.path.abspath(path))
    return True


def report_left():
    """Print what `discard` left in place (nothing when everything went)."""
    if left_in_place:
        print(f"{len(left_in_place)} stale file(s) left in place (no checked delete tool here): remove them by hand")
        for path in left_in_place:
            print(f"  {path}")
