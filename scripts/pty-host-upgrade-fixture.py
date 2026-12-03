"""Build distinct A/B servers and an unchanged pinned V1 host in an isolated target."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import urllib.request


class CacheError(Exception):
    pass


def ghostty_lock(repo):
    packages = tomllib.loads((repo / "Cargo.lock").read_text())["package"]
    version = next(p["version"] for p in packages if p["name"] == "ghostty-vt-sys")
    cargo = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    locks = sorted(cargo.glob(f"registry/src/*/ghostty-vt-sys-{version}/GHOSTTY.lock"))
    if not locks:
        raise CacheError("Ghostty's GHOSTTY.lock is missing; run cargo fetch first")
    return dict(tuple(part.strip() for part in line.split("=", 1))
                for line in locks[0].read_text().splitlines() if "=" in line and not line.startswith("#"))


def cache_environment(repo, prepare=False):
    pin = ghostty_lock(repo)
    home = Path(os.environ.get("TREADLE_HOME", Path.home() / ".treadle")).expanduser().resolve()
    tools = home / "tools"
    source = tools / ("ghostty-src-" + pin["sha256"])
    command = shlex.join(["env", "TREADLE_HOME=" + str(home), "python3", str(Path(__file__).resolve()),
                          "--repo", str(repo), "--prepare-cache"])

    def ready():
        return ((source / ".treadle-cache-ready").is_file()
                and (source / ".treadle-cache-ready").read_text().strip() == pin["sha256"]
                and (source / "build.zig").is_file() and (source / "zig-pkg").is_dir())

    try:
        if not ready():
            if not prepare:
                raise CacheError("cache is missing or incomplete")
            tools.mkdir(parents=True, exist_ok=True)
            with (tools / (source.name + ".lock")).open("a") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                if not ready():
                    fill_cache(tools, source, pin)
        return {"GHOSTTY_SOURCE_DIR": str(source),
                "GHOSTTY_ZIG_SYSTEM_DIR": str(source / "zig-pkg"),
                "ZIG_GLOBAL_CACHE_DIR": str(tools / "zig-global")}
    except (CacheError, OSError, ValueError, tarfile.TarError, subprocess.SubprocessError) as error:
        detail = " ".join(str(error).splitlines())[:300]
        raise CacheError(f"Ghostty cache {source}: {detail}; fill it with: {command}") from None


def fill_cache(tools, destination, pin):
    # Publish only after both the archive and Zig's lazy dependencies are ready.
    with tempfile.TemporaryDirectory(prefix=".ghostty-", dir=tools) as temporary:
        stage = Path(temporary)
        archive = stage / "source.tar.gz"
        url = os.environ.get("GHOSTTY_SOURCE_URL", pin["url"])
        request = urllib.request.Request(url, headers={"User-Agent": "Treadle-build-cache/1"})
        with urllib.request.urlopen(request, timeout=30) as response, archive.open("wb") as output:
            shutil.copyfileobj(response, output)
        if hashlib.sha256(archive.read_bytes()).hexdigest() != pin["sha256"]:
            raise CacheError("source archive checksum mismatch")
        with tarfile.open(archive) as files:
            files.extractall(stage / "unpacked", filter="data")
        source = stage / "unpacked" / pin["root"]
        if not (source / "build.zig").is_file():
            raise CacheError("source archive has no build.zig")
        env = dict(os.environ, ZIG_GLOBAL_CACHE_DIR=str(tools / "zig-global"),
                   ZIG_LOCAL_CACHE_DIR=str(stage / "zig-local"))
        env.pop("ZIG_LOCAL_PKG_DIR", None)
        # --fetch exits before configuring lazy dependencies. --help configures
        # the same VT build as ghostty-vt-sys without compiling the library.
        result = subprocess.run([os.environ.get("ZIG", "zig"), "build", "-Demit-lib-vt",
                                 "-Doptimize=ReleaseFast", "-Dsimd=true",
                                 "-Dcpu=" + os.environ.get("GHOSTTY_VT_CPU", "baseline"),
                                 "-Dversion-string=" + pin["version"],
                                 "-Demit-xcframework=false", "-Demit-themes=false", "--help"],
                                cwd=source, env=env, stdout=subprocess.DEVNULL,
                                stderr=subprocess.PIPE, text=True, timeout=300)
        if result.returncode:
            raise CacheError("Zig dependency fetch failed: " + result.stderr)
        (source / "zig-pkg").mkdir(exist_ok=True)
        (source / ".treadle-cache-ready").write_text(pin["sha256"] + "\n")
        if destination.exists():
            shutil.rmtree(destination)
        source.rename(destination)


def cache_tests():
    import io
    import unittest
    from unittest.mock import patch

    class CacheTests(unittest.TestCase):
        def setUp(self):
            self.temporary = tempfile.TemporaryDirectory(prefix="treadle-cache-test-")
            self.addCleanup(self.temporary.cleanup)
            self.home = Path(self.temporary.name)
            self.source_bytes = io.BytesIO()
            with tarfile.open(fileobj=self.source_bytes, mode="w:gz") as archive:
                entry = tarfile.TarInfo("ghostty/build.zig")
                contents = b"verified source"
                entry.size = len(contents)
                archive.addfile(entry, io.BytesIO(contents))
            self.pin = {"sha256": hashlib.sha256(self.source_bytes.getvalue()).hexdigest(),
                        "root": "ghostty", "url": "http://127.0.0.1:9/unreachable", "version": "test"}
            self.source = self.home / "tools" / ("ghostty-src-" + self.pin["sha256"])
            for mock in [patch.dict(os.environ, TREADLE_HOME=str(self.home)),
                         patch(__name__ + ".ghostty_lock", return_value=self.pin)]:
                mock.start()
                self.addCleanup(mock.stop)

        def download(self):
            return patch.object(urllib.request, "urlopen", return_value=io.BytesIO(self.source_bytes.getvalue()))

        def zig(self, *args, **kwargs):
            packages = kwargs["cwd"] / "zig-pkg"
            packages.mkdir()
            (packages / "pinned-package").write_text("ready")
            return subprocess.CompletedProcess(args, 0, stderr="")

        def test_warm_cache_reused_across_worktrees_without_network_or_zig_fetch(self):
            with self.download() as download, patch.object(subprocess, "run", side_effect=self.zig):
                first = cache_environment(self.home / "worktree-a", prepare=True)
                self.assertEqual(download.call_count, 1)
            with patch.object(urllib.request, "urlopen", side_effect=AssertionError("network request")), \
                    patch.object(subprocess, "run", side_effect=AssertionError("Zig fetch")):
                self.assertEqual(first, cache_environment(self.home / "worktree-b", prepare=True))
                self.assertEqual(first, cache_environment(self.home / "worktree-c"))
            self.assertEqual(Path(first["GHOSTTY_SOURCE_DIR"]), self.source)
            self.assertEqual(Path(first["GHOSTTY_ZIG_SYSTEM_DIR"]), self.source / "zig-pkg")
            self.assertEqual((self.source / "build.zig").read_bytes(), b"verified source")

        def test_cold_check_never_downloads_and_names_the_fill_command(self):
            with patch.object(urllib.request, "urlopen", side_effect=AssertionError("network request")):
                with self.assertRaises(CacheError) as error:
                    cache_environment(self.home)
            message = str(error.exception)
            self.assertEqual(len(message.splitlines()), 1)
            self.assertIn(str(self.source), message)
            self.assertIn("--prepare-cache", message)

        def test_failed_network_names_cache_and_fill_command_without_publishing(self):
            with patch.object(urllib.request, "urlopen", side_effect=OSError("network\nunavailable")):
                with self.assertRaises(CacheError) as error:
                    cache_environment(self.home, prepare=True)
            self.assertEqual(len(str(error.exception).splitlines()), 1)
            self.assertIn(str(self.source), str(error.exception))
            self.assertIn("--prepare-cache", str(error.exception))
            self.assertFalse(self.source.exists())

        def test_bad_checksum_never_extracts_or_publishes(self):
            with patch.object(urllib.request, "urlopen", return_value=io.BytesIO(b"wrong source")), \
                    patch.object(subprocess, "run", side_effect=AssertionError("Zig fetch")):
                with self.assertRaisesRegex(CacheError, "checksum mismatch"):
                    cache_environment(self.home, prepare=True)
            self.assertFalse(self.source.exists())

        def test_failed_zig_fetch_does_not_publish_a_partial_cache(self):
            failed = subprocess.CompletedProcess([], 1, stderr="ConnectionResetByPeer")
            with self.download(), patch.object(subprocess, "run", return_value=failed):
                with self.assertRaisesRegex(CacheError, "Zig dependency fetch failed"):
                    cache_environment(self.home, prepare=True)
            self.assertFalse(self.source.exists())

        def test_incomplete_cache_is_rejected(self):
            self.source.mkdir(parents=True)
            (self.source / "build.zig").touch()
            with self.assertRaisesRegex(CacheError, "missing or incomplete"):
                cache_environment(self.home)

    suite = unittest.defaultTestLoader.loadTestsFromTestCase(CacheTests)
    if not unittest.TextTestRunner().run(suite).wasSuccessful():
        raise SystemExit(1)


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def verify(builds):
    for build in builds.values():
        for binary in build["binaries"].values():
            assert hashlib.sha256(Path(binary["path"]).read_bytes()).hexdigest() == binary["sha256"]
    first, second = (builds[name]["binaries"]["treadle"] for name in ("a", "b"))
    assert first["sha256"] != second["sha256"]
    assert first["version"] != second["version"]


def archive_source(repo, commit, source):
    source.mkdir(parents=True, exist_ok=True)
    archive = subprocess.Popen(["git", "archive", commit], cwd=repo, stdout=subprocess.PIPE)
    with tarfile.open(fileobj=archive.stdout, mode="r|") as files:
        files.extractall(source, filter="data")
    assert archive.wait() == 0


def has_commit(repo, commit):
    return subprocess.run(
        ["git", "cat-file", "-e", f"{commit}^{{commit}}"],
        cwd=repo, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    ).returncode == 0


def is_evidence_path(path):
    return path.startswith(b"docs/research/") or path == b"tests/data/pty_host_protocol/history-measurements.json"


def build(repo, output):
    output.mkdir(parents=True, exist_ok=True)
    with (output / "build.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        pinned = json.loads((repo / "tests/data/pty_host_protocol/v1.json").read_text())
        head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()
        entries = subprocess.check_output(["git", "ls-tree", "-rz", "--full-tree", head], cwd=repo).split(b"\0")
        inputs = b"\0".join(entry for entry in entries if entry and not is_evidence_path(entry.split(b"\t", 1)[1]))
        fingerprint = hashlib.sha256(inputs).hexdigest()
        # Committing the measured report must not change the measured binaries.
        # Every other tracked input, including fixture code, remains in this key.
        bundle = output / ("inputs-" + fingerprint)
        result = bundle / "artifacts.json"
        if result.exists() and json.loads(result.read_text())["schema"] == 5:
            verify(json.loads(result.read_text())["builds"])
            return result
        builds = {}
        for name, commit in [("a", head), ("b", head)]:
            directory = bundle / name
            cached = directory / "build.json"
            if cached.exists() and json.loads(cached.read_text()).get("isolation_schema") == 5:
                builds[name] = json.loads(cached.read_text())
                continue
            source = directory / "source"
            archive_source(repo, commit, source)
            stamp = f"b7-{name}-{fingerprint[:12]}"
            env = dict(os.environ, **cache_environment(source), TREADLE_BUNDLE_STAMP=stamp)
            # An archive nested in target/ must not read the enclosing worktree's
            # changing HEAD. The stamp records the archived source commit.
            env["GIT_CEILING_DIRECTORIES"] = str(directory)
            # Keep build-script launchers independent of external wrapper caches.
            env["RUSTC_WRAPPER"] = ""
            env["ZIG_LOCAL_CACHE_DIR"] = str(output / "zig-local")
            env.pop("ZIG_LOCAL_PKG_DIR", None)
            (output / "tmp").mkdir(exist_ok=True)
            env["TMPDIR"] = str(output / "tmp")
            # macOS mktemp without a template chooses DARWIN_USER_TEMP_DIR even
            # with TMPDIR set. Ghostty's archive step uses precisely `mktemp -d`.
            tools = output / "tools"
            tools.mkdir(exist_ok=True)
            mktemp = tools / "mktemp"
            mktemp.write_text('#!/bin/sh\nif [ "$#" = 1 ] && [ "$1" = -d ]; then\n'
                              '  exec /usr/bin/mktemp -d "$TMPDIR/treadle-b7.XXXXXXXX"\n'
                              'fi\nexec /usr/bin/mktemp "$@"\n')
            mktemp.chmod(0o700)
            env["PATH"] = str(tools) + os.pathsep + env["PATH"]
            env.pop("TREADLE_UPGRADE_FIXTURE", None)
            if name == "b":
                env["TREADLE_UPGRADE_FIXTURE"] = "b7"
            run("cargo", "build", "--offline", "--bins", "--target-dir", str(output / "cargo"),
                cwd=source, env=env, stdout=sys.stderr)
            binaries = {}
            for binary in ["treadle", "treadle-pty-host"]:
                path = directory / binary
                shutil.copy2(output / "cargo/debug" / binary, path)
                binaries[binary] = {"path": str(path),
                    "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
                    "version": subprocess.check_output([str(path), "--version"], text=True).strip()}
            if name == "a":
                pinned_commit = pinned["source_commit"]
                used_pinned = False
                if has_commit(repo, pinned_commit):
                    pin_directory = output / pinned_commit / "pinned-v1"
                    pin_source = pin_directory / "source"
                    archive_source(repo, pinned_commit, pin_source)
                    pin_env = dict(env, **cache_environment(pin_source), GIT_CEILING_DIRECTORIES=str(pin_directory))
                    # Build identity belongs to the fixture bundle. The host's source
                    # revision is separately pinned and recorded beside its hash.
                    pin_build = subprocess.run(
                        ["cargo", "build", "--offline", "--bin", "treadle-pty-host",
                         "--target-dir", str(output / "cargo")],
                        cwd=pin_source, env=pin_env, stdout=sys.stderr, stderr=subprocess.PIPE, text=True,
                    )
                    if pin_build.returncode == 0:
                        path = directory / "treadle-pty-host"
                        shutil.copy2(output / "cargo/debug/treadle-pty-host", path)
                        binaries["treadle-pty-host"] = {"path": str(path), "source_commit": pinned_commit,
                            "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
                            "version": subprocess.check_output([str(path), "--version"], text=True).strip()}
                        used_pinned = True
                    elif "--offline was specified" in pin_build.stderr:
                        print(f"pty-host-upgrade-fixture: pinned {pinned_commit[:12]} lockfile is not cached offline; using HEAD v1 host", file=sys.stderr)
                    else:
                        sys.stderr.write(pin_build.stderr)
                        raise subprocess.CalledProcessError(pin_build.returncode, pin_build.args)
                else:
                    print(f"pty-host-upgrade-fixture: pinned {pinned_commit[:12]} is absent from this checkout; using HEAD v1 host", file=sys.stderr)
                if not used_pinned:
                    binaries["treadle-pty-host"]["source_commit"] = head
                assert binaries["treadle-pty-host"]["version"].removeprefix("treadle-pty-host ") == binaries["treadle"]["version"].removeprefix("treadle ")
            builds[name] = {"isolation_schema": 5, "source_commit": commit, "input_fingerprint": fingerprint, "protocol_minor": 0 if name == "a" else 1,
                            "server_fixture_hooks": ["skip-global-cua-sweep"],
                            "harness_hooks": ["shared-fixture-check-pool"],
                            "binaries": binaries}
            cached.write_text(json.dumps(builds[name], indent=2) + "\n")
        verify(builds)
        result.parent.mkdir(parents=True, exist_ok=True)
        result.write_text(json.dumps({"schema": 5, "input_fingerprint": fingerprint, "evidence_excluded": ["docs/research/", "tests/data/pty_host_protocol/history-measurements.json"], "builds": builds}, indent=2) + "\n")
        return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, required=True)
    parser.add_argument("--output", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--prepare-cache", action="store_true", help="download and verify Ghostty and cache Zig packages once")
    mode.add_argument("--cache-env", action="store_true", help="print shell exports for the prepared, offline cache")
    mode.add_argument("--self-test", action="store_true", help="test cache failure, integrity and offline reuse")
    args = parser.parse_args()
    try:
        if args.self_test:
            cache_tests()
        elif args.prepare_cache or args.cache_env:
            env = cache_environment(args.repo.resolve(), prepare=args.prepare_cache)
            if args.cache_env:
                for name, value in env.items():
                    print(f"export {name}={shlex.quote(value)}")
            else:
                print(env["GHOSTTY_SOURCE_DIR"])
        elif args.output:
            # Bootstrap once before Cargo so download failures stay actionable.
            cache_environment(args.repo.resolve(), prepare=True)
            print(build(args.repo.resolve(), args.output.resolve()))
        else:
            parser.error("--output is required to build the fixture")
    except CacheError as error:
        sys.exit(str(error))
