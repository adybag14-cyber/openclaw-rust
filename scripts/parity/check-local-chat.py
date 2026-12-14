#!/usr/bin/env python3
"""End-to-end test of a trusted executable. No external provider or API keys.

POSIX:  python3 scripts/parity/check-local-chat.py target/debug/openclaw-agent-rs
Windows: python -I scripts/parity/check-local-chat.py --windows-smoke PATH_TO_EXE
Python 3.10+. POSIX verifies SIGINT shutdown; Windows is explicitly a
process smoke only, without sending console signals to a shared host.
"""
import argparse
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class LocalEndpoint(BaseHTTPRequestHandler):
    def do_POST(self):
        assert self.path == "/v1/chat/completions"
        assert "Authorization" not in self.headers and "Cookie" not in self.headers
        size = int(self.headers["Content-Length"])
        assert 0 < size <= 1_000_000
        turn = json.loads(self.rfile.read(size))
        assert turn["model"] == "loopback-fixture"
        assert "tools" not in turn
        self.server.turns.append(turn["messages"])
        message = {"role": "assistant", "content": "Received " + turn["messages"][-1]["content"]}
        response = json.dumps({"choices": [{"message": message}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(response)))
        self.end_headers()
        self.wfile.write(response)

    def log_message(self, *_):
        pass


def exercise(binary, folder, mock):
    root = Path(__file__).resolve().parents[2]
    config = (root / "openclaw-rs.example.toml").read_text(encoding="utf8")
    token = secrets.token_urlsafe(32)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    config = (
        config.replace("127.0.0.1:18789", f"127.0.0.1:{port}")
        .replace('token = ""', f'token = "{token}"', 1)
        .replace('runtime_mode = "bridge_client"', 'runtime_mode = "standalone_server"', 1)
        .replace('auth_mode = "auto"', 'auth_mode = "token"', 1)
    )
    config += f"""
[gateway.server.local_chat]
address = "127.0.0.1:{mock.server_port}"
model = "loopback-fixture"
"""
    path = folder / "config.toml"
    path.write_text(config, encoding="utf8")
    env = {"HOME": str(folder), "PATH": "/usr/bin:/bin"}
    options = dict(cwd=folder, env=env, text=True, encoding="utf-8")
    if os.name == "nt":
        system = os.environ["SYSTEMROOT"]
        env.update(
            SYSTEMROOT=system, PATH=str(Path(system) / "System32"),
            USERPROFILE=str(folder), TEMP=str(folder), TMP=str(folder),
        )
        options["creationflags"] = subprocess.CREATE_NO_WINDOW
    base = [str(binary), "--config", str(path)]
    started = time.monotonic()
    server = subprocess.Popen(
        base + ["gateway", "run"],
        **options,
        start_new_session=os.name == "posix",
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
    )
    print(f"owned test gateway pid={server.pid} started={time.time():.0f}", flush=True)

    def call(method, params):
        assert server.poll() is None
        command = base + [
            "gateway", "call", "--live-service", "--method", method,
            "--params", json.dumps(params), "--json",
        ]
        result = subprocess.run(command, **options, timeout=12, capture_output=True)
        if result.returncode:
            raise RuntimeError(method + " failed: " + result.stderr[:400].replace(token, "[redacted]"))
        return json.loads(result.stdout)

    try:
        while True:
            assert server.poll() is None, "standalone server exited before the probe"
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                    break
            except OSError:
                if time.monotonic() - started > 10:
                    raise
                time.sleep(0.05)
        key = call("sessions.create", {"displayName": "E2E local", "category": "Check"})["key"]
        assert call("sessions.groups.list", {})["groups"][0]["name"] == "Check"
        assert call("sessions.groups.rename", {"name": "Check", "to": "Live"})["updatedSessions"] == 1
        page = call("sessions.list", {"rowMode": "sidebar", "group": "Live"})
        assert page["sessions"][0]["key"] == key
        assert call("sessions.groups.defaults", {})["defaults"] == []
        assert call("projects.list", {})["projects"][0]["source"] == "workspace"
        scope = {"key": key, "expectedSessionId": page["sessions"][0]["sessionId"], "expectedCategory":"Live"}
        batch = call("sessions.patchMany", {"targets":[scope], "patch":{"pinned":True}})
        assert batch["outcomes"][0]["ok"]
        assert call("sessions.list", {"rowMode":"sidebar"})["sessions"][0]["pinned"]
        doc = {"sessionKey":key, "path":"USER.md"}
        call("agents.files.set", {"agentId":"main","name":"USER.md","content":"local"})
        first = call("sessions.files.get", doc)
        edited = call("sessions.files.set", {**doc, "expectedHash":first["file"]["hash"],
                                              "expectedSource":first["source"], "content":"edited"})
        assert edited["file"]["kind"] == "modified"
        assert call("sessions.files.get", doc)["file"]["content"] == "edited"
        policy = ("default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'none'; "
                  "font-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'")
        html = ('<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="'
                + policy + '"></head><body><p>Release document</p></body></html>')
        snapshot = call("sessions.files.get", doc)
        call("sessions.files.set", {
            **doc, "expectedHash": snapshot["file"]["hash"],
            "expectedSource": snapshot["source"], "content": html,
        })
        preview = call("sessions.files.preview", {**doc, "html": html, "allowScripts": False})
        assert preview == {"status": "ready", "html": html, "omitted": 0}
        print("Loopback CLI preview and source-bound update passed", flush=True)
        assert call("config.get", {})["valid"]
        params = {"sessionKey": key, "idempotencyKey": "id1", "message": "first"}
        one = call("chat.send", params)
        assert one["receipt"]["status"] == "started"
        assert one["event"]["message"]["content"] == "Received first"
        assert call("chat.send", params)["status"] == "ok"
        two = call("sessions.send", {"key": key, "idempotencyKey": "id2", "message": "second"})
        assert two["event"]["message"]["content"] == "Received second"
        history = call("sessions.get", {"key": key})["messages"]
        assert len(history) == 4
        assert [m["content"] for m in history] == ["first", "Received first", "second", "Received second"]
        cut = {"sessionKey": key, "entryId": history[2]["id"]}
        fork = call("sessions.fork", cut)
        assert fork["editorText"] == "second"
        assert call("sessions.get", {"key": fork["sessionKey"]})["messages"] == history[:2]
        assert call("sessions.rewind", cut)["editorText"] == "second"
        tree = call("sessions.branches.list", {"sessionKey": key})["branches"]
        assert tree[1]["leafEntryId"] == history[3]["id"]
        assert not tree[1]["active"]
        call("sessions.branches.switch", {"sessionKey": key, "leafEntryId": history[3]["id"]})
        assert call("sessions.get", {"key": key})["messages"] == history
        assert len(mock.turns) == 2
        assert [m["content"] for m in mock.turns[1]] == ["first", "Received first", "second"]
        answer = call("chat.send", {
            "sessionKey": "main", "idempotencyKey": "main-local", "message": "bound",
        })
        assert answer["event"]["message"]["content"] == "Received bound"
        job = call("cron.add", {
            "name": "Local fixture", "enabled": True, "sessionTarget": "main",
            "sessionKey": "main", "wakeMode": "next-heartbeat",
            "schedule": {"kind": "every", "everyMs": 600000},
            "payload": {"kind": "systemEvent", "text": "not a transcript"},
        })
        row = call("cron.run", {"id": job["id"], "mode": "force"})
        msgs = call("cron.history", {"id": job["id"], "runId": row["runId"]})["messages"]
        assert [m["content"] for m in msgs] == ["bound", "Received bound"]
        assert len(mock.turns) == 3
        print("Loopback real local cron history passed; no extra model call", flush=True)
    finally:
        live = server.poll() is None
        if live:
            if os.name == "nt":
                # Exactly this owned fixture, no process-name search or shared console signal.
                server.terminate()
            else:
                server.send_signal(signal.SIGINT)
        try:
            rc = server.wait(timeout=10)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait(timeout=5)
            raise
        print(f"owned test gateway pid={server.pid} exit={rc} elapsed={time.monotonic()-started:.2f}s")
    assert live, "fixture gateway exited early"
    if os.name == "nt":
        assert rc == 1, "expected Windows TerminateProcess(1), not a shutdown assertion"
        print("Windows process smoke passed; no graceful shutdown claim")
    else:
        assert rc == 0


def main():
    if not __debug__:
        raise SystemExit("assertions must be enabled")
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("--windows-smoke", action="store_true")
    args = parser.parse_args()
    if os.name not in ("posix", "nt") or (os.name == "nt") != args.windows_smoke:
        parser.error("use --windows-smoke only on Windows, or run the POSIX signal test")
    binary = args.binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="openclaw-chat-") as work:
        with ThreadingHTTPServer(("127.0.0.1", 0), LocalEndpoint) as mock:
            mock.turns = []
            thread = threading.Thread(target=mock.serve_forever, daemon=True)
            thread.start()
            try:
                exercise(binary, Path(work), mock)
            finally:
                mock.shutdown()
                thread.join(timeout=2)
    print("PASS: binary CLI, authenticated loopback, three turns, retry, branches, preview and scheduled history")


if __name__ == "__main__":
    main()
