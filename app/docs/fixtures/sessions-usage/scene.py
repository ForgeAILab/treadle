"""Capture a task-launched native Sessions fixture: scene.py PID light|dark.

Uses the installed Treadle CLI's AX frames and keyboard input.
The fixture app must have its own HOME and the appearance shim loaded.
"""
import atexit
import json
from pathlib import Path
import shutil
import subprocess
import sys

CLI = "/Applications/Treadle.app/Contents/MacOS/treadle"
pid, appearance = sys.argv[1:]
assert appearance in ("light", "dark")
output = Path(__file__).resolve().parent
receipts = []
atexit.register(lambda: (output / f"interactions-{appearance}.json").write_text(json.dumps(receipts, indent=2) + "\n"))


def command(*args):
    completed = subprocess.run([CLI, "cua", *args, "--pid", pid], capture_output=True, text=True)
    result = {"path": completed.stdout.strip()} if args[0] == "screenshot" and completed.returncode == 0 else json.loads(completed.stdout)
    record = result
    if args[0] == "ax":
        record = {"snapshot": result.get("snapshot"), "frame": result.get("frame"), "memory": [
            {key: value for key, value in node.items() if key != "children"}
            for node in nodes(result)
            if node.get("label", "").startswith(("Treadle memory", "Server:", "PTY hosts ·", "Agents:", "Shells and Run:", "Checks:", "Leftover hosts ·", "Left behind by tests"))
        ]}
    receipts.append({"command": list(args), "result": record})
    if completed.returncode:
        (output / f"interactions-{appearance}.json").write_text(json.dumps(receipts, indent=2) + "\n")
        raise RuntimeError(result)
    return result


def nodes(node):
    yield node
    for child in node.get("children", []):
        yield from nodes(child)


def ax():
    return command("ax", "--frames")


def click(label):
    tree = ax()
    memory = label.startswith("Treadle memory:")
    if memory:
        target = next(node for node in nodes(tree) if node.get("label", "").startswith("Treadle memory:"))
        command("click", "--element", f'{tree["snapshot"]}:{target["index"]}', "--mode", "background")
        return
    target = next(node for node in nodes(tree) if node.get("label") == label)
    frame = target["frame"]
    command("click", str(frame["x"] + frame["width"] / 2), str(frame["y"] + frame["height"] / 2), "--mode", "foreground")


def capture(name):
    result = command("screenshot")
    shutil.copyfile(result["path"], output / f"{name}-{appearance}.png")


if not any(node.get("label", "").startswith("Treadle memory:") for node in nodes(ax())):
    click("Sessions across all projects")
if any(node.get("label") == "Treadle memory breakdown" for node in nodes(ax())):
    command("key", "escape", "--mode", "foreground")
tree = ax()
total = next(node["label"] for node in nodes(tree) if node.get("label", "").startswith("Treadle memory:"))
capture("header")
click(total)
tree = ax()
labels = [node.get("label", "") for node in nodes(tree)]
for prefix in ("Server:", "PTY hosts ·", "Agents:", "Shells and Run:", "Checks:", "Leftover hosts ·"):
    assert any(label.startswith(prefix) for label in labels), prefix
assert "Left behind by tests or another Treadle home" in labels
capture("breakdown")
command("key", "escape", "--mode", "foreground")
assert not any(node.get("label") == "Treadle memory breakdown" for node in nodes(ax()))
capture("focus")
command("key", "enter", "--mode", "foreground")
assert any(node.get("label") == "Treadle memory breakdown" for node in nodes(ax()))
capture("keyboard")
command("key", "escape", "--mode", "foreground")
command("key", "space", "--mode", "foreground")
assert any(node.get("label") == "Treadle memory breakdown" for node in nodes(ax()))
(output / f"interactions-{appearance}.json").write_text(json.dumps(receipts, indent=2) + "\n")
print(json.dumps({"appearance": appearance, "total": total, "groups": [label for label in labels if ":" in label]}))
