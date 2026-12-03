import fcntl
import http.client
import json
import pathlib
import socket
import threading
import sys
import time

if len(sys.argv) != 2:
    raise SystemExit('Usage: scene.py /private/tmp/<fixture-root>')
root = pathlib.Path(sys.argv[1]).resolve()
if not root.is_relative_to(pathlib.Path('/tmp').resolve()):
    raise SystemExit('The fixture root must be below /private/tmp')
run = max(root.glob('treadle-fixture-*'), key=lambda path: path.stat().st_mtime_ns)
repo = run / 'treadle'
marker = json.loads((repo / '.treadle/daemon.json').read_text())
sock = marker['socket']
project = marker.get('project')

class Connection(http.client.HTTPConnection):
    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(self.timeout)
        self.sock.connect(sock)

def request(method, path, body=None, timeout=20):
    connection = Connection('localhost', timeout=timeout)
    headers = {'Content-Type': 'application/json'}
    if project:
        headers['X-Treadle-Project'] = project
    connection.request(method, path, None if body is None else json.dumps(body), headers)
    response = connection.getresponse()
    data = response.read()
    if response.status >= 400:
        raise RuntimeError((response.status, data.decode()))
    return json.loads(data) if data else None

request('POST', '/api/tasks/blocked/review', {'enabled': False})
request('POST', '/api/tasks/changes/review', {'enabled': False})
request('POST', '/api/tasks/changes/steps', {'title': 'Keep this fixture idle'})
request('PATCH', '/api/tasks/changes', {'label': 'Idle fixture'})
dispatched = request('POST', '/api/tasks/changes/dispatch', {'agent': 'shell', 'force': True})
assert dispatched['agent'] == 'shell', dispatched['agent']
for _ in range(100):
    snapshot = request('GET', '/api/state')
    idle = next(task for task in snapshot['tasks'] if task['id'] == 'changes')
    if idle['workspace_status']['key'] == 'idle':
        break
    time.sleep(0.1)
else:
    raise RuntimeError(('Shell control did not become idle', idle['workspace_status']))

config_path = repo / '.treadle/config.json'
config = json.loads(config_path.read_text())
config['merge']['check'] = [{'paths': ['**'], 'run': "printf 'Fixture check running\\n'; while [ ! -e .treadle/release-check-fixture ]; do sleep 1; done"}]
config_path.write_text(json.dumps(config))
request('PATCH', '/api/tasks/workspace', {'label': 'Waiting fixture'})
request('PATCH', '/api/tasks/reviewing', {'label': 'Checking fixture'})

def run_check():
    try:
        result = request('POST', '/api/tasks/reviewing/check', {'all': True}, timeout=1800)
        (root / 'check-result.json').write_text(json.dumps(result, indent=2))
    except Exception as error:
        (root / 'check-result.json').write_text(json.dumps({'error': str(error)}))

threading.Thread(target=run_check, daemon=True).start()
for _ in range(100):
    state = request('GET', '/api/state')
    checking = next(task for task in state['tasks'] if task['id'] == 'reviewing')
    if any(shell.get('check') is not None and shell['check'].get('passed') is None for shell in checking.get('shells', [])):
        break
    time.sleep(0.1)
else:
    raise RuntimeError('Check did not start')

pool = repo / '.treadle/check-slots'
pool.mkdir(exist_ok=True)
leases = []
for number, host in [(99998, 'queued-fixture-ahead'), (99999, 'workspace')]:
    temporary = pool / f'{number:020d}.staging'
    lease = temporary.open('w+')
    fcntl.flock(lease, fcntl.LOCK_EX)
    json.dump({'kind': 'worker', 'key': f'{repo}#{host}', 'priority': False, 'running': False, 'limit': 1}, lease)
    lease.flush()
    temporary.rename(temporary.with_suffix('.ticket'))
    leases.append(lease)

for _ in range(100):
    state = request('GET', '/api/state')
    waiting = next(task for task in state['tasks'] if task['id'] == 'workspace')
    if waiting['workspace_status'].get('check_slot_wait'):
        break
    time.sleep(0.1)
else:
    raise RuntimeError('Slot waiting fact did not appear')
position = request('GET', '/api/tasks/workspace/check-slot')
assert position == 2, position
assert checking['workspace_status']['key'] == 'checking', checking['workspace_status']
idle = next(task for task in state['tasks'] if task['id'] == 'changes')
assert idle['workspace_status']['key'] == 'idle', idle['workspace_status']
scene = {
    'fixture': str(repo), 'socket': sock, 'project': project,
    'waiting_position': position,
    'rows': [{key: task.get(key) for key in ['id', 'label', 'branch', 'agent', 'workspace_status', 'shells']} for task in [waiting, checking, idle]],
}
(root / 'scene.json').write_text(json.dumps(scene, indent=2))
print(json.dumps({'scene': str(root / 'scene.json'), 'waiting_position': position, 'checking': checking['id'], 'idle': idle['id']}), flush=True)
try:
    while not (root / 'release-scene').exists():
        time.sleep(0.2)
finally:
    for lease in leases:
        lease.close()
    check_tree = pathlib.Path(checking['worktree'])
    (check_tree / '.treadle/release-check-fixture').touch()
