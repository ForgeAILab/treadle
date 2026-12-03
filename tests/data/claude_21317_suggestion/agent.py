"""Replay a captured Claude composer, then journal paste and submit input."""
import json
import os
from pathlib import Path
import sys
import tty

agent, mode, journal = sys.argv[1:]
assert agent == "claude"
capture = {
    "claude_capture_suggestion": "suggestion.ansi",
    "claude_capture_draft": "draft.ansi",
    "claude_capture_draft_at_start": "draft-at-start.ansi",
}[mode]


def record(event, value):
    with open(journal, "a") as output:
        output.write(json.dumps({"event": event, "value": value}) + "\n")


def draw(transcript, draft):
    text = "\x1b[2J\x1b[H"
    if transcript:
        text += "❯ " + transcript + "\r\n⏺ Received\r\n\r\n"
    text += "❯ " + draft + "\x1b[?2004h"
    os.write(1, text.encode())


tty.setraw(0)
os.write(1, Path(__file__).with_name(capture).read_bytes())
buffer = b""
draft = ""
transcript = ""
while True:
    data = os.read(0, 65536)
    if not data:
        break
    buffer += data
    while buffer:
        if buffer.startswith(b"\x1b[200~"):
            end = buffer.find(b"\x1b[201~", 6)
            if end == -1:
                break
            draft = buffer[6:end].decode()
            buffer = buffer[end + 6:]
            record("text", draft)
            draw(transcript, draft)
        elif b"\x1b[200~".startswith(buffer):
            break
        else:
            key, buffer = buffer[:1], buffer[1:]
            record("key", key.decode(errors="replace"))
            if key == b"\r" and draft:
                transcript, draft = draft, ""
                draw(transcript, draft)
