#!/usr/bin/env python3
import json,os,subprocess,sys,time
from pathlib import Path
binary=os.environ.get('T342_REAL_BIN', str(Path(__file__).resolve().parents[5]/'target/debug/treadle'))
args=sys.argv[1:]
if args and args[0]=='server' and '--repo' in args:
    repo=Path(args[args.index('--repo')+1]); path=repo/'.treadle/state.json'
    state=json.loads(path.read_text()); now=int(time.time()*1000)
    def git(cwd,*cmd):
        return subprocess.check_output(['git','-c','user.name=Treadle fixture','-c','user.email=fixture@example.invalid',*cmd],cwd=cwd,text=True).strip()
    for task in state['tasks']:
        if task['id'] not in ('workspace','report'): continue
        wt=Path(task['worktree']); (wt/'src').mkdir(exist_ok=True);(wt/'docs').mkdir(exist_ok=True)
        (wt/'src/report.rs').write_text('pub enum Page {\n    Summary,\n    Agents,\n    Commits,\n    Files,\n}\n\npub fn title() -> &\'static str { "Workspace report" }\n')
        (wt/'docs/report.md').write_text('# Workspace report\n\nReview the summary, agent runs, commits, and changed files.\n')
        git(wt,'add','src/report.rs','docs/report.md')
        git(wt,'commit','-m','Add report page navigation\n\nKeep the summary short and show details only on the selected page.')
        (wt/'src/report.rs').write_text((wt/'src/report.rs').read_text().replace('"Workspace report"','"Report"'))
        (wt/'docs/report.md').write_text((wt/'docs/report.md').read_text()+'\nSelect a changed path to read its diff on the right.\n')
        git(wt,'add','src/report.rs','docs/report.md');git(wt,'commit','-m','Align changed paths beside the diff\n\nKeep counts inside each file row and preserve the filename hierarchy.')
        task.update({'title':'Report pages fixture' if task['id']=='workspace' else 'Settled report pages fixture','agent':'codex','profile':'codex','review_enabled':False,'hibernated':True,'hibernated_at':now-60000,'session':{'agent':'codex','id':'fixture-'+task['id']},'dispatched_at':now-180000,'created_at':now-200000,'time':{'working_ms':102000,'waiting_ms':12000,'idle_ms':4000,'stuck_ms':0,'hibernated_ms':60000},'steps':[
            {'id':'1','title':'Create the Report tab and page navigation','status':'done','summary':'Remember the selected page for this workspace.','verification':'Fixture content assertions passed.'},
            {'id':'2','title':'Place file paths beside the selected diff','status':'done','summary':'Keep each path and its counts inside one left-aligned row.','verification':'Fixture content assertions passed.'}
        ]})
        if task['id']=='report': task['settled_at']=now-60000
        assert 'Summary' in (wt/'src/report.rs').read_text()
        task['check']={'tree':git(wt,'rev-parse','HEAD^{tree}'),'reusable':True,'result':'passed','entries':[{'command':'Fixture content assertions','passed':True,'at':now-60000,'tail':'Fixture paths and generated content verified.'}],'log':''}
        text='Saved run: Report page fixture\nProfile: codex\n\nImplemented Summary, Agents, Commits, and Files.\nVerified the selected file diff stays on the right.\n\n'+''.join(f'Review note {n:02d}: fixture text retained for scrolling and copy.\n' for n in range(1,36))+'\nTurn complete. This saved screen does not start an agent.\n'
        subprocess.run([os.environ.get('T342_SNAPSHOT_WRITER','/tmp/t342-write-snapshot'),str(wt/'.treadle/snapshot.bin'),text],check=True)
    if not any(task['id']=='retained-gap' for task in state['tasks']):
        base=next(task['base_sha'] for task in state['tasks'] if task['id']=='report')
        state['tasks'].append({'id':'retained-gap','title':'Not retained fixture','module':'fixture-app','prompt':'Intentional retained-data gap fixture','agent':'codex','profile':'codex','review_enabled':False,'settled':True,'settled_at':now-20000,'created_at':now-200000,'exit_code':0,'branch':'treadle/fixture-not-retained','base_sha':base,'session':{'agent':'codex','id':'missing-screen-fixture'},'steps':[], 'report_git':{'merged':False,'tip_sha':'a'*40,'diff':{'files':1,'insertions':2,'deletions':1},'files':[{'path':'legacy.rs','insertions':2,'deletions':1,'untracked':False}],'commits':[{'sha':'a'*40,'subject':'Retained metadata; Git object intentionally absent','at':now-60000}]}})
    path.write_text(json.dumps(state))
os.execv(binary,[binary,*args])
