#!/usr/bin/env python3
"""A stand-in `claude` for the agent-glance fixture.

It titles its chat with a spinner-prefixed OSC 0 title, draws a Claude-like
screen (transcript, composer box, footer), writes its words to a transcript
under $HOME/.claude/projects and reports its state with OSC 7501. The scene
(working, question or idle) comes from $HOME/glance-modes.json, keyed by
the task id in TREADLE_TASK.
"""
import base64
import datetime
import json
import os
import pathlib
import select
import sys
import termios
import time
import tty

args = sys.argv[1:]
if args[:1] == ["--version"]:
    print("2.1.0 (Claude Code)")
    sys.exit(0)


def flag(name):
    return args[args.index(name) + 1] if name in args[:-1] else None


session = flag("--session-id") or flag("--resume") or "fixture-session"
home = pathlib.Path(os.environ["HOME"])
task = os.environ.get("TREADLE_TASK", "")


def assigned():
    try:
        return json.loads((home / "glance-modes.json").read_text()).get(task)
    except (OSError, ValueError):
        return None


# The scene names each workspace's mode once the daemon has given it an id.
while (mode := assigned()) is None:
    time.sleep(0.2)

SCENES = {
    "working": {
        "title": "Fix lease expiry",
        "said": [
            "I'll trace where the lease is renewed.",
            "The renewal used the local clock, so a skewed host let the lease "
            "lapse early. I switched it to the server clock and added a skew "
            "test. Running the focused tests now.",
        ],
        "tool": ("Bash(cargo test lease)", "running 4 tests"),
        "state": "working",
    },
    "question": {
        "title": "Pick the migration order",
        "said": [
            "Both migrations touch the leases table.",
            "Should I run the backfill before the index change? The backfill "
            "is safer first but holds the table for about two minutes.",
        ],
        "tool": ("Read(migrations/0042_leases.sql)", "Read 38 lines"),
        "state": "blocked:kind=question:msg="
        + base64.b64encode(b"Run the backfill first?").decode(),
    },
    "idle": {
        "title": "Document the retry policy",
        "said": [
            "I'll write up how retries back off.",
            "Documented the retry policy in docs/retries.md: three attempts, "
            "doubling from 200 ms, capped at 5 s. Nothing else is pending.",
        ],
        "tool": ("Write(docs/retries.md)", "Wrote 24 lines"),
        "state": "idle",
    },
}
scene = SCENES[mode]


def transcript():
    path = home / ".claude/projects/-fixture" / f"{session}.jsonl"
    path.parent.mkdir(parents=True, exist_ok=True)
    now = datetime.datetime.now(datetime.timezone.utc)
    with path.open("a") as output:
        for index, text in enumerate(scene["said"]):
            at = now - datetime.timedelta(seconds=150 - 60 * index)
            stamp = at.strftime("%Y-%m-%dT%H:%M:%S.") + f"{at.microsecond // 1000:03d}Z"
            for line in [
                {"type": "assistant", "sessionId": session, "timestamp": stamp,
                 "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}},
                {"type": "assistant", "sessionId": session, "timestamp": stamp,
                 "message": {"role": "assistant", "content": [
                     {"type": "tool_use", "id": f"call-{index}", "name": "Bash", "input": {"command": "true"}}]}},
            ]:
                output.write(json.dumps(line) + "\n")


def wrap(text, width=88):
    lines, line = [], ""
    for word in text.split():
        if line and len(line) + 1 + len(word) > width:
            lines.append(line)
            line = word
        else:
            line = f"{line} {word}".strip()
    return lines + [line]


def draw(tick):
    out = sys.stdout
    spinner = "⠂⠐"[tick % 2]
    glyph = spinner if scene["state"] == "working" else "✳"
    out.write(f"\x1b]0;{glyph} {scene['title']}\x07")
    out.write("\x1b[2J\x1b[H")
    rows = ["❯ Pick up where the brief left off", ""]
    rows.append("⏺ " + scene["said"][0])
    rows.append("")
    rows.append("⏺ " + scene["tool"][0])
    rows.append("  ⎿  " + scene["tool"][1])
    rows.append("")
    body = wrap(scene["said"][1])
    rows.append("⏺ " + body[0])
    rows.extend("  " + line for line in body[1:])
    rows.append("")
    if scene["state"] == "working":
        rows.append(f"✶ Testing… ({12 + tick}s · ↓ 1.2k tokens · esc to interrupt)")
        rows.append("")
    rows.append("─" * 96)
    rows.append("❯ ")
    rows.append("─" * 96)
    rows.append("  ? for shortcuts")
    out.write("\r\n".join(rows))
    # Park the cursor in the composer, as Claude Code does.
    out.write(f"\x1b[{len(rows) - 2};3H")
    out.write(f"\x1b]7501;state={scene['state']}:app=claude\x07")
    out.flush()


transcript()
fd = sys.stdin.fileno()
saved = termios.tcgetattr(fd) if os.isatty(fd) else None
if saved:
    tty.setraw(fd)
tick = 0
try:
    while True:
        draw(tick)
        tick += 1
        # Only a working agent keeps painting; the others sit still.
        timeout = 1 if scene["state"] == "working" else None
        ready, _, _ = select.select([fd], [], [], timeout)
        if ready and not os.read(fd, 1024):
            break
finally:
    if saved:
        termios.tcsetattr(fd, termios.TCSADRAIN, saved)
