"""Prepare a disposable native fixture replaying a recorded Codex question."""
import argparse
import json
import pathlib
import plistlib
import shutil
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser()
parser.add_argument('--app', type=pathlib.Path, required=True)
args = parser.parse_args()
root = pathlib.Path(tempfile.mkdtemp(prefix='t247-question-', dir='/private/tmp'))
repo, home = root / 'project', root / 'home'
repo.mkdir()
home.mkdir()

def git(*args):
    return subprocess.check_output(['git', '-C', str(repo), *args], text=True, stderr=subprocess.DEVNULL).strip()

git('init', '-b', 'main')
git('config', 'user.name', 'Treadle Fixture')
git('config', 'user.email', 'fixture@example.invalid')
(repo / 'SPEC.md').write_text('---\nid: fixture\ntype: module-design\ntitle: Question fixture\n---\n\nDisposable Codex question replay.\n')
git('add', 'SPEC.md')
git('commit', '-m', 'Seed question fixture')
base = git('rev-parse', 'HEAD')
dot = repo / '.treadle'
dot.mkdir()
worktree = dot / 'worktrees' / 'verification'
worktree.parent.mkdir()
git('worktree', 'add', '-b', 'treadle/verification', str(worktree))
logs = home / '.codex/sessions/2026/10/31'
logs.mkdir(parents=True)
source = pathlib.Path(__file__).resolve().parents[3] / 'tests/data/codex_0166_questions/typed.jsonl'
log = logs / 'rollout-fixture-question.jsonl'
log.write_text('\n'.join(source.read_text().splitlines()[:6]) + '\n')
agent = root / 'codex-fixture'
agent.write_text('''#!/usr/bin/python3
import json, pathlib, sys
if '--version' in sys.argv:
    print('codex-cli 0.166.0 (recorded question fixture)')
    sys.exit(0)
print('Codex 0.166 recorded question fixture\\n')
print('Which verification should I run?\\n- Run focused tests\\n- Run full checks\\n')
print('› Ask Codex to do anything', flush=True)
for line in sys.stdin:
    path = pathlib.Path.home()/'.codex/sessions/2026/10/31/rollout-fixture-question.jsonl'
    with path.open('a') as out:
        out.write(json.dumps({'type':'response_item','payload':{'type':'message','role':'user','content':[{'type':'input_text','text':line}]}})+'\\n')
    print('Reply recorded.\\n› Ask Codex to do anything', flush=True)
''')
agent.chmod(0o755)
(dot / 'config.json').write_text(json.dumps({
    'agents': {'codex': {'command': str(agent)}},
    'profiles': {'codex': {'agent': 'codex', 'approval': 'ask'}},
    'review': {'enabled': False}, 'merge': {'auto': 'off'}, 'hibernate': 'off',
    'notify': {'waiting': False, 'stuck': False, 'done': False},
}))
now = int(time.time() * 1000)
(dot / 'state.json').write_text(json.dumps({'next_task': 2, 'tasks': [{
    'id': 't1', 'title': 'Verify the Codex question', 'label': 'Verification',
    'prompt': 'Disposable replay of a recorded Codex async question.',
    'module': 'fixture', 'manual': False, 'agent': 'codex', 'profile': 'codex',
    'review_enabled': False, 'worktree': str(worktree), 'branch': 'treadle/verification',
    'base_sha': base, 'created_at': now, 'dispatched_at': now,
    'hibernated': True, 'session': {'agent': 'codex', 'id': 'question'},
    'review': {'reviewer': 'fixture-review', 'state': 'passed', 'at_steps': 0,
               'requested_at': now, 'finished_at': now,
               'summary': 'Fixture record for report access; no review was run.'},
    'steps': [{'id': '1', 'title': 'Choose a verification', 'status': 'in_progress'}],
}]}))
bundle = root / 'Treadle Question Fixture.app'
(bundle / 'Contents/MacOS').mkdir(parents=True)
shutil.copy2(args.app.resolve(), bundle / 'Contents/MacOS/treadle-app')
(bundle / 'Contents/Info.plist').write_bytes(plistlib.dumps({
    'CFBundleIdentifier': 'dev.treadle.fixture.question', 'CFBundleName': 'Treadle Question Fixture',
    'CFBundleExecutable': 'treadle-app', 'CFBundlePackageType': 'APPL', 'CFBundleVersion': '1',
    'NSHighResolutionCapable': True,
}))
(root / 'fixture.json').write_text(json.dumps({'root':str(root), 'repo':str(repo), 'home':str(home)}))
print(root)
