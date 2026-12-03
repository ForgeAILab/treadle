"""A raw TUI fixture: composer, queue, delayed pastes, and receipt evidence."""
import json
import os
import select
import sys
import time
import tty
import unicodedata

agent, mode, journal = sys.argv[1:]
active = mode in ("busy", "busy_paste", "busy_now", "busy_hint", "busy_scroll", "busy_steer", "busy_tool", "busy_queue", "busy_repaint")
marker = "❯" if agent == "claude" else "›"
# Claude Code 2.1.314 while busy: queued items are painted above the spinner,
# the empty composer shows a hint, and a long draft scrolls inside its box.
claude_queue = agent == "claude" and mode in ("busy_hint", "busy_scroll", "busy_repaint")
draft = "someone else's draft" if mode == "draft" else ""
transcript = ["› repeat this message"] if mode in ("stale", "stale_alt") else []
if mode.startswith("restart_"):
    transcript = ["■ Conversation interrupted"]
queued = []
buffer = b""
in_paste = False
paste = b""
attempts = 0
paint_at = None
repaint_until = 0
navigation = 2 if mode in ("transcript", "transcript_draft", "transcript_stuck") else 1 if mode == "new_activity" else 0
if mode == "transcript_draft":
    draft = "someone else's draft"


def record(event, value):
    with open(journal, "a") as output:
        output.write(json.dumps({"event": event, "value": value}) + "\n")


def cell_width(text):
    return sum(
        0 if unicodedata.combining(char) else
        2 if unicodedata.east_asian_width(char) in ("W", "F") else 1
        for char in text
    )


def wrap_row(text, columns):
    rows = [""]
    used = 0
    for char in text:
        width = cell_width(char)
        if used + width > columns:
            rows.append("")
            used = 0
        rows[-1] += char
        used += width
    return rows


def draw():
    if navigation:
        rows = ["› earlier message", "answer", "› " + draft,
                "↑ previous · ↓ next · enter details · esc back" if navigation == 2 else "New activity · ↓ Back to bottom"]
        row, col = 0, 2
    elif mode == "dialog" or (mode == "dialog_after_paste" and draft):
        rows = ["Update available", "› 1. Update now", "  2. Skip"]
        row, col = 1, 2
    else:
        rows = list(transcript)
        if queued and claude_queue:
            for item in queued:
                rows += [marker + " " + item.replace("\n", " "), "  ctrl+enter to send now"]
        elif queued and mode == "busy_steer":
            rows += ["• Queued follow-up inputs"] + ["  ↳ " + item[:120].replace("\n", " ") for item in queued]
            rows += ["    ⇧← edit last queued message"]
        elif queued and agent in ("codex", "smith") and mode != "busy_queue":
            rows += ["Messages to be submitted after next tool call (press esc to interrupt and send immediately)"]
            rows += ["  ↳ " + item[:120].replace("\n", " ") for item in queued]
        elif queued:
            rows += ["Queued messages"] + ["  ↳ " + item[:120].replace("\n", " ") for item in queued]
        if active:
            rows += ["Working (esc to interrupt)"]
        row = len(rows)
        body = draft
        if draft and not claude_queue and (len(draft) > 100 or mode in ("paste", "busy_paste")):
            body = "[Pasted Content %s chars]" % len(draft)
        rows += [marker + " " + body.replace("\n", " ")]
        col = len(rows[-1])
        if claude_queue and queued and not draft:
            rows[-1] = marker + " Press up to edit queued messages"
            col = 2
        rows += ["tab queue · enter submit"]
    columns = os.get_terminal_size(1).columns
    wrapped = [wrap_row(line, columns) for line in rows]
    cursor_prefix = wrap_row(rows[row][:col], columns)
    # CSI cursor positions address physical cells, including wrapped preview rows.
    cursor_row = sum(len(line) for line in wrapped[:row]) + len(cursor_prefix) - 1
    cursor_col = min(cell_width(cursor_prefix[-1]), columns - 1)
    lines = wrap_row(draft.replace("\n", " "), columns - 2)
    if mode == "busy_scroll" and len(lines) > 2:
        # The box keeps its prompt marker and shows only the draft's last two rows.
        wrapped[row] = [marker + " " + lines[-2], "  " + lines[-1]]
        cursor_row = sum(len(line) for line in wrapped[:row]) + 1
        cursor_col = min(2 + cell_width(lines[-1]), columns - 1)
    output = "\x1b[2J\x1b[H" + "\r\n".join(line for group in wrapped for line in group)
    if time.monotonic() < repaint_until:
        cursor_row, cursor_col = 1, 2
    output += "\x1b[%d;%dH" % (cursor_row + 1, cursor_col + 1)
    os.write(1, output.encode())


