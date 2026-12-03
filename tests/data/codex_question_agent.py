"""Repaint the recorded Codex question screens and journal terminal input."""
import json
import os
from pathlib import Path
import sys
import tty

mode, journal = sys.argv[1:]
free_text = mode.startswith("text")
fixtures = Path(__file__).parent / (
    "codex_0166_free_text_question" if free_text else "codex_0166_queued_question"
)
main = (fixtures / "footer.txt").read_text().splitlines()
panel = (fixtures / "panel.txt").read_text().splitlines()
selected = 0
draft = "someone else's answer" if mode == "text-draft" else ""
opened = False
answered = None
buffer = b""


def record(event, value):
    with open(journal, "a") as output:
        output.write(json.dumps({"event": event, "value": value}) + "\n")


def draw():
    rows = list(panel if opened else main)
    if opened and free_text:
        if draft:
            rows = [row.replace("Type your answer", draft) for row in rows]
    elif opened:
        for index, row in enumerate(rows):
            clean = row.strip().lstrip("›").strip()
            if clean[:2] in ("1.", "2.", "3.", "4."):
                number = int(clean[0]) - 1
                if number == 3 and draft:
                    clean = "4. " + draft
                rows[index] = ("  › " if number == selected else "    ") + clean
        if mode == "stale":
            rows = [row.replace("Which fixture color should we use?", "Which changed color should we use?") for row in rows]
    if answered is not None and mode not in ("text-unconfirmed", "text-unrecognised-receipt"):
        rows = ["accepted:" + answered.splitlines()[0][:80], "› Ask Codex to do anything"]
    if answered is not None and mode == "text-unrecognised-receipt":
        rows = [row.replace("? 1 question", "? unknown questions") for row in rows]
    if mode == "draft" and not opened:
        rows = [row.replace("› Ask Codex to do anything", "› someone else's draft") for row in rows]
    if opened and mode == "text-stale":
        rows = [row.replace("The final check’s", "The changed check’s") for row in rows]
    if opened and (mode in ("unrecognised", "text-unrecognised") or (mode == "text-unrecognised-draft" and draft)):
        rows = [row.replace("enter submit", "return submit") for row in rows]
    row = next((i for i, line in reversed(list(enumerate(rows))) if line.startswith("›")), len(rows) - 1)
    os.write(1, ("\x1b[?2004h\x1b[2J\x1b[H" + "\r\n".join(rows) + f"\x1b[{row + 1};3H").encode())


tty.setraw(0)
draw()
while True:
    data = os.read(0, 65536)
    if not data:
        break
    buffer += data
    while buffer:
        if buffer.startswith(b"\x1b[200~"):
            end = buffer.find(b"\x1b[201~")
            if end < 0:
                break
            draft = buffer[6:end].decode()
            record("paste", draft)
            if mode == "text-draft-mismatch":
                draft = "a different draft"
            buffer = buffer[end + 6:]
        elif buffer.startswith(b"\x1b"):
            keys = [b"\x1b[1;2D", b"\x1b[1;2C", b"\x1b[A", b"\x1b[B"]
            key = next((key for key in keys if buffer.startswith(key)), None)
            if key is None:
                break
            record("key", key.decode())
            buffer = buffer[len(key):]
            if key == keys[0] and mode != "timeout":
                if mode == "exited":
                    sys.exit(0)
                opened = True
            elif key == keys[1]:
                opened = False
            elif opened and mode != "selection-timeout":
                selected = max(0, min(3, selected + (1 if key == keys[3] else -1)))
        else:
            byte, buffer = buffer[:1], buffer[1:]
            record("key", byte.decode(errors="replace"))
            if byte == b"\r" and opened:
                answered = draft if free_text else ["Amber (Recommended)", "Blue", "Green", draft][selected]
                record("answer", answered)
                opened = False
            elif opened:
                draft += byte.decode(errors="replace")
        draw()
