#!/usr/bin/env python3
"""Exercise a disposable daemon over real tailnet TLS; never use the user's server."""
import argparse
import base64
import hashlib
import hmac
import http.client
import ipaddress
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import struct
import subprocess
import tempfile
import time
import uuid


class PinMismatch(Exception):
    pass


def usable_address(value):
    address = ipaddress.ip_address(value)
    return address.version == 4 and address in ipaddress.ip_network("100.64.0.0/10") and not any(
        address in ipaddress.ip_network(network)
        for network in ("100.100.0.0/24", "100.100.100.0/24", "100.115.92.0/23"))


def certificate_pin(certificate):
    public_key = subprocess.check_output(
        ["openssl", "x509", "-inform", "DER", "-pubkey", "-noout"], input=certificate)
    spki = subprocess.check_output(
        ["openssl", "pkey", "-pubin", "-outform", "DER"], input=public_key)
    return base64.urlsafe_b64encode(hashlib.sha256(spki).digest()).rstrip(b"=").decode()


class Fixture:
    def __init__(self, root, cli):
        self.root, self.cli = root, cli
        self.repo = root / "repo"
        self.repo.mkdir()
        self.endpoint = root / "home/run/treadle.sock"
        self.env = {key: value for key, value in os.environ.items() if not key.startswith("TREADLE_")}
        self.env.update(TREADLE_HOME=str(root / "home"), TREADLE_FIXTURE_RUN="1")
        self.daemon = None
        self.streams = []
        self.token = self.pin = None
        status = json.loads(subprocess.check_output(["tailscale", "status", "--json"], env=self.env))
        assert status.get("BackendState") == "Running", "Connect Tailscale on this Mac first"
        self.address = next(value for value in status["Self"]["TailscaleIPs"] if usable_address(value))
        with socket.socket() as reservation:
            reservation.bind((self.address, 0))
            self.port = reservation.getsockname()[1]
        assert self.port != 57420
        self.git("init", "-q", "-b", "main")
        (self.repo / "README").write_text("Disposable direct Tailscale fixture\n")
        self.git("add", "README")
        self.git("commit", "-qm", "Fixture baseline")

    def git(self, *args):
        return subprocess.check_output(["git", "-c", "user.name=Remote Fixture", "-c",
                                        "user.email=remote@example.invalid", *args],
                                       cwd=self.repo, env=self.env, text=True).strip()

    def start(self):
        with (self.root / "daemon.log").open("ab") as log:
            self.daemon = subprocess.Popen(
                [str(self.cli), "server", "--repo", str(self.repo), "--no-lease", "--no-restore"],
                cwd=self.repo, env=self.env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            try:
                return self.request("GET", "/api/remote/settings", local=True)
            except (OSError, http.client.HTTPException):
                assert self.daemon.poll() is None, "Disposable daemon exited"
                time.sleep(.05)
        raise RuntimeError("Disposable daemon did not start")

    def stop(self):
        for stream in self.streams:
            stream.close()
        self.streams.clear()
        if self.daemon is not None and self.daemon.poll() is None:
            self.daemon.terminate()
            try:
                self.daemon.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.daemon.kill()
                self.daemon.wait()

    def tls(self, pin=None):
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.check_hostname = False
        context.verify_mode = ssl.CERT_NONE
        context.minimum_version = ssl.TLSVersion.TLSv1_2
        context.set_alpn_protocols(["http/1.1"])
        raw = socket.create_connection((self.address, self.port), timeout=10)
        stream = None
        try:
            stream = context.wrap_socket(raw, server_hostname=None)
            assert stream.selected_alpn_protocol() == "http/1.1"
            actual = certificate_pin(stream.getpeercert(binary_form=True))
            # Only the QR/stored SPKI authorizes application bytes, including bootstrap secrets.
            if not hmac.compare_digest(actual, pin if pin is not None else self.pin):
                stream.close()
                raise PinMismatch("Mac identity changed. Pair again.")
            return stream
        except BaseException:
            (stream if stream is not None else raw).close()
            raise

    def request(self, method, path, body=None, *, local=False, project=None,
                expected=200, bearer=None, pin=None):
        connection = http.client.HTTPConnection(self.address, self.port, timeout=15)
        if local:
            connection.sock = socket.socket(socket.AF_UNIX)
            connection.sock.settimeout(15)
            connection.sock.connect(str(self.endpoint))
        else:
            connection.sock = self.tls(pin)
        headers = {"Content-Type": "application/json"}
        credential = self.token if bearer is None else bearer
        if not local and credential:
            headers["Authorization"] = "Bearer " + credential
        if project:
            headers["X-Treadle-Project"] = project
        try:
            connection.request(method, path, json.dumps(body) if body is not None else None, headers)
            response = connection.getresponse()
            value = json.loads(response.read(8 * 1024 * 1024 + 1))
            statuses = expected if isinstance(expected, tuple) else (expected,)
            assert response.status in statuses, (method, path, response.status, value.get("error", {}).get("code"))
            return value
        finally:
            connection.close()

    def websocket(self, path, project=None):
        stream = self.tls()
        try:
            key = base64.b64encode(secrets.token_bytes(16)).decode()
            headers = f"Authorization: Bearer {self.token}\r\n"
            if project:
                headers += f"X-Treadle-Project: {project}\r\n"
            stream.sendall((f"GET {path} HTTP/1.1\r\nHost: {self.address}:{self.port}\r\n"
                            "Upgrade: websocket\r\nConnection: Upgrade\r\n"
                            f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n"
                            + headers + "\r\n").encode())
            header = b""
            while not header.endswith(b"\r\n\r\n"):
                part = stream.recv(1)
                assert part and len(header) < 16384, "Invalid WebSocket upgrade"
                header += part
            assert header.split(b"\r\n", 1)[0] == b"HTTP/1.1 101 Switching Protocols", "WSS upgrade refused"
            fields = dict(line.split(b":", 1) for line in header.split(b"\r\n")[1:] if b":" in line)
            accept = base64.b64encode(hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest())
            assert {k.lower(): v.strip() for k, v in fields.items()}[b"sec-websocket-accept"] == accept
            self.streams.append(stream)
            return stream
        except BaseException:
            stream.close()
            raise

    @staticmethod
    def frame(stream):
        def exact(count):
            data = b""
            while len(data) < count:
                part = stream.recv(count - len(data))
                assert part, "WSS closed before expected frame"
                data += part
            return data
        opcode, length = exact(2)
        assert not length & 128, "Server frames must be unmasked"
        length &= 127
        if length == 126:
            length = struct.unpack("!H", exact(2))[0]
        elif length == 127:
            length = struct.unpack("!Q", exact(8))[0]
        assert length <= 8 * 1024 * 1024
        return opcode & 15, exact(length)

    def until_frame(self, stream, predicate):
        for _ in range(100):
            opcode, payload = self.frame(stream)
            if predicate(opcode, payload):
                return payload
        raise AssertionError("Expected WSS frame not observed")

    def verify(self):
        settings = self.start()
        assert not settings["enabled"]
        settings = self.request("PATCH", "/api/remote/settings", {"enabled": True, "port": self.port}, local=True)
        assert settings["availability"] == "listening_not_verified"
        assert settings["tailscale_address"] == self.address
        assert settings["origin"] == f"https://{self.address}:{self.port}"
        self.pin = settings["tls_spki_sha256"]
        assert len(self.pin) == 43
        self.request("POST", "/api/remote/pairings", {}, local=True, expected=409)
        probe = self.request("POST", "/api/remote/probes", {}, local=True)
        settings = self.request("POST", f'/api/remote/probes/{probe["probe_id"]}/complete', {}, local=True)
        assert settings["availability"] == "available"
        print("PASS: disposable server binds the real Tailscale IPv4 on a non-default port and passes pinned TLS self-check", flush=True)

        pairing = self.request("POST", "/api/remote/pairings", {}, local=True)
        qr = json.loads(json.dumps(pairing["qr"]))
        assert set(qr) == {"version", "origin", "machine_id", "secret", "expires_at", "tls_spki_sha256"}
        assert qr["tls_spki_sha256"] == self.pin and qr["origin"] == settings["origin"]
        assert qr["expires_at"] > int(time.time() * 1000)
        submit = {"version": 1, "machine_id": qr["machine_id"], "secret": qr["secret"], "device_name": "Disposable I6 phone"}
        try:
            self.request("POST", "/api/remote/v1/pair", submit, pin="A" * 43)
        except PinMismatch:
            pass
        else:
            raise AssertionError("Wrong pin accepted")
        status_path = "/api/remote/pairings/" + pairing["pairing_id"]
        assert self.request("GET", status_path, local=True)["state"] == "qr"
        print("PASS: wrong SPKI pin refuses before HTTP; the QR remains unconsumed", flush=True)

        credential = self.request("POST", "/api/remote/v1/pair", submit)
        assert credential["machine_id"] == qr["machine_id"]
        self.token = credential["token"]
        device = credential["device_id"]
        local = self.request("GET", status_path, local=True)
        assert local["state"] == "paired" and local["device_id"] == device
        session = self.request("GET", "/api/remote/v1/session")
        assert session["device"]["device_id"] == device
        print("Daemon session build:", session["build_id"], flush=True)
        print("PASS: QR payload pin, one-scan credential issuance and matching local paired-device status", flush=True)

        snapshot = self.request("GET", "/api/remote/v1/snapshot")
        project = snapshot["projects"][0]["project_id"]
        events = self.websocket("/api/remote/v1/events")
        baseline = json.loads(self.frame(events)[1])
        assert baseline["type"] == "snapshot" and baseline["snapshot"]["machine_id"] == qr["machine_id"]
        task = self.request("POST", "/api/tasks", {"title": "I6 plan", "name": "i6-plan", "module": "manual",
                            "prompt": "Disposable plan", "steps": ["Implement fixture"], "review": False}, local=True, project=project)
        self.request("POST", f'/api/tasks/{task["id"]}/plan/ready', {}, local=True, project=project)
        detail = self.request("GET", f'/api/tasks/{task["id"]}/plan', project=project)
        context = detail["task"]["remote_context"]
        request_id = str(uuid.uuid4())
        action = {"request_id": request_id, "project_id": project, "target": task["id"], "action": "plan_approve",
                  "expected": {key: context[key] for key in ("task_revision", "plan_revision")}, "body": {}}
        outcome = self.request("POST", "/api/remote/v1/actions", action, expected=(200, 202))
        deadline = time.monotonic() + 15
        while outcome["state"] == "pending" and time.monotonic() < deadline:
            time.sleep(.1)
            outcome = self.request("GET", "/api/remote/v1/actions/" + request_id, expected=(200, 202))
        assert outcome["state"] == "completed" and outcome["result"]["kind"] == "task"
        assert self.request("GET", f'/api/tasks/{task["id"]}', project=project)["plan"]["state"] == "approved"
        self.until_frame(events, lambda op, data: op == 1 and json.loads(data).get("type") == "changes"
                         and any(row["id"] == task["id"] for row in json.loads(data).get("tasks", [])))
        print("PASS: authenticated HTTPS snapshot, WSS baseline/live changes and a guarded plan approval", flush=True)

        shell = self.request("POST", "/api/tasks/root/shells", {"title": "I6 terminal", "command": "/bin/cat"}, local=True, project=project)
        target = shell["id"]
        terminal = self.websocket(f"/api/shells/{target}/term", project)
        self.until_frame(terminal, lambda op, data: op == 2 and bool(data))
        control = f"/api/remote/v1/terminals/{target}/control"
        self.request("POST", control, {"mode": "type"}, project=project)
        assert self.request("GET", control, project=project)["control"]["controller"]["device_id"] == device
        self.request("POST", f"/api/terminals/{target}/input", {"text": "I6 typed\n", "paste": True}, project=project)
        output = bytearray()
        def typed_output(opcode, data):
            if opcode == 2:
                output.extend(data)
                assert len(output) <= 1024 * 1024
            return b"I6 typed" in output
        self.until_frame(terminal, typed_output)
        screen = self.request("GET", f"/api/terminals/{target}/screen", project=project)
        assert "I6 typed" in str(screen["lines"])
        print("PASS: pinned WSS terminal export, Type ownership and actual PTY input/output", flush=True)

        old_epoch = snapshot["cursor"]["epoch"]
        self.stop()
        settings = self.start()
        assert settings["tls_spki_sha256"] == self.pin
        snapshot = self.request("GET", "/api/remote/v1/snapshot")
        assert snapshot["cursor"]["epoch"] != old_epoch
        events = self.websocket("/api/remote/v1/events")
        assert json.loads(self.frame(events)[1])["type"] == "snapshot"
        print("PASS: restart/reconnect retains the certificate pin and paired credential, with a fresh WSS baseline", flush=True)
        audit = self.request("GET", "/api/remote/audit?offset=0&limit=100", local=True)
        assert any(row["device_id"] == device and row["action"] == "plan_approve" for row in audit["records"])
        self.request("DELETE", "/api/remote/devices/" + device, local=True)
        self.until_frame(events, lambda op, data: op == 8 and len(data) >= 2 and struct.unpack("!H", data[:2])[0] == 4001)
        self.request("GET", "/api/remote/v1/session", expected=401)
        devices = self.request("GET", "/api/remote/devices", local=True)["devices"]
        assert next(row for row in devices if row["device_id"] == device)["revoked_at"] is not None
        print("PASS: local audit confirms the action; revoke closes WSS with 4001 and rejects the paired bearer", flush=True)
        print("NOT VERIFIED: physical QR camera, iPhone TLS/WSS, user tabs, phone VPN-off behavior and reinstall persistence", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=Path(__file__).resolve().parents[1] / ".build/daemon-target/debug/treadle")
    args = parser.parse_args()
    cli = args.cli.resolve(strict=True)
    print("Daemon binary SHA-256:", hashlib.sha256(cli.read_bytes()).hexdigest(), flush=True)
    with tempfile.TemporaryDirectory(prefix="treadle-i6-", dir="/private/tmp") as directory:
        fixture = Fixture(Path(directory), cli)
        try:
            fixture.verify()
        finally:
            fixture.stop()
    print("PASS: disposable daemon stopped and its home/project removed", flush=True)


if __name__ == "__main__":
    main()
