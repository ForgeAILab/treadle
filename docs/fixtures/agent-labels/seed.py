import argparse, json, pathlib, plistlib, shutil, subprocess, tempfile, time

parser = argparse.ArgumentParser(description="Prepare a disposable workspace-status fixture.")
parser.add_argument("--app", type=pathlib.Path, help="Built app executable to package for native capture")
options = parser.parse_args()
root = pathlib.Path(tempfile.mkdtemp(prefix='t186-status-', dir='/private/tmp'))
repo = root / 'status-fixture'
fixture_home = root / 'home'
repo.mkdir(); fixture_home.mkdir()
def git(*args, cwd=repo):
    return subprocess.check_output(['git', '-C', str(cwd), *args], stderr=subprocess.DEVNULL, text=True).strip()
git('init', '-b', 'main')
git('config', 'user.name', 'Treadle Fixture')
git('config', 'user.email', 'fixture@example.invalid')
(repo / 'README.md').write_text('Disposable workspace status fixture.\n')
git('add', 'README.md'); git('commit', '-m', 'Seed disposable status fixture')
base = git('rev-parse', 'HEAD')
now = int(time.time() * 1000)
(repo / '.treadle').mkdir()
(repo / '.treadle' / 'config.json').write_text(json.dumps({'profiles': {'codex': {'agent':'codex','approval':'ask'}, 'claude-review': {'agent':'claude','approval':'ask'}}, 'review':{'enabled':False}, 'merge':{'auto':'off'}, 'hibernate':'off', 'notify':{'waiting':False,'stuck':False,'done':False}}))
tasks=[]
def workspace(ident, slug, title, label, review='running', held=False):
    path=repo / '.treadle' / 'worktrees' / slug
    path.parent.mkdir(exist_ok=True)
    git('worktree','add','-b','treadle/'+slug,str(path))
    steps=[{'id':'1','title':'Implement the requested change','status':'done'}, {'id':'2','title':'Verify the affected behavior','status':'done'}]
    task={'id':ident,'title':title,'label':label,'module':'app','prompt':'Disposable status fixture','agent':'codex','profile':'codex','steps':steps,'branch':'treadle/'+slug,'base_sha':base,'worktree':str(path),'created_at':now,'dispatched_at':now,'hibernated':True,'session':{'agent':'codex','id':'fixture-'+ident},'review_enabled':True,'review':{'reviewer':'t2' if ident=='t1' else 'archived-review','state':review,'at_steps':2,'requested_at':now,'finished_at':None if review=='running' else now}}
    if held: task['merge']={'state':'check_failed','held':True,'error':'A required check failed. Review its log before retrying.'}
    tasks.append(task)
    return task
owner=workspace('t1','login-repair','Fix the flaky login test and preserve every assertion.','Login repair')
tasks.append({'id':'t2','title':'Review the login repair','module':'app','prompt':'Disposable reviewer identity','agent':'claude','profile':'claude-review','steps':[],'workspace':'t1','review_of':'t1','worktree':owner['worktree'],'branch':owner['branch'],'created_at':now+1,'dispatched_at':now,'hibernated':True,'session':{'agent':'claude','id':'fixture-reviewer'}})
workspace('t3','settings-cleanup','Add coverage for the completed settings migration.',None,'passed')
workspace('t4','csv-export','Make CSV export reliable across large workspaces.','CSV export','passed',True)
(repo / '.treadle' / 'state.json').write_text(json.dumps({'next_task':5,'tasks':tasks}))
(repo / 'SPEC.md').write_text('---\nid: app\ntype: module-design\ntitle: Workspace presentation\n---\n\nDisposable review fixture.\n')
(root / 'fixture.json').write_text(json.dumps({'root':str(root),'repo':str(repo),'home':str(fixture_home)}))
if options.app:
    bundle = root / 'Treadle Status Fixture.app'
    (bundle / 'Contents/MacOS').mkdir(parents=True)
    shutil.copy2(options.app.resolve(), bundle / 'Contents/MacOS/treadle-app')
    (bundle / 'Contents/Info.plist').write_bytes(plistlib.dumps({
        'CFBundleIdentifier': 'dev.treadle.fixture.labels',
        'CFBundleName': 'Treadle Status Fixture',
        'CFBundleExecutable': 'treadle-app',
        'CFBundlePackageType': 'APPL',
        'CFBundleVersion': '1',
        'NSHighResolutionCapable': True,
    }))
print(root)
