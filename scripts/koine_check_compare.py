#!/usr/bin/env python3
"""Two koined versions on one database, for `koine-check --compare`.

    koine_check_compare.py <koined X.Y.Z> <koined new> <X.Y.Z>

X.Y.Z creates data; the new koined starts on it; then X.Y.Z again; then the
new one again. Each must start, sign in and list the audit trail and the
agents. No secret typed here may reach the data folder in clear: the admin
password, the TOTP seed, the internal password, and the command and folder
of a tool approval once it is answered (from koine3's two-version check).
The approval part needs the tool_approvals table (0.32.0 and later); without
it, it says so and skips that part.

It works in a temporary folder it deletes, listens only on 127.0.0.1 (two
free ports), uses invented data, reaches no broker and stops only the
programs it starts. Python 3.9 or later, standard library. Exit code 0 when
everything is as expected, 1 otherwise, 2 on wrong usage.
"""

from __future__ import annotations

import base64
import datetime
import hashlib
import hmac
import json
import os
import shutil
import signal
import socket
import sqlite3
import struct
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

SECRET = "hunter2-invented-command"
PLACE = "invented-folder-xyz"


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Run:
    def __init__(self, old: str, new: str, version: str):
        self.old, self.new, self.version = old, new, version
        self.tmp = tempfile.mkdtemp(prefix="koine-check-compare-")
        self.data = os.path.join(self.tmp, "data")
        os.mkdir(self.data, 0o700)
        self.db = os.path.join(self.data, "k.db")
        self.port, self.internal = free_port(), free_port()
        self.seed = os.urandom(20)
        self.password = base64.b64encode(os.urandom(18)).decode()
        self.internal_password = base64.b64encode(os.urandom(18)).decode()
        self.totp = base64.b32encode(self.seed).decode().rstrip("=")
        self.files = [self.secret_file("internal", self.internal_password),
                      self.secret_file("admin", self.password), self.secret_file("totp", self.totp)]
        self.bad = 0
        self.last_code = 0
        self.proc: subprocess.Popen | None = None
        self.headers: dict[str, str] = {}

    def secret_file(self, name: str, text: str) -> str:
        path = os.path.join(self.tmp, name)
        with open(os.open(path, os.O_CREAT | os.O_WRONLY, 0o600), "w") as f:
            f.write(text)
        return path

    def check(self, name: str, good: bool, extra: object = "") -> None:
        self.bad += not good
        print("ok  " if good else "FAIL", name, "" if good else str(extra)[:600], flush=True)

    def code(self) -> str:
        """A one-time code never used before (each works once)."""
        while int(time.time() // 30) <= self.last_code:
            time.sleep(0.5)
        self.last_code = int(time.time() // 30)
        h = hmac.new(self.seed, struct.pack(">Q", self.last_code), hashlib.sha1).digest()
        o = h[-1] & 15
        return f"{(struct.unpack('>I', h[o:o + 4])[0] & 0x7FFFFFFF) % 10**6:06d}"

    # ----- koined -----

    def start(self, binary: str, label: str) -> bool:
        log = open(os.path.join(self.tmp, f"koined-{label}.log"), "wb")
        self.proc = subprocess.Popen(
            [binary, "--db", self.db, "--public-listen", f"127.0.0.1:{self.port}",
             "--internal-listen", f"127.0.0.1:{self.internal}",
             "--public-broker-url", "mqtts://bus.example.com", "--public-api-url", "https://bus.example.com",
             "--broker-host", "127.0.0.1", "--broker-port", "1",
             "--internal-password-file", self.files[0], "--admin-user", "admin",
             "--admin-password-file", self.files[1], "--admin-totp-secret-file", self.files[2]],
            stdout=log, stderr=log, stdin=subprocess.DEVNULL, start_new_session=True,
            env={"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "SQLITE_TMPDIR": self.data})
        began = time.monotonic()
        while time.monotonic() - began < 300:
            try:
                urllib.request.urlopen(f"http://127.0.0.1:{self.port}/healthz", timeout=2)
                break
            except OSError:
                if self.proc.poll() is not None:
                    break
                time.sleep(0.05)
        else:
            self.stop()
        alive = self.proc.poll() is None
        self.check(f"{label}: starts", alive, self.log_tail(label))
        if alive:
            try:
                self.sign_in()
                self.check(f"{label}: signs in", True)
            except (OSError, KeyError, ValueError) as e:
                self.check(f"{label}: signs in", False, e)
                return False
        return alive

    def log_tail(self, label: str) -> str:
        try:
            with open(os.path.join(self.tmp, f"koined-{label}.log"), errors="replace") as f:
                return f.read()[-600:]
        except OSError:
            return ""

    def stop(self) -> None:
        if self.proc and self.proc.poll() is None:
            try:
                os.killpg(self.proc.pid, signal.SIGTERM)
                self.proc.wait(timeout=20)
            except (ProcessLookupError, subprocess.TimeoutExpired):
                try:
                    os.killpg(self.proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                self.proc.wait()
        self.proc = None
        self.headers = {}

    def sign_in(self) -> None:
        ticket = self.call("POST", "auth/login", {"username": "admin", "password": self.password})[1]["ticket"]
        _, body, head = self.call("POST", "auth/totp", {"ticket": ticket, "code": self.code()}, heads=True)
        self.headers = {"cookie": head["set-cookie"].split(";")[0], "x-koine-csrf": body["csrf"]}

    def call(self, method: str, path: str, body=None, headers=None, heads=False):
        r = urllib.request.Request(
            f"http://127.0.0.1:{self.port}/api/v1/{path}", method=method,
            data=None if body is None else json.dumps(body).encode(),
            headers={"content-type": "application/json", **(self.headers if headers is None else headers)})
        try:
            a = urllib.request.urlopen(r, timeout=20)
        except urllib.error.HTTPError as e:
            a = e
        t = a.read().decode()
        try:
            t = json.loads(t)
        except ValueError:
            pass
        return (a.status, t, a.headers) if heads else (a.status, t)

    def lists(self, label: str) -> None:
        for path in ("admin/audit", "admin/agents"):
            status, body = self.call("GET", path)
            self.check(f"{label}: {path} answers", status == 200, (status, body))

    # ----- the data folder -----

    def on_disk(self, what: str) -> list[str]:
        found = []
        for name in os.listdir(self.data):
            with open(os.path.join(self.data, name), "rb") as f:
                if what.encode() in f.read():
                    found.append(name)
        return found

    def no_secrets(self, label: str) -> None:
        for name, value in (("admin password", self.password), ("TOTP seed", self.totp),
                            ("internal password", self.internal_password)):
            self.check(f"{label}: the {name} is not in the data folder", not self.on_disk(value), self.on_disk(value))

    def put_approvals(self, names: list[str]) -> bool:
        """Tool approvals as koined stores them, while it is stopped."""
        until = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(minutes=9)).isoformat()
        try:
            c = sqlite3.connect(self.db)
            for n in names:
                request = {"id": n, "agent": "team:m-ann", "conversation": "c1", "tool": "run_command",
                           "summary": f"deploy --password {SECRET}", "truncated": False,
                           "cwd": f"/srv/{PLACE}", "expires_at": until}
                c.execute("INSERT INTO tool_approvals (id, peer, conversation, expires_at, request) VALUES (?,?,?,?,?)",
                          (n, "team:m-ann", "c1", until, json.dumps(request)))
            c.commit()
            c.close()
            return True
        except sqlite3.Error as e:
            print(f"note: no tool approvals to try ({e})")
            return False

    # ----- the run -----

    def main(self) -> int:
        old, new = f"{self.version}", "new"
        if not self.start(self.old, f"{old} makes the data"):
            return 1
        self.call("POST", "admin/namespaces", {"name": "team"})
        invite = self.call("POST", "admin/invites", {"namespace": "team", "name": "m"})[1]
        machine = self.call("POST", "enroll", {"invite_token": invite["token"], "machine": True}, headers={})[1]["token"]
        key = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
        agent = self.call("POST", "machine/agents", {"agent_id": "m-ann", "public_key": key},
                          headers={"authorization": f"Bearer {machine}"})[1]
        self.check(f"{old}: an enrolled agent", isinstance(agent, dict) and "token" in agent, agent)
        self.stop()
        approvals = self.put_approvals(["waiting"])

        if not self.start(self.new, f"{new} on {old}'s data"):
            return 1
        self.lists(new)
        if approvals:
            status, waiting = self.call("GET", "admin/approvals")
            self.check(f"{new}: the waiting approval is whole",
                       status == 200 and len(waiting) == 1 and SECRET in json.dumps(waiting), (status, waiting))
            status, _ = self.call("POST", "admin/approvals/waiting", {"approved": False, "reason": "invented-reason"})
            self.check(f"{new}: it is answered", status == 204, status)
        self.stop()
        if approvals:
            for what in (SECRET, PLACE):
                self.check(f"{new}: once answered, {what} is nowhere in the data folder", not self.on_disk(what),
                           self.on_disk(what))
        self.no_secrets(new)

        if self.start(self.old, f"back on {old}"):
            self.lists(f"back on {old}")
            self.stop()
        if self.start(self.new, f"{new} again"):
            self.lists(f"{new} again")
            self.stop()
        self.no_secrets("at the end")
        print("ALL AS EXPECTED" if not self.bad else f"{self.bad} FAILED", flush=True)
        return 1 if self.bad else 0


def main(argv: list[str]) -> int:
    if len(argv) != 3 or not all(os.access(p, os.X_OK) for p in argv[:2]):
        print(__doc__, file=sys.stderr)
        return 2
    run = Run(os.path.abspath(argv[0]), os.path.abspath(argv[1]), argv[2])

    def on_signal(number, _frame):
        raise KeyboardInterrupt(signal.Signals(number).name)

    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(number, on_signal)
    try:
        return run.main()
    except KeyboardInterrupt:
        print("stopped")
        return 130
    finally:
        run.stop()
        shutil.rmtree(run.tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
