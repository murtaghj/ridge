#!/usr/bin/env python3
"""Run the real Ridge process with isolated sessions and inert local panes.

Build first with cargo build --release --locked. Opens temporary windows.
Use --load to add the 5/10/25/50-pane checks. No keyboard, clipboard,
accessibility, network or live assistant access is needed by default.
Use --claude to add the installed Claude CLI with a loopback model.
"""

import argparse
import contextlib
import json
import os
from pathlib import Path
import plistlib
import shutil
import socket
import subprocess
import sys
import tempfile
import time


# Commands must originate in the PTY, just like a real hook. Use argument
# files in the disposable home so the stand-in never evaluates command text.
REQUESTS = r"""
serve_requests() {
    emulate -L zsh
    local file
    local -a args
    for file in "$HOME"/job-$RIDGE_PANE-*.ready(N); do
        mv "$file" "$file.running" || continue
        args=("${(@f)$(<"$file.running")}")
        (
            if [[ -f "$HOME/spoof-$RIDGE_PANE" ]]; then
                export RIDGE_PANE="$(<"$HOME/spoof-$RIDGE_PANE")"
            fi
            "$RIDGE_BIN" "${args[@]}" < "$file.input" > "$file.out" 2> "$file.err"
            print $? > "$file.done"
        ) &
    done
}
"""

STAND_IN = r"""#!/bin/zsh -f
zmodload zsh/zselect || exit 1
source "$HOME/requests"
print -r -- "$RIDGE_SOCKET" > "$HOME/ready-$RIDGE_PANE"
[[ -f "$HOME/silent-$RIDGE_PANE" ]] || print 'Ridge QA   |   isolated local pane'
while true; do
    if [[ -f "$HOME/workspace" ]]; then
        role=claude
        if [[ "$RIDGE_PANE" == 2 ]]; then role=codex; cd "$HOME/src" || exit 1; fi
        if [[ "$RIDGE_PANE" == 3 ]]; then cd "$HOME/other" || exit 1; fi
        exec -a "$role" /bin/zsh -fc '
            zmodload zsh/zselect || exit 1
            source "$HOME/requests"
            print "Isolated agent"
            while true; do
                serve_requests
                if [[ "$RIDGE_PANE" == 2 && -f "$HOME/move" ]]; then
                    cd "$HOME/.." || exit 1
                    print "Moved out of the checkout"
                    break
                fi
                zselect -t 10
            done
            while true; do zselect -t 10; done
        ' stand-in
    fi
    if [[ -f "$HOME/quiet" ]]; then
        exec -a claude /bin/zsh -fc '
            zmodload zsh/zselect || exit 1
            source "$HOME/requests"
            : > "$HOME/quiet-ready"
            while true; do serve_requests; zselect -t 10; done
        ' stand-in --dangerously-skip-permissions --model=sonnet --effort high 'private prompt'
    fi
    serve_requests
    if [[ -e "$HOME/stream" ]]; then
        for i in {1..5}; do print "Local test pane $RIDGE_PANE: running checks $i"; done
    fi
    zselect -t 10
done
"""


def wait_for(process, condition, seconds=12):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        if process.poll() is not None:
            raise RuntimeError(f"Ridge unexpectedly exited with {process.returncode}")
        if condition():
            return
        time.sleep(0.08)
    raise TimeoutError("Ridge did not reach the expected state")


def scratch_socket(home, pid):
    return home / "Library/Application Support/Ridge/run" / f"ridge-{pid}.sock"


