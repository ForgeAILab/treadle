"""Claude composer that ignores the first Enter without repainting."""
import json
import os
import sys
import tty

_, mode, journal = sys.argv[1:]
busy = mode == "busy_quiet_retry"
draft = ""
receipt = ""
buffer = b""
attempts = 0


def record(event, value):
    with open(journal, "a") as output:
        output.write(json.dumps({"event": event, "value": value}) + "\n")


def draw():
    rows = receipt.split("\r\n") if receipt else []
    if busy:
        rows.append("Working (esc to interrupt)")
    rows.append("❯ " + draft)
    row, col = len(rows), 3 + len(draft)
    rows.append("enter submit")
    os.write(1, ("\x1b[2J\x1b[H" + "\r\n".join(rows) + "\x1b[%d;%dH" % (row, col)).encode())


tty.setraw(0)
os.write(1, b"\x1b[?2004h")
draw()
while True:
    buffer += os.read(0, 65536)
    if buffer.startswith(b"\x1b[200~"):
        end = buffer.find(b"\x1b[201~")
        if end < 0:
            continue
        draft = buffer[6:end].decode()
        record("text", draft)
        buffer = buffer[end + 6:]
        draw()
    while buffer.startswith(b"\r"):
        buffer = buffer[1:]
        attempts += 1
        record("key", "\r")
        if attempts == 1:
            if mode == "changed_quiet_retry":
                draft = "someone else's draft"
                draw()
            continue
        receipt = "❯ " + draft
        if busy:
            receipt += "\r\n  ctrl+enter to send now"
        draft = ""
        draw()
