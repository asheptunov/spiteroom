"""Hidden Windows Task Scheduler launcher for scripts/reap-lanes.sh.

Run via pythonw.exe (WINDOWS_GUI subsystem) so Task Scheduler never spawns a
console or Windows Terminal window, and launches Git Bash with CREATE_NO_WINDOW
so child processes never allocate a visible window either.
"""

import os
import subprocess
import sys

BASH = r"C:\Program Files\Git\usr\bin\bash.exe"
CYGPATH = r"C:\Program Files\Git\usr\bin\cygpath.exe"
CREATE_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000)


def main():
    script_dir = os.path.dirname(os.path.abspath(__file__))
    repo = os.path.abspath(os.path.join(script_dir, ".."))
    for tool in (BASH, CYGPATH):
        if not os.path.isfile(tool):
            return 1

    cyg = subprocess.run(
        [CYGPATH, "-u", repo],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
        creationflags=CREATE_NO_WINDOW,
        check=False,
    )
    repo_unix = (cyg.stdout or "").strip()
    if cyg.returncode != 0 or not repo_unix:
        return 1

    env = dict(os.environ)
    env["RPE_REPO"] = repo_unix
    completed = subprocess.run(
        [BASH, "-l", f"{repo_unix}/scripts/reap-lanes.sh"],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        env=env,
        creationflags=CREATE_NO_WINDOW,
        check=False,
    )
    return completed.returncode


if __name__ == "__main__":
    raise SystemExit(main())