@contextlib.contextmanager
def instance(exe, home, *flags, stand_in=STAND_IN):
    home.mkdir(exist_ok=True)
    (home / "requests").write_text(REQUESTS)
    shell = home / "stand-in"
    shell.write_text(stand_in)
    shell.chmod(0o700)
    env = dict(HOME=str(home), SHELL=str(shell), TMPDIR=str(home) + "/", RIDGE_UPDATE_CHECKS="0",
               PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8", RUST_LOG="ridge=info,ridge::git=debug")
    log = home / "app.log"
    with log.open("w") as output:
        process = subprocess.Popen([exe, *flags], cwd=home, env=env, stdin=subprocess.DEVNULL,
                                   stdout=output, stderr=subprocess.STDOUT)
        try:
            socket = scratch_socket(home, process.pid)

            def ready(pane):
                marker = home / f"ready-{pane}"
                return (socket.is_socket() and marker.is_file()
                        and marker.read_text().strip() == str(socket))

            wait_for(process, lambda: ready(1) and "first frame" in log.read_text())

            def cli(pane, *args, wait=True, stdin=""):
                if not ready(pane) or process.poll() is not None:
                    raise RuntimeError("Unverified scratch pane")
                prefix = str(home / f"job-{pane}-{time.monotonic_ns()}.ready")
                Path(prefix + ".input").write_text(stdin)
                temp = Path(prefix + ".tmp")
                temp.write_text("\n".join(args))
                temp.rename(prefix)

                class Client:
                    def output(self):
                        return Path(prefix + ".out").read_text()

                    def poll(self):
                        done = Path(prefix + ".done")
                        return int(done.read_text()) if done.exists() and done.stat().st_size else None

                    def wait(self, timeout):
                        wait_for(process, lambda: self.poll() is not None, timeout)
                        return self.poll()

                child = Client()
                if not wait:
                    return child
                if child.wait(timeout=5):
                    raise RuntimeError((args, Path(prefix + ".err").read_text()))

            yield process, log, ready, cli
        except BaseException:
            print(log.read_text()[-1200:], file=sys.stderr)
            raise
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


def private_run(exe, home):
    config = home / ".config/ridge"
    config.mkdir(parents=True)
    snapshot = config / "sessions.json"
    snapshot.write_bytes(b"private test should never read or repair this")
    with instance(exe, home, "--private", "--allow-shell-tabs-here") as (process, log, ready, cli):
        cli(1, "status", "failed", "QA private canary 7193")
        cli(1, "tab", "new", "--dir", str(home))
        wait_for(process, lambda: ready(2))
        assert "QA private canary" not in log.read_text()
        assert not (home / "Library/Application Support/Ridge/inbox.json").exists()
        assert sorted(config.iterdir()) == [snapshot]
        assert snapshot.read_bytes() == b"private test should never read or repair this"
    print("PASS  private run leaves normal sessions and inbox untouched", flush=True)


def recovery(exe, home):
    config = home / ".config/ridge"
    text = config / "scrollback/1.txt"
    text.parent.mkdir(parents=True)
    text.write_text("previous scrollback")
    broken = b'{"windows":[{"tabs":['
    session = config / "sessions.json"
    session.write_bytes(broken)
    history = config / "history.json"
    original = b'{"history":[{"saved_at":1,"snapshot":{"windows":[{"tabs":[{},{}]}]}}]}'
    history.write_bytes(original)
    with instance(exe, home) as (p, _, _, _):
        wait_for(p, lambda: session.read_bytes() != broken)
        backup, = config.glob("recovery-*")
        assert (backup / "sessions.json").read_bytes() == broken
        assert (backup / "scrollback/1.txt").read_text() == "previous scrollback"
        assert history.read_bytes() == original
        assert len(json.loads(session.read_bytes())["windows"]) == 1
    print("PASS  Damaged session preserved with scrollback and earlier history", flush=True)


def retry(exe, home):
    config = home / ".config/ridge"
    blocker = config / "sessions.json.tmp"
    blocker.mkdir(parents=True)
    session = config / "sessions.json"
    with instance(exe, home) as (p, log, _, _):
        error = "couldn't save the open sessions"
        wait_for(p, lambda: error in log.read_text())
        time.sleep(1.4)
        assert not session.exists()
        blocker.rmdir()
        wait_for(p, session.is_file)
        assert log.read_text().count(error) == 1
        assert json.loads(session.read_bytes())["windows"][0]["tabs"]
    print("PASS  Write retried without keyboard or mouse activity", flush=True)


def earlier_tabs(exe, home, damaged):
    config = home / ".config/ridge"
    config.mkdir(parents=True)
    session = config / "sessions.json"
    original = b'{"windows":[{"tabs":[{"name":"Code"},{"name":"Review"}]}]}'
    session.write_bytes(original)
    history = config / "history.json"
    blocker = config / "history.json.tmp"
    if damaged:
        history.write_bytes(b'{"history":[')
    else:
        blocker.mkdir()
    with instance(exe, home) as (p, log, _, _):
        if not damaged:
            wait_for(p, lambda: "couldn't keep the snapshot history" in log.read_text())
            time.sleep(1.4)
            assert session.read_bytes() == original, "Previous tabs lost before history was saved"
            blocker.rmdir()
        wait_for(p, lambda: session.read_bytes() != original)
        if damaged:
            archives = list(config.glob("recovery-*/history.json"))
            assert len(archives) == 1, "Damaged history discarded"
            assert archives[0].read_bytes() == b'{"history":['
        tabs = json.loads(history.read_bytes())["history"][0]["snapshot"]["windows"][0]["tabs"]
        assert [tab["name"] for tab in tabs] == ["Code", "Review"]
    print("PASS  Earlier tabs retained through " +
          ("damaged history" if damaged else "a failed history write"), flush=True)


def damaged_inbox(exe, home):
    """A failed capture must survive until the damaged file is moved aside."""
    store = home / "Library/Application Support/Ridge"
    store.mkdir(parents=True, mode=0o700)
    path = store / "inbox.json"
    path.write_bytes(b'{"broken":')
    path.chmod(0o600)
    with instance(exe, home) as (p, _, ready, cli):
        cli(1, "status", "failed", "staging timed out")
        wait_for(p, (store / "inbox.lock").is_file)
        assert path.read_bytes() == b'{"broken":'
        path.rename(store / "original.json")
        wait_for(p, path.is_file)
        entry, = json.loads(path.read_bytes())["entries"]
        assert entry["text"] == "staging timed out" and entry["count"] == 1
        for count in (2, 3):
            cli(1, "status", "failed", "staging timed out")
            wait_for(p, lambda: json.loads(path.read_bytes())["entries"][0]["count"] == count)
        entry, = json.loads(path.read_bytes())["entries"]
        assert entry["count"] == 3 and ready(1)
    print("PASS  Damaged inbox preserved, retry captured the failure once, three reports grouped", flush=True)


def silent_named_tab(exe, home):
    """A named background tab can ask before it writes its title."""
    with instance(exe, home, "--allow-shell-tabs-here") as (p, log, ready, cli):
        (home / "silent-2").touch()
        cli(1, "tab", "new", "--name", "Design")
        wait_for(p, lambda: ready(2))
        client = cli(2, "ask", "Check the icons?", "Ready", "Later", wait=False)
        try:
            wait_for(p, lambda: "needs you: Design" in log.read_text())
            assert "Check the icons?" not in log.read_text()
        finally:
            cli(2, "status", "clear")
            client.wait(timeout=5)
    print("PASS  Needs You shows the name of a silent background tab", flush=True)


def status_read(cli, pane, *args, expected=0):
    child = cli(pane, *args, "--json", wait=False)
    code = child.wait(timeout=5)
    text = child.output()
    assert code == expected, (args, code, text)
    value = json.loads(text)
    assert value["version"] == 1
    return value


def claude_status(exe, home):
    """Exercise Bash under the real Claude process without a provider account."""
    from claude_fixture import status_model
    claude = shutil.which("claude")
    if not claude:
        raise RuntimeError("--claude requires Claude Code on PATH")
    home.mkdir()
    (home / "claude").symlink_to(Path(claude).absolute())
    (home / "ridge").symlink_to(exe)
    # Stay on the PTY. Redirecting all streams detaches the foreground process.
    with status_model() as (port, results):
        shell = r"""#!/bin/zsh -f
if [[ "$RIDGE_PANE" == 2 ]]; then
    print -r -- "$RIDGE_SOCKET" > "$HOME/ready-$RIDGE_PANE"
    export SHELL=/bin/zsh PATH="$HOME:$PATH" CLAUDE_CONFIG_DIR="$HOME/.claude"
    export ANTHROPIC_BASE_URL=http://127.0.0.1:FIXTURE_PORT ANTHROPIC_API_KEY=fixture-only
    export CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 DISABLE_AUTOUPDATER=1
    exec "$HOME/claude" --bare --print --no-session-persistence --model claude-sonnet-4-6 \
        --tools Bash --allowedTools "Bash(ridge whoami --json)" "Bash(ridge team status --json)" \
        -- "Check my identity and whether team status is private."
fi
""".replace("FIXTURE_PORT", str(port)) + STAND_IN
        with instance(exe, home, "--allow-shell-tabs-here", stand_in=shell) as (p, _, _, cli):
            cli(1, "tab", "new", "--team", "--name", "Isolated Claude")
            wait_for(p, lambda: len(results) >= 2, seconds=30)
            who, denied = (json.loads(text.splitlines()[-1]) for text in results)
            assert who["agent"] == "claude" and who["role"] == "member", who
            assert who["state"] in ("idle", "working"), who
            assert denied == dict(operation="error", version=1, error="team_private"), denied
    print("PASS  Claude Code reads its own tab and is refused private team status", flush=True)


def team_session(exe, home):
    """A member opening a tab adds it to the original lead's saved team."""
    path = home / ".config/ridge/sessions.json"
    with instance(exe, home, "--allow-shell-tabs-here") as (p, _, ready, cli):
        cli(1, "tab", "new", "--team", "--name", "Review")
        wait_for(p, lambda: ready(2))
        cli(2, "tab", "new", "--team", "--name", "Tests")
        wait_for(p, lambda: ready(3) and path.exists()
                 and len(json.loads(path.read_bytes())["windows"][0]["tabs"]) == 3)
        window = json.loads(path.read_bytes())["windows"][0]
        group, = window["teams"]["groups"]
        assert group == {"lead": 0, "members": [1, 2], "folded": False}
        assert {window["tabs"][i]["name"] for i in group["members"]} == {"Review", "Tests"}
        assert status_read(cli, 1, "whoami")["role"] == "lead"
        assert status_read(cli, 3, "whoami")["role"] == "member"
        assert not status_read(cli, 2, "capabilities")["team_status"]
        assert status_read(cli, 2, "team", "status", expected=1)["error"] == "team_private"
        assert status_read(cli, 2, "team", "status", "1", expected=2)["error"] == "invalid_request"
        assert status_read(cli, 2, "doctor")["connected"]
        assert not status_read(cli, 2, "checkout", "status")["in_checkout"]
        (home / "spoof-1").write_text("3")
        assert status_read(cli, 1, "whoami", expected=1)["error"] == "rejected"
        (home / "spoof-1").unlink()
        assert status_read(cli, 1, "whoami")["pane"] == 1
    # Simulate a clean exit so the next launch archives the previous run.
    (path.parent / "running").unlink(missing_ok=True)
    with instance(exe, home) as (p, _, _, _):
        history = path.parent / "history.json"
        wait_for(p, history.is_file)
        saved = json.loads(history.read_bytes())["history"][0]["snapshot"]["windows"][0]
        assert saved["teams"] == window["teams"]
        assert [t.get("name") for t in saved["tabs"]] == [t.get("name") for t in window["tabs"]]
    print("PASS  CLI team membership and names survive relaunch in the saved run", flush=True)


def shared_checkout(exe, home):
    """Two agents share a checkout, one works in a linked tree at the same commit."""
    home.mkdir()
    (home / "src").mkdir()
    def git(*args):
        subprocess.run(["/usr/bin/git", *args], cwd=home, check=True,
                       env=dict(HOME=str(home), PATH="/usr/bin:/bin", GIT_CONFIG_NOSYSTEM="1"))
    git("init", "-q")
    git("-c", "user.name=QA", "-c", "user.email=qa@example.invalid",
        "commit", "-q", "--allow-empty", "-m", "Test")
    git("worktree", "add", "-q", "--detach", "other")
    with instance(exe, home, "--allow-shell-tabs-here") as (p, log, ready, cli):
        for n in (2, 3):
            cli(1, "tab", "new")
            wait_for(p, lambda: ready(n))
        (home / "workspace").touch()
        path = home / ".config/ridge/sessions.json"
        def detected():
            if not path.exists():
                return False
            tabs = json.loads(path.read_bytes())["windows"][0]["tabs"]
            return sorted(t.get("agent") or "" for t in tabs) == ["claude", "claude", "codex"]
        wait_for(p, detected)
        wait_for(p, lambda: "shared checkout agents: 2" in log.read_text())
        for pane, agent, other in [(1, "claude", 1), (2, "codex", 1), (3, "claude", 0)]:
            assert status_read(cli, pane, "whoami")["agent"] == agent
            check = status_read(cli, pane, "checkout", "status")
            assert check == dict(operation="checkout_status", version=1, in_checkout=True, other_agents=other)
            assert status_read(cli, pane, "team", "status", expected=1)["error"] == "no_team"
        (home / "move").touch()
        wait_for(p, lambda: "shared checkout agents: 0" in log.read_text())
        assert status_read(cli, 1, "checkout", "status")["other_agents"] == 0
        assert "shared checkout agents: 3" not in log.read_text()
    print("PASS  Shared checkout excludes linked worktrees and clears after Codex moves away", flush=True)


def quiet_agent(exe, home):
    """An agent can send hooks without writing a single byte to the PTY."""
    with instance(exe, home) as (p, log, ready, cli):
        path = home / ".config/ridge/sessions.json"
        wait_for(p, path.is_file)
        time.sleep(0.8)  # Let the initial title poll see only the shell.
        (home / "quiet").touch()
        wait_for(p, (home / "quiet-ready").is_file)
        assert ready(1) and p.poll() is None
        msg = dict(hook_event_name="PermissionRequest", session_id="quiet-session",
                   tool_name="Bash", tool_input=dict(command="echo test"))
        # The controller knows the socket and pane number but is not in
        # the pane's process tree. The same report must work from the pane.
        with socket.socket(socket.AF_UNIX) as peer:
            peer.settimeout(3)
            peer.connect(str(scratch_socket(home, p.pid)))
            peer.sendall(("1\n" + json.dumps(msg)).encode())
            peer.shutdown(socket.SHUT_WR)
            assert peer.recv(1) == b"\x15"  # Explicit refusal, never an approval.
        assert "questions 0 in_view" not in log.read_text()
        cli(1, "hook", wait=False, stdin=json.dumps(msg))
        wait_for(p, lambda: "questions 0 in_view" in log.read_text())

        def detected():
            tab = json.loads(path.read_bytes())["windows"][0]["tabs"][0]
            return tab.get("agent") == "claude" and tab.get("session") == "quiet-session"

        wait_for(p, detected, seconds=6)
        tab = json.loads(path.read_bytes())["windows"][0]["tabs"][0]
        assert tab["claude"]["skip_permissions"] and tab["claude"]["model"] == "sonnet"
        assert tab["claude"]["effort"] == "high" and "private prompt" not in path.read_text()

        # Switching out of bypass must survive the next restore.
        msg = dict(hook_event_name="Stop", session_id="quiet-session", permission_mode="plan")
        cli(1, "hook", stdin=json.dumps(msg))

        def switched():
            launch = json.loads(path.read_bytes())["windows"][0]["tabs"][0]["claude"]
            return not launch["skip_permissions"] and launch["permission_mode"] == "plan" and launch["needs_review"]

        wait_for(p, switched, seconds=6)
    print("PASS  Outside report rejected, silent Claude tab keeps its session and reviews changed mode", flush=True)


def command_consent(exe, home):
    home.mkdir()
    for i, (flags, request) in enumerate([
            ([], ["--", "echo", "test"]),
            ([], []),
            (["--allow-shell-tabs-here"], ["--", "echo", "test"]),
            (["--allow-shell-tabs-here"], ["--dir", str(home)])]):
        with instance(exe, home / str(i), *flags) as (p, _, ready, cli):
            cli(1, "tab", "new", *request)
            time.sleep(0.8)
            assert p.poll() is None and not ready(2), "A shell started before approval"
    print("PASS  Shell and command requests wait for approval, automation stays in its launch folder", flush=True)


def blocked_history(exe, home):
    config = home / ".config/ridge"
    (config / "history.json.tmp").mkdir(parents=True)
    session = config / "sessions.json"
    original = b'{"windows":[{"tabs":[{"name":"Old"},{"name":"Earlier"}]}]}'
    session.write_bytes(original)
    text = config / "scrollback/1.txt"
    text.parent.mkdir()
    text.write_text("old text")
    with instance(exe, home, "--allow-shell-tabs-here") as (p, _, ready, cli):
        wait_for(p, lambda: session.read_bytes() != original, seconds=7)
        backup, = config.glob("recovery-*")
        assert (backup / "sessions.json").read_bytes() == original
        assert (backup / "scrollback/1.txt").read_text() == "old text"
        cli(1, "tab", "new")
        wait_for(p, lambda: ready(2) and len(json.loads(session.read_bytes())["windows"][0]["tabs"]) == 2)
        assert (backup / "scrollback/1.txt").read_text() == "old text"
    print("PASS  Persistent history failure keeps earlier tabs and saves current ones", flush=True)


def sample(exe, process):
    fields = subprocess.check_output(
        ["/bin/ps", "-p", str(process.pid), "-o", "pid=,rss=,time=,comm="], text=True
    ).strip().split(None, 3)
    pid, rss, elapsed, path = fields
    assert int(pid) == process.pid and Path(path).samefile(exe)
    seconds = 0
    for part in elapsed.split(":"):
        seconds = seconds * 60 + float(part)
    return time.monotonic(), seconds, int(rss) / 1024


def measure(exe, process, count, state, seconds):
    time.sleep(1)
    start, before, _ = sample(exe, process)
    time.sleep(seconds)
    end, after, rss = sample(exe, process)
    cpu = (after - before) * 100 / (end - start)
    print(f"{process.pid:>6} {count:>4} {state:>10} {cpu:>7.2f} {rss:>9.1f}", flush=True)


def load(exe, home, seconds):
    print("   PID Tabs      State   CPU %  RSS MiB", flush=True)
    with instance(exe, home, "--allow-shell-tabs-here") as (p, log, ready, cli):
        current = 1
        for count in (5, 10, 25, 50):
            for pane in range(current + 1, count + 1):
                cli(pane - 1, "tab", "new", "--name", f"Local test {pane:02}")
                wait_for(p, lambda: ready(pane))
            current = count
            measure(exe, p, count, "idle", seconds)
            stream = home / "stream"
            stream.touch()
            measure(exe, p, count, "output", seconds)
            stream.unlink()
            seen = log.read_text().count("questions 1 in_view")
            clients = []
            try:
                for pane in range(1, count + 1):
                    clients.append(cli(pane, "ask", "Run the local check?", "Yes", "No", wait=False))
                wait_for(p, lambda: log.read_text().count("questions 1 in_view") >= seen + count)
                measure(exe, p, count, "waiting", seconds)
                assert all(client.poll() is None for client in clients)
                for pane in range(1, count + 1):
                    cli(pane, "status", "clear")
                for client in clients:
                    assert client.wait(timeout=4) == 1
            finally:
                for pane, client in enumerate(clients, 1):
                    if client.poll() is None:
                        cli(pane, "status", "clear")
                        client.wait(timeout=5)
        wait_for(p, lambda: len(json.loads((home / ".config/ridge/sessions.json").read_bytes())["windows"][0]["tabs"]) == 50)
    print("PASS  50 tabs saved, all pending scripts released", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--load", action="store_true")
    parser.add_argument("--claude", action="store_true")
    parser.add_argument("--seconds", type=int, default=5, choices=range(1, 61), metavar="1-60")
    parser.add_argument("--debug", action="store_true")
    args = parser.parse_args()
    if sys.platform != "darwin" or not __debug__:
        parser.error("Use macOS with Python assertions enabled")
    profile = "debug" if args.debug else "release"
    source = Path(__file__).resolve().parents[1] / "target" / profile / "ridge"
    with tempfile.TemporaryDirectory(prefix="rq-", dir="/tmp") as tmp:
        root = Path(tmp).resolve()
        bundle = root / "Ridge QA.app/Contents"
        exe = bundle / "MacOS/ridgeqa"
        exe.parent.mkdir(parents=True)
        shutil.copy2(source, exe)
        # Keep even a LaunchServices relaunch away from the real user home.
        fallback = root / "relaunch"
        fallback.mkdir(mode=0o700)
        (bundle / "Info.plist").write_bytes(plistlib.dumps(dict(
            CFBundleIdentifier="local.ridge.beta.check", CFBundleName="Ridge QA",
            LSEnvironment={"HOME": str(fallback), "SHELL": "/usr/bin/false"},
            CFBundleExecutable=exe.name, CFBundlePackageType="APPL", NSHighResolutionCapable=True,
        )))
        private_run(exe, root / "private")
        recovery(exe, root / "recovery")
        retry(exe, root / "retry")
        earlier_tabs(exe, root / "history-retry", False)
        earlier_tabs(exe, root / "history-damage", True)
        blocked_history(exe, root / "history-blocked")
        command_consent(exe, root / "command-consent")
        quiet_agent(exe, root / "quiet-agent")
        damaged_inbox(exe, root / "damaged-inbox")
        silent_named_tab(exe, root / "silent-named-tab")
        # Launch through a symlink, as with a command in ~/bin. Status
        # requests from the installed binary must still authenticate.
        link = root / "ridge"
        link.symlink_to(exe)
        team_session(link, root / "team")
        shared_checkout(exe, root / "shared")
        if args.claude:
            claude_status(exe, root / "claude")
        if args.load:
            load(exe, root / "load", args.seconds)


if __name__ == "__main__":
    main()
