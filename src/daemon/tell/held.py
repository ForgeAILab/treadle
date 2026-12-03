"""Codex 0.166 startup submission, using the footer captured in codex_0166_held."""
import json
import os
import select
import sys
import time
import tty

_, mode, journal = sys.argv[1:]
draft = "someone else's draft" if mode == "held_user" else ""
confirmed = mode == "held_user"
ready = False
receipt = ""
buffer = b""
submitted_at = None
paste_number = 1


def record(event, value):
    with open(journal, "a") as output:
        output.write(json.dumps({"event": event, "value": value}) + "\n")


def draw():
    body = draft if len(draft) < 100 else "[Pasted text #%d +5 lines]" % paste_number
    rows = ["  >_ OpenAI Codex (v0.166.0)", ""]
    if receipt:
        rows.append("› " + receipt[:90].replace("\n", " "))
    rows.append("› " + body)
    row, col = len(rows), 3 + len(body)
    if confirmed and mode != "held_unknown":
        rows += ["", "  Waiting for startup  · esc cancel"]
    os.write(1, ("\x1b[2J\x1b[H" + "\r\n".join(rows) + "\x1b[%d;%dH" % (row, col)).encode())


def finish_startup():
    global ready, confirmed, receipt, draft
    ready = True
    if confirmed:
        receipt, draft, confirmed = draft, "", False
        record("delivered", receipt)
    draw()


def key(value):
    global confirmed, submitted_at, ready, paste_number
    record("key", value.decode(errors="replace"))
    if value == b"\x04":
        finish_startup()
    elif value == b"\x05":
        ready, confirmed = True, False
        draw()
    elif value == b"\x06":
        paste_number += 1
        draw()
    elif value == b"\x18":
        sys.exit(1)
    elif value == b"\x1b":
        confirmed = False
        draw()
    elif value == b"\r" and draft:
        if not confirmed:
            confirmed = True
            submitted_at = time.monotonic()
            if ready:
                finish_startup()
            else:
                draw()


tty.setraw(0)
os.write(1, b"\x1b[?2004h")
draw()
while True:
    if mode == "held_auto" and confirmed and time.monotonic() - submitted_at >= 1.2:
        finish_startup()
    readable, _, _ = select.select([0], [], [], .02)
    if not readable:
        if buffer == b"\x1b":
            buffer = b""
            key(b"\x1b")
        continue
    data = os.read(0, 65536)
    if not data:
        break
    buffer += data
    if buffer.startswith(b"\x1b[200~"):
        end = buffer.find(b"\x1b[201~")
        if end < 0:
            continue
        draft = buffer[6:end].decode()
        record("text", draft)
        buffer = buffer[end + 6:]
        draw()
    while buffer and not b"\x1b[200~".startswith(buffer):
        value, buffer = buffer[:1], buffer[1:]
        key(value)
