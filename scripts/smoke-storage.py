#!/usr/bin/env python3
"""Exercise the real CLI against a disposable profile, never the user's home."""

import os
from pathlib import Path
import pty
import select
import signal
import socket
import subprocess
import sys
import tempfile
import termios
import time

PASS = b"synthetic test data 5273"
CANARY = b"copy-test-8bc3b5"
EXE = Path(sys.argv[1]).resolve()


def command(home, args, prompts, success=True, kill_during_import=False):
    pid, master = pty.fork()
    if pid == 0:
        os.chdir(home)
        os.execve(EXE, [str(EXE), *args], dict(HOME=str(home), PATH="/usr/bin:/bin", TMPDIR=str(home)))
    output = b""
    done = False
    try:
        for label, answer in prompts:
            while label not in output:
                assert select.select([master], [], [], 15)[0], "missing prompt"
                chunk = os.read(master, 4096)
                assert chunk, "process exited early"
                output += chunk
            until = time.monotonic() + 2
            while termios.tcgetattr(master)[3] & termios.ECHO:
                assert time.monotonic() < until, "passphrase echo enabled"
                time.sleep(.01)
            os.write(master, answer + b"\n")
        if kill_during_import:
            until = time.monotonic() + 8
            while not list(home.rglob(".creating-*")):
                assert time.monotonic() < until
                time.sleep(.003)
            os.kill(pid, signal.SIGKILL)
        while True:
            assert select.select([master], [], [], 15)[0], "CLI did not finish"
            try:
                chunk = os.read(master, 4096)
            except OSError as err:
                if err.errno != 5:
                    raise
                break
            if not chunk:
                break
            output += chunk
        _, status = os.waitpid(pid, 0)
        done = True
        assert PASS not in output and CANARY not in output
        if kill_during_import:
            assert os.WIFSIGNALED(status) and os.WTERMSIG(status) == signal.SIGKILL
        else:
            assert os.WIFEXITED(status) and (os.WEXITSTATUS(status) == 0) == success, output
    finally:
        os.close(master)
        if not done:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            os.waitpid(pid, 0)


def check(home):
    root = home / ("Library/Application Support/Ridge" if sys.platform == "darwin" else ".local/share/ridge")
    source = home / ".config/ridge/sessions.json"
    source.parent.mkdir(parents=True, mode=0o700)
    original = b'{"windows":[{"tabs":[{"title":"' + CANARY + b'","id":42}]}]}'
    source.write_bytes(original)
    db = root / "encrypted/ridge.db"
    create = ["storage", "create", "--import"]
    prompts = [(b"New Ridge passphrase: ", PASS), (b"Confirm passphrase: ", PASS)]
    # Older builds listened in TMPDIR and did not hold the storage lock.
    legacy_path = home / f"ridge-{os.getpid()}.sock"
    with socket.socket(socket.AF_UNIX) as old:
        old.bind(str(legacy_path))
        old.listen()
        command(home, create, prompts, success=False)
        assert not db.exists() and source.read_bytes() == original
    legacy_path.unlink()
    command(home, create, prompts, kill_during_import=True)
    assert not db.exists() and source.read_bytes() == original
    command(home, create, prompts)
    contents = db.read_bytes()
    assert source.read_bytes() == original and CANARY not in contents
    command(home, create, [], success=False)
    command(home, ["--unlock"], [(b"Ridge passphrase: ", b"wrong")], success=False)
    result = subprocess.run([EXE, "--unlock"], env={"HOME": str(home)}, cwd=home,
                            start_new_session=True, input=PASS, capture_output=True, timeout=10)
    assert result.returncode == 1 and b"controlling terminal" in result.stderr
    command(home, ["storage", "backup", "copy.db"], [(b"Ridge passphrase: ", PASS)])
    assert db.read_bytes() == contents == (home / "copy.db").read_bytes()
    for path in home.rglob("*"):
        if path.is_file() and path != source:
            assert CANARY not in path.read_bytes() and PASS not in path.read_bytes()
    print("PASS  older Ridge detected, interrupted import, retry, terminal echo, no TTY, wrong key, verified backup")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Python assertions required")
    with tempfile.TemporaryDirectory(prefix="ridge-storage-", dir="/tmp") as tmp:
        check(Path(tmp).resolve())
