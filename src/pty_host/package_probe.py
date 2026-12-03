"""Drive actual signed launch copies and retirement with the independent V1 client."""
import sys
sys.dont_write_bytecode = True
import hashlib
import json
import os
import pathlib
import shutil
import signal
import subprocess
import tempfile
from process_probe import Peer, until


def command(binary, root, mode, host="maintenance", extra=(), success=True):
    result=subprocess.run([str(binary),mode,"--directory",str(root),"--machine","machine",
                           "--host",host,*map(str,extra)],capture_output=True,text=True)
    if success:
        assert result.returncode==0,(result.stdout,result.stderr)
        return json.loads(result.stdout)
    assert result.returncode!=0,"invalid executable accepted"
    return result


def dead(pid):
    import ctypes
    library=ctypes.CDLL("/usr/lib/libproc.dylib")
    data=ctypes.create_string_buffer(256)
    return library.proc_pidinfo(pid,3,0,data,len(data))==0


def run(binary):
    binary=pathlib.Path(binary).resolve()
    with tempfile.TemporaryDirectory(prefix="thpkg-",dir="/tmp") as temporary:
        directory=pathlib.Path(temporary).resolve()
        bundle=directory/"bundle"
        bundle.mkdir(mode=0o700)
        source=bundle/"treadle-pty-host"
        shutil.copy2(binary,source)
        root=directory/"run"
        host_pid=None
        peer=None
        try:
            launched=command(source,root,"--publish-and-launch",host="alpha")
            host_pid=launched["pid"]
            host_directory=pathlib.Path(launched["directory"])
            until(lambda:(host_directory/"host.json").exists())
            manifest=json.loads((host_directory/"host.json").read_text())
            artifact=manifest["executable"]
            copy=pathlib.Path(artifact["path"])
            assert copy!=source and copy.parent.parent==root/"bin"
            assert artifact["signature"]["adhoc"]
            assert copy.stat().st_mode&0o777==0o500
            assert hashlib.sha256(copy.read_bytes()).hexdigest()==artifact["sha256"]
            subprocess.run(["/usr/bin/codesign","--verify","--strict",str(copy)],check=True,capture_output=True)
            original_bytes=copy.read_bytes()
            peer=Peer(host_directory,"package-driver")
            info=peer.rpc({
                "op":"create","nonce":"packaged-agent","kind":"shell",
                "owner":{"tenant":"fixture","workspace":"root"},
                "launch":{"program":"/bin/sh","args":["-c","printf READY; exec sleep 30"],
                          "cwd":str(directory),"env":[["PATH","/usr/bin:/bin"]],
                          "grid":{"rows":27,"cols":91}},
            })
            target,pid=info["target"],info["pid"]
            until(lambda:"READY" in str(peer.rpc({"op":"read_screen","target":target,"lines":30,"history":0})))
            peer.rpc({"op":"bind_session","target":target,"conversation":{"agent":"fake","session":"same-session"}})
            bundle.rename(directory/"bundle-old")
            bundle.mkdir(mode=0o700)
            source.write_bytes(b"replacement release placeholder")
            assert command(binary,root,"--prune-executables",extra=["--keep-build","next-build"])["removed"]==[]
            assert copy.read_bytes()==original_bytes
            listing=peer.rpc({"op":"list"})["terminals"]
            assert listing[0]["pid"]==pid and listing[0]["conversation"]["session"]=="same-session"
            _,snapshot=peer.snapshot(target)
            assert b"READY" in snapshot
            bad=directory/"bad-host"
            shutil.copy2(binary,bad)
            damaged=bytearray(bad.read_bytes());damaged[4096]^=0xff
            bad.write_bytes(damaged)
            os.chmod(bad,0o755)
            command(binary,root,"--publish-and-launch",host="conflict",
                    extra=["--source",bad],success=False)
            assert copy.read_bytes()==original_bytes
            command(binary,directory/"bad-run","--publish-and-launch",host="bad",
                    extra=["--source",bad],success=False)
            assert not list((directory/"bad-run").glob("*/host.json"))
            peer.rpc({"op":"retire_when_empty"})
            peer.rpc({"op":"kill","target":target})
            closed=until(lambda:next((item for item in peer.rpc({"op":"list"})["terminals"] if item["exit"]),None))
            assert command(binary,root,"--prune-executables",extra=["--keep-build","next-build"])["removed"]==[]
            assert copy.exists()
            peer.rpc({"op":"ack_exit","target":target,"sequence":closed["sequence"]})
            peer.close();peer=None
            until(lambda:dead(host_pid))
            assert (host_directory/"retired").read_text()=="1\n"
            pending=root/"pending"
            pending.mkdir(mode=0o700)
            reference=pending/"executable.json"
            reference.write_text(json.dumps({"artifact":artifact,"pid":None,"process_start":None}))
            reference.chmod(0o600)
            assert command(binary,root,"--prune-executables",extra=["--keep-build","next-build"])["removed"]==[]
            reference.unlink();pending.rmdir()
            copy.chmod(0o700)
            damaged=bytearray(original_bytes);damaged[4096]^=0xff
            copy.write_bytes(damaged);copy.chmod(0o500)
            command(binary,root,"--publish-and-launch",host="cache-tamper",success=False)
            assert copy.read_bytes()!=original_bytes
            copy.chmod(0o700);copy.write_bytes(original_bytes);copy.chmod(0o500)
            removed=command(binary,root,"--prune-executables",extra=["--keep-build","next-build"])["removed"]
            assert removed==[artifact["build_id"]]
            assert not copy.exists()
            crash_root=directory/"crash-run"
            crashed=command(binary,crash_root,"--publish-and-launch",host="crash")
            host_pid=crashed["pid"]
            crash_directory=pathlib.Path(crashed["directory"])
            until(lambda:(crash_directory/"host.json").exists())
            peer=Peer(crash_directory,"crash-driver")
            ended=peer.rpc({
                "op":"create","nonce":"unacknowledged","kind":"shell",
                "owner":{"tenant":"fixture","workspace":"root"},
                "launch":{"program":"/bin/sh","args":["-c","printf FINAL; exit 7"],
                          "cwd":str(directory),"env":[["PATH","/usr/bin:/bin"]],
                          "grid":{"rows":27,"cols":91}},
            })
            until(lambda:any(item["exit"] for item in peer.rpc({"op":"list"})["terminals"]))
            peer.close();peer=None
            os.kill(host_pid,signal.SIGTERM)
            until(lambda:dead(host_pid))
            assert (crash_directory/(ended["target"]["terminal"]+".json")).exists()
            retired=crash_directory/"retired"
            retired.write_text("1\n");retired.chmod(0o600)
            assert command(binary,crash_root,"--prune-executables",extra=["--keep-build","next-build"])["removed"]==[]
            print(json.dumps({"immutable_copy":True,"bundle_replacement_survived":True,
                              "same_agent_pid":pid,"same_session":"same-session",
                              "signature_and_conflict_rejection":True,"retired_after_ack":True,
                              "unacknowledged_exit_retained":True}))
        finally:
            if peer is not None:peer.close()
            if host_pid is not None and not dead(host_pid):
                os.kill(host_pid,signal.SIGTERM)
                until(lambda:dead(host_pid))


if __name__=="__main__":
    run(sys.argv[1])
