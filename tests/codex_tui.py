"""Run the installed Codex UI against a disposable loopback-only model.

Invoked by the ignored Rust integration test, which owns the Ridge hook
server and drives the real Needs You menu. No user configuration or tokens.
"""
import fcntl
import json
import os
import pty
import select
import signal
import struct
import subprocess
import sys
import termios
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path


root, ridge, socket = map(Path, sys.argv[1:4])
mode, *resume = sys.argv[4:]
work = root / "work"
codex = root / "home" / ".codex"
tools = []
memory_test = mode in ("memory", "memory_resume", "memory_off")
status_test = mode in ("status", "status_resume")
answers = []
skills = []


class LocalModel(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.send_error(404)

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()

        def emit(kind, **attrs):
            payload = json.dumps(dict(type=kind, **attrs))
            self.wfile.write(f"event: {kind}\ndata: {payload}\n\n".encode())
            self.wfile.flush()

        emit("response.created", response=dict(id="resp_1"))
        main = bool(data.get("tools"))
        if main:
            skills.append("/ridge/SKILL.md" in json.dumps(data))
        if main and not tools and mode not in ("resume", "reply"):
            tools.append(mode)
            if status_test:
                namespace = next((t for t in data["tools"] if "ridge_status_v1" in t.get("name", "")), None)
                assert namespace, ("missing ridge_status_v1", [t.get("name") for t in data["tools"]])
                assert [t["name"] for t in namespace["tools"]] == ["ridge_status"]
                args = dict(query="checkout_status" if mode == "status" else "team_status")
                call = dict(name="ridge_status", namespace=namespace["name"])
            elif memory_test:
                namespace = next((t for t in data["tools"] if "ridge_memory_v1" in t.get("name", "")), None)
                assert namespace and any(t["name"] == "ridge_decisions" for t in namespace["tools"]), [t.get("name") for t in data["tools"]]
                args = dict(query="migrations")
                call = dict(name="ridge_decisions", namespace=namespace["name"])
            elif mode in ("question", "native"):
                options = [dict(label=name, description=name + " only")
                           for name in ["Staging", "Local"]]
                args = dict(questions=[dict(header="Target", question="Which target?",
                                            id="target", options=options)])
                call = dict(name="request_user_input", namespace="message_user")
            else:
                if mode == "command":
                    args = dict(cmd="echo ridge-test", sandbox_permissions="require_escalated",
                                justification="Test only. Deny this harmless echo.")
                else:
                    args = dict(cmd="apply_patch <<'PATCH'\n*** Begin Patch\n"
                                    "*** Add File: harmless.txt\n+demo\n*** End Patch\nPATCH")
                call = dict(name="exec_command")
            emit("response.output_item.done",
                 item=dict(type="function_call", id=f"fc_{mode}", call_id=f"call_{mode}",
                           arguments=json.dumps(args), **call))
        else:
            for item in data.get("input", []):
                if item.get("type") == "function_call_output":
                    answers.append(item["output"])
            output_text = "RIDGE_TEST_OK"
            if main and mode == "reply":
                turns = [json.dumps(item) for item in data.get("input", []) if item.get("role") == "user"]
                if turns and "RIDGE_REPLY_BLUE" in turns[-1]:
                    assert any("local-test" in turn for turn in turns[:-1])
                    output_text = "RIDGE_BLUE_ACCEPTED"
                else:
                    output_text = "DECISION: Blue or green?"
            emit("response.output_item.done", item=dict(
                type="message", id="msg_1", role="assistant",
                content=[dict(type="output_text", text=output_text)]))
        usage = dict(input_tokens=3000, input_tokens_details=dict(cached_tokens=0),
                     output_tokens=20, output_tokens_details=dict(reasoning_tokens=0),
                     total_tokens=3020)
        emit("response.completed", response=dict(id="resp_1", usage=usage))


def run():
    server = HTTPServer(("127.0.0.1", 0), LocalModel)
    work.mkdir(exist_ok=True)
    if mode == "memory":
        subprocess.run(["git", "init", "-q", str(work)], check=True)
    codex.mkdir(parents=True, exist_ok=True)
    (codex / "config.toml").write_text(f'''model = "gpt-5.4"
model_provider = "ridge_fixture"
check_for_update_on_startup = false
cli_auth_credentials_store = "file"
[features]
default_mode_request_user_input = true
[analytics]
enabled = false
[model_providers.ridge_fixture]
name = "Ridge test"
base_url = "http://127.0.0.1:{server.server_port}/v1"
wire_api = "responses"
requires_openai_auth = false
[projects."{work}"]
trust_level = "trusted"
''')
    # Run both ways users enter Codex. PATH includes the real Codex after
    # the private launcher, just as it would for a new Ridge pane.
    launcher = root / "bin" / "codex"
    launcher.parent.mkdir(exist_ok=True)
    if not launcher.exists():
        launcher.symlink_to(ridge)
    env = dict(TERM="xterm-256color", LANG="en_US.UTF-8", HOME=str(codex.parent),
               CODEX_HOME=str(codex), PATH=str(launcher.parent) + ":" + os.environ["PATH"],
               RIDGE_SOCKET=str(socket), RIDGE_MEMORY_V1=str(socket), RIDGE_AWARENESS_V1=str(socket),
               RIDGE_PANE="9", RIDGE_BIN=str(ridge),
               TMPDIR=str(root) + "/", SHELL="/bin/zsh" if sys.platform == "darwin" else "/bin/bash", USER="qa")
    if mode == "reply":
        env["RIDGE_CODEX_REPLIES"] = "1"
    program = [ridge, "codex"] if mode == "command" else ["codex"]
    args = program + ["--no-alt-screen", "-c", "model_context_window=15000"]
    args.extend(["resume", *resume] if resume else
                ["-s", "read-only", "-a", "on-request", "local-test"])
    if (memory_test or status_test) and resume:
        args.append("local-test-" + mode)
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 35, 125, 0, 0))
    stop = root / "stop"
    stop.unlink(missing_ok=True)
    def attach_terminal():
        os.setsid()
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)

    child = subprocess.Popen(args, cwd=work, env=env, stdin=slave, stdout=slave,
                             stderr=slave, preexec_fn=attach_terminal)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    os.close(slave)
    try:
        start = time.monotonic()
        stopped = None
        reply_deadline = None
        reply_markers = (b"RIDGE_REPLY_BLUE", b"RIDGE_BLUE_ACCEPTED")
        native_answer = False
        output = bytearray()
        while child.poll() is None and time.monotonic() - start < 19:
            if select.select([master], [], [], 0.05)[0]:
                try:
                    block = os.read(master, 32768)
                except OSError:
                    break
                if not block:
                    break
                if b"\x1b[6n" in block:
                    os.write(master, b"\x1b[1;1R")
                output.extend(block)
                if b"Needs You integration is off." in output:
                    reason = next(line for line in output.splitlines() if b"Needs You integration is off." in line)
                    raise AssertionError(reason.decode(errors="replace"))
            if (mode == "native" and not native_answer and b"submit answer" in output
                    and (root / "native-question").exists()):
                time.sleep(0.25)
                os.write(master, b"\r")
                native_answer = True
            if stopped is None and stop.exists():
                # Ridge receives the completion event before the TUI may
                # have drawn it. Keep draining the PTY before sending Ctrl-C.
                if mode == "reply" and not all(marker in output for marker in reply_markers):
                    if reply_deadline is None:
                        reply_deadline = time.monotonic() + 3
                    if time.monotonic() < reply_deadline:
                        continue
                stopped = time.monotonic()
                time.sleep(0.3)
                os.write(master, b"\x03")
            if stopped and time.monotonic() - stopped < 4:
                # A cancelled turn restores the submitted prompt. The
                # first Ctrl-C clears it before the normal exit sequence.
                time.sleep(0.20)
                if child.poll() is None:
                    try:
                        if not termios.tcgetattr(master)[3] & termios.ISIG:
                            os.write(master, b"\x03")
                    except OSError:
                        break
        child.wait(timeout=2)
        assert stopped and child.returncode == 0, (mode, child.returncode, bytes(output[-360:]))
        if mode == "reply":
            missing = [marker for marker in reply_markers if marker not in output]
            assert not missing, ("reply missing from terminal", missing)
        if mode != "resume":
            assert any(skills), "Ridge skill missing from the local model's instructions"
        if mode in ("question", "native"):
            assert json.loads(answers[-1])["answers"]["target"]["answers"] == ["Staging"]
        if status_test:
            assert ("other_agents" if mode == "status" else "team_private") in str(answers), answers
        if memory_test:
            expected = [] if mode == "memory_off" else [{"decision": "Use sqlx for migrations"}]
            assert json.loads(answers[-1]) == expected, answers[-1]
        if mode == "file":
            assert "rejected" in answers[-1] and not (work / "harmless.txt").exists()
        if mode == "resume":
            assert resume[0].encode() in output
    finally:
        if child.poll() is None:
            os.killpg(child.pid, signal.SIGKILL)
        # Closing the controller releases a child draining the tty on exit.
        os.close(master)
        child.wait(timeout=3)
        server.shutdown()


if __name__ == "__main__":
    run()
