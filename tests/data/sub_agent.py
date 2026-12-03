import json
import os
from pathlib import Path
import subprocess
import sys
import time

identity = os.environ['TREADLE_TASK']
dot = Path('.treadle')
(dot / f'launched-{identity}.json').write_text(json.dumps(sys.argv[1:]))
result = dot / f'result-{identity}.json'
waiting = False
while not result.exists():
    if (dot / f"need-{identity}").exists() and not waiting:
        print("NEED_APPROVAL", flush=True)
        waiting = True
    time.sleep(0.02)
subprocess.run([os.environ['TREADLE_TEST_CLI'], 'sub', 'done', '--result', str(result)], check=True)
while True:
    time.sleep(1)
