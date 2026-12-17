"""Two fixed tool calls for the optional Claude Code smoke test. Loopback only."""

from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from threading import Thread


@contextmanager
def status_model():
    results = []
    commands = ["ridge whoami --json", "ridge team status --json"]

    class Fixture(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if self.path.split("?")[0] != "/v1/messages":
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(b'{"input_tokens":20}')
                return
            replies = [block for msg in body["messages"] if isinstance(msg["content"], list)
                       for block in msg["content"] if block["type"] == "tool_result"]
            n = len(replies)
            if n:
                results[:] = [reply["content"] for reply in replies]
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()

            def emit(kind, **args):
                data = json.dumps(dict(type=kind, **args))
                self.wfile.write(f"event: {kind}\ndata: {data}\n\n".encode())

            emit("message_start", message=dict(
                id=f"msg_fixture{n}", type="message", role="assistant", content=[],
                model=body["model"], stop_reason=None, stop_sequence=None,
                usage=dict(input_tokens=20, output_tokens=1)))
            if n < len(commands):
                emit("content_block_start", index=0, content_block=dict(
                    type="tool_use", id=f"toolu_fixture{n}", name="Bash", input={}))
                emit("content_block_delta", index=0, delta=dict(
                    type="input_json_delta", partial_json=json.dumps(dict(command=commands[n]))))
            else:
                emit("content_block_start", index=0, content_block=dict(type="text", text=""))
                emit("content_block_delta", index=0, delta=dict(type="text_delta", text="Complete"))
            emit("content_block_stop", index=0)
            emit("message_delta", delta=dict(
                stop_reason="tool_use" if n < len(commands) else "end_turn", stop_sequence=None),
                usage=dict(output_tokens=16))
            emit("message_stop")

    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_port, results
        finally:
            server.shutdown()
            thread.join()
