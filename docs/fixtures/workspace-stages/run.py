#!/usr/bin/env python3
"""Prepare, then release a two-stage shell fixture in an isolated app project."""
import argparse
import http.client
import json
from pathlib import Path
import shlex
import socket
import time

parser = argparse.ArgumentParser()
parser.add_argument('project', type=Path)
parser.add_argument('--release', action='store_true')
args = parser.parse_args()
project = args.project.resolve()
marker = json.loads((project / '.treadle/daemon.json').read_text())


def api(method, path, body=None):
    connection = http.client.HTTPConnection('localhost', timeout=10)
    connection.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    connection.sock.connect(marker['socket'])
    connection.request(method, path, None if body is None else json.dumps(body),
                       {'Content-Type': 'application/json'})
    response = connection.getresponse()
    result = json.loads(response.read())
    connection.close()
    if response.status >= 400:
        raise RuntimeError(result)
    return result


record = project / '.treadle/stages-fixture.json'
if not args.release:
    scripts = Path(__file__).resolve().parent
    owner = api('GET', '/api/tasks/workspace')
    owner_dot = Path(owner['worktree']) / '.treadle'
    owner_dot.mkdir(exist_ok=True)
    (owner_dot / 'task.json').write_text(json.dumps({'task_id': 'workspace', 'repo': str(project)}))
    tasks = []
    for title, step, prompt, owns in [
        ('Research storage', 'Write storage research', 'Compare storage options.', ['docs/research/**']),
        ('Build from research', 'Build from the document', 'Read the predecessor files first.', ['implementation.txt']),
    ]:
        tasks.append(api('POST', '/api/tasks', {
            'title': title, 'module': 'fixture-app', 'steps': [step],
            'prompt': prompt, 'owns': owns, 'review': False,
        }))
    research, build = tasks
    research = api('POST', f"/api/tasks/{research['id']}/dispatch", {
        'agent': 'shell', 'workspace': 'workspace',
        'args': ['-c', shlex.quote(str(scripts / 'research.sh'))],
    })
    build = api('POST', f"/api/tasks/{build['id']}/dispatch", {
        'agent': 'shell', 'workspace': 'workspace', 'after': research['id'],
        'args': ['-c', shlex.quote(str(scripts / 'build.sh'))],
    })
    assert build['phase'] == 'queued' and not build['has_terminal']
    assert build['worktree'] is None and build['dispatched_at'] is None
    result = {'research': research['id'], 'build': build['id'], 'worktree': research['worktree']}
    record.write_text(json.dumps(result, indent=2) + '\n')
else:
    result = json.loads(record.read_text())
    worktree = Path(result['worktree'])
    (worktree / '.treadle/release-research').touch()
    deadline = time.monotonic() + 30
    while True:
        build = api('GET', f"/api/tasks/{result['build']}")
        if build['phase'] == 'done':
            break
        if time.monotonic() > deadline:
            raise RuntimeError(f'Stage did not finish: {build}')
        time.sleep(0.1)
    brief = worktree / f".treadle/TASK-{result['build']}.md"
    assert 'docs/research/storage.md' in brief.read_text()
    assert 'Compared local storage options' in brief.read_text()
    assert (worktree / 'implementation.txt').read_text() == 'Storage: SQLite\n'
    result.update({'phase': build['phase'], 'brief': str(brief), 'results': build['stage']['results']})
    (project / '.treadle/stages-fixture-result.json').write_text(json.dumps(result, indent=2) + '\n')
print(json.dumps(result, indent=2))
