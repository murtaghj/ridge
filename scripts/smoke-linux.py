"""Run with xvfb-run -a python3 scripts/smoke-linux.py target/debug/ridge.

Exercise the real PTY and listener across an atomic executable replacement.
The two copies have different inodes. Never replace the supplied binary.
"""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time


SHELL = r"""#!/bin/bash
set -eu
if [[ "$RIDGE_PANE" == 1 ]]; then
    while [[ ! -f ready ]]; do sleep 0.05; done
    "$RIDGE_BIN" whoami --json > before
    while [[ ! -f replaced ]]; do sleep 0.05; done
    "$RIDGE_BIN" whoami --json > after
    if ./other whoami --json > unrelated; then exit 2; fi
    "$RIDGE_BIN" tab new --team
else
    "$RIDGE_BIN" whoami --json > member
fi
exec sleep 90
"""


def run(source, home):
    exe = home / "ridge"
    for name in ("ridge", "replacement", "other"):
        shutil.copyfile(source, home / name)
        (home / name).chmod(0o775 if name == "replacement" else 0o755)
    shell = home / "test-shell"
    shell.write_text(SHELL)
    shell.chmod(0o700)
    env = {k: os.environ[k] for k in ("DISPLAY", "XAUTHORITY", "VK_DRIVER_FILES") if k in os.environ}
    env.update(HOME=str(home), SHELL=str(shell), PATH="/usr/bin:/bin", RUST_LOG="ridge=info",
               XDG_RUNTIME_DIR=str(home), RIDGE_UPDATE_CHECKS="0", LANG="C.UTF-8")
    log = home / "app.log"
    with log.open("w") as output:
        process = subprocess.Popen([exe, "--allow-shell-tabs-here"], cwd=home, env=env,
                                   stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT)

    def wait_for(name, ready):
        until = time.monotonic() + 30
        while time.monotonic() < until:
            if ready():
                return
            if process.poll() is not None:
                raise RuntimeError(f"Ridge exited while waiting for {name}\n{log.read_text()}")
            time.sleep(0.05)
        raise TimeoutError(f"{name}\n{log.read_text()}")

    def report(name):
        file = home / name
        wait_for(name, lambda: file.exists() and file.read_bytes().endswith(b"\n"))
        return json.loads(file.read_bytes())

    try:
        # The PTY can start before the event loop processes queries on a
        # cold software GPU. Exercise each CLI call exactly once after startup.
        wait_for("first frame", lambda: "first frame" in log.read_text())
        (home / "ready").touch()
        before = report("before")
        assert before.get("role") == "solo", before
        (home / "replacement").replace(exe)
        assert not os.path.samefile(f"/proc/{process.pid}/exe", exe)
        (home / "replaced").touch()
        after = report("after")
        assert after == before, after
        unrelated = report("unrelated")
        assert unrelated.get("error") == "rejected", unrelated
        member = report("member")
        assert member.get("role") == "member", member
        print("PASS  Existing and new tabs use the replacement. Unrelated executable refused.")
    finally:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


if __name__ == "__main__":
    if sys.platform != "linux" or not __debug__:
        raise SystemExit("Use Linux with Python assertions enabled")
    with tempfile.TemporaryDirectory(prefix="ridge-upgrade-") as directory:
        run(Path(sys.argv[1]).resolve(strict=True), Path(directory).resolve())
