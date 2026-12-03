"""Independent pinned V1 wire client used by the upgrade fixture."""
import json
from pathlib import Path
import socket
import struct

V1 = json.loads(Path(__file__).with_name("v1.json").read_text())


class Peer:
    def __init__(self, directory, server="fixture", major=1, minor=0, required=None):
        manifest = json.loads((directory / "host.json").read_text())
        self.host, self.server, self.sequence = manifest["identity"], server, 0
        self.socket = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.socket.settimeout(10)
        self.socket.connect(manifest["socket"])
        self.control({"type": "hello", "body": {"expected_host": self.host, "server": server,
            "credential": (directory / "credential").read_text(), "compatibility": {
                "versions": [{"major": major, "min_minor": 0, "max_minor": minor}],
                "supported": V1["supported"] + ["upgrade-fixture-v1"],
                "required": required if required is not None else V1["required"]}}})
        kind, reply = self.receive()
        assert kind == 1 and reply["type"] == "welcome", reply
        self.welcome = reply["body"]
        self.epoch = self.welcome["epoch"]
        self.events = []

    def exact(self, count):
        data = bytearray()
        while len(data) < count:
            chunk = self.socket.recv(count - len(data))
            if not chunk:
                raise EOFError("host disconnected")
            data.extend(chunk)
        return bytes(data)

    def receive(self):
        size, = struct.unpack(">I", self.exact(4))
        assert 0 < size <= 1024 * 1024
        payload = self.exact(size)
        if payload[0] == 1:
            return 1, json.loads(payload[1:])
        assert payload[0] in (2, 3, 4)
        length, = struct.unpack(">I", payload[1:5])
        assert 0 < length <= 4096
        return payload[0], (json.loads(payload[5:5+length]), payload[5+length:])

    def control(self, value):
        payload = b"\x01" + json.dumps(value, separators=(",", ":")).encode()
        self.socket.sendall(struct.pack(">I", len(payload)) + payload)

    def context(self):
        self.sequence += 1
        return dict(host=self.host, server=self.server, epoch=self.epoch, sequence=self.sequence)

    def request(self, command):
        context = self.context()
        self.control({"type": "request", "body": dict(context=context, command=command)})
        return dict(epoch=self.epoch, sequence=self.sequence)

    def reply(self, key):
        while True:
            kind, value = self.receive()
            if kind == 1 and value["type"] == "reply" and value["body"]["key"] == key:
                return value["body"]
            self.events.append((kind, value))

    def rpc(self, command):
        value = self.reply(self.request(command))
        assert value["result"] != "error", value
        return value["data"]

    def input_frame(self, target, data, generation, context=None):
        header = dict(context=context or self.context(), target=target, source="human",
                      expected_generation=generation)
        metadata = json.dumps(header, separators=(",", ":")).encode()
        payload = b"\x02" + struct.pack(">I", len(metadata)) + metadata + data
        return struct.pack(">I", len(payload)) + payload, header["context"]

    def input(self, target, data, generation, wait=True):
        frame, context = self.input_frame(target, data, generation)
        self.socket.sendall(frame)
        key = {k: context[k] for k in ("epoch", "sequence")}
        return self.reply(key) if wait else (frame, key)

    def snapshot(self, target):
        result = self.rpc(dict(op="attach_canonical", target=target))
        checkpoint, data = result["checkpoint"], bytearray()
        started = False
        while len(data) < checkpoint["bytes"]:
            kind, value = self.receive()
            if kind == 1 and value["type"] == "checkpoint":
                assert value["body"] == checkpoint
                started = True
            elif kind == 4:
                header, part = value
                assert started and header["checkpoint"] == checkpoint["id"]
                assert header["target"] == target and header["offset"] == len(data)
                data.extend(part)
            else:
                self.events.append((kind, value))
        assert len(data) == checkpoint["bytes"]
        return result, bytes(data)

    def close(self):
        self.socket.close()