def receive(text):
    global draft, paint_at
    draft += text.decode()
    record("text", text.decode())
    delay = 1.1 if mode == "slow_paste" else 0.25 if mode in ("paste", "busy_paste") else 0
    paint_at = time.monotonic() + delay
    if not paint_at:
        draw()


def key(value):
    global active, draft, attempts, repaint_until, paint_at, navigation
    record("key", value.decode(errors="replace"))
    if value == b"\x04":
        transcript.extend(marker + " " + item[:120].replace("\n", " ") for item in queued)
        queued.clear()
        draw()
        return
    if value == b"\x1b":
        if navigation:
            if mode != "transcript_stuck":
                navigation -= 1
            draw()
            return
        active = False
        if agent in ("codex", "smith") and mode != "busy_queue":
            transcript.extend(marker + " " + item[:120].replace("\n", " ") for item in queued)
            queued.clear()
        draw()
        return
    if not draft:
        return
    attempts += 1
    if (mode == "restart_never"
            or (mode == "restart_retry" and attempts == 1)
            or (mode == "restart_recover" and attempts <= 2)):
        return
    if mode in ("paste", "busy_paste") and attempts == 1:
        draw()
        return
    if mode == "never":
        draw()
        return
    if mode == "busy_steer":
        # Codex 0.166: Enter steers into the running turn, Tab queues a follow-up.
        if value == b"\r":
            transcript.append(marker + " " + draft[:120].replace("\n", " "))
        elif value == b"\t":
            queued.append(draft)
        else:
            return
        draft = ""
        draw()
        return
    expected = b"\r"
    if value != expected:
        return
    if mode in ("stale", "stale_alt"):
        draft = ""
        draw()
        return
    if active and not (agent == "smith" and mode == "busy_now"):
        queued.append(draft)
    else:
        transcript.append(marker + " " + draft[:120].replace("\n", " "))
    draft = ""
    if mode == "slow_submit":
        time.sleep(1.1)
    if mode == "busy_repaint":
        repaint_until = time.monotonic() + 0.03
        paint_at = repaint_until
        record("repaint", True)
    draw()


tty.setraw(0)
if mode == "stale_alt":
    os.write(1, b"\x1b[?1049h")
os.write(1, b"\x1b[?2004h")
draw()
while True:
    if paint_at is not None and time.monotonic() >= paint_at:
        paint_at = None
        draw()
    ready, _, _ = select.select([0], [], [], 0.02)
    if not ready:
        if buffer == b"\x1b":
            buffer = b""
            key(b"\x1b")
        continue
    data = os.read(0, 65536)
    if not data:
        break
    buffer += data
    while buffer:
        if in_paste:
            end = buffer.find(b"\x1b[201~")
            if end == -1:
                # Keep a possible split end marker for the next read.
                if len(buffer) > 6:
                    paste += buffer[:-6]
                    buffer = buffer[-6:]
                break
            paste += buffer[:end]
            buffer = buffer[end + 6:]
            in_paste = False
            receive(paste)
            paste = b""
        elif buffer.startswith(b"\x1b[200~"):
            buffer = buffer[6:]
            in_paste = True
        elif b"\x1b[200~".startswith(buffer):
            break
        else:
            value, buffer = buffer[:1], buffer[1:]
            if value in (b"\r", b"\t", b"\x1b", b"\x04"):
                key(value)
            else:
                receive(value)
