#!/bin/sh
set -eu
if [ "$#" -ne 1 ]; then
    echo 'usage: scripts/public-tree.sh <rev>' >&2
    exit 2
fi
script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
exec python3 - "$script_dir/public-tree.exclude" "$1" <<'PY'
import fnmatch
import os
from pathlib import Path
import posixpath
import re
import subprocess
import sys
import tempfile
from urllib.parse import unquote


def fail(reason):
    raise ValueError(reason)


policy = Path(sys.argv[1])
repo = policy.parent.parent
env = dict(os.environ, GIT_OPTIONAL_LOCKS="0")


def git(*args, data=None):
    # Private index writes still run hooks unless they are explicitly disabled.
    result = subprocess.run(
        ["git", "-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false",
         "-C", str(repo), *args], input=data,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env,
    )
    if result.returncode:
        fail(f"git {args[0]}: {os.fsdecode(result.stderr).strip()}")
    return result.stdout


def project_resources(text, project):
    # Xcode's OpenStep format includes comments, nested groups and folder refs.
    tokens = iter(re.findall(
        r'/\*.*?\*/|//[^\n]*|"(?:\\.|[^"\\])*"|[{}()=;,]|[^\s{}()=;,]+',
        text, re.S,
    ))
    tokens = iter(t for t in tokens if not t.startswith(("/*", "//")))

    def value(token):
        if token == "{":
            result = {}
            while (key := next(tokens)) != "}":
                key = value(key)
                if next(tokens) != "=":
                    fail(f"cannot parse Xcode project {project}: expected =")
                result[key] = value(next(tokens))
                if next(tokens) != ";":
                    fail(f"cannot parse Xcode project {project}: expected ;")
            return result
        if token == "(":
            result = []
            while (item := next(tokens)) != ")":
                if item != ",":
                    result.append(value(item))
            return result
        if token.startswith('"'):
            return re.sub(r'\\(["\\])', r'\1', token[1:-1])
        return token

    try:
        objects = value(next(tokens))["objects"]
        parents = {
            child: key for key, obj in objects.items()
            for child in obj.get("children", [])
        }
        source_root = posixpath.dirname(posixpath.dirname(project))

        def location(key, visited=()):
            if key in visited:
                fail(f"cyclic Xcode group in {project}: {key}")
            obj = objects[key]
            base = source_root
            if obj.get("sourceTree", "<group>") == "<group>" and key in parents:
                base = location(parents[key], (*visited, key))
            return posixpath.normpath(posixpath.join(base, obj.get("path", "")))

        for key, obj in objects.items():
            if obj.get("isa") == "PBXFileSystemSynchronizedRootGroup":
                yield location(key), "Xcode synchronized group"
            if obj.get("isa") == "PBXResourcesBuildPhase":
                for entry in obj.get("files", []):
                    reference = objects[entry].get("fileRef")
                    if reference:
                        yield location(reference), "Xcode resource"
    except (KeyError, StopIteration, TypeError) as error:
        fail(f"cannot validate Xcode resources in {project}: {error}")


def main():
    patterns = []
    for number, line in enumerate(policy.read_text().splitlines(), 1):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith(("/", "!", ":")) or ".." in line.split("/"):
            fail(f"{policy.name}:{number}: expected a repository-rooted glob")
        patterns.append(line)

    tree = git("rev-parse", "--verify", "--end-of-options", sys.argv[2] + "^{tree}").strip()
    entries = {}
    for row in git("ls-tree", "-rlz", tree.decode()).split(b"\0"):
        if row:
            meta, name = row.split(b"\t", 1)
            mode, kind, oid, size = meta.split()
            entries[os.fsdecode(name)] = (mode, kind, oid, int(size) if size != b"-" else 0)
    excluded = {
        path for path in entries
        if any(fnmatch.fnmatchcase(path, pattern) for pattern in patterns)
    }
    kept = entries.keys() - excluded
    by_name = {}
    for path in excluded:
        by_name.setdefault(posixpath.basename(path), set()).add(path)

    def targets(token, source):
        token = unquote(token).replace("\\/", "/")
        candidates = {
            posixpath.normpath(token.lstrip("/")),
            posixpath.normpath(posixpath.join(posixpath.dirname(source), token)),
        }
        found = excluded.intersection(candidates)
        if "/" not in token and token.lower().endswith(".png"):
            found.update(by_name.get(token, ()))
        if "/" in token:
            for candidate in candidates:
                if candidate in (".", "..", "/") or candidate.startswith("../"):
                    continue
                # Broad merge.check trigger globs do not read those files.
                if any(c in candidate for c in "*?[") and candidate.lower().endswith(".png"):
                    found.update(p for p in excluded if fnmatch.fnmatchcase(p, candidate))
        return found

    # Read blobs from the requested tree, including staged/deleted checkout files.
    blob_paths = sorted(p for p in kept if entries[p][1] == b"blob")
    blobs = git("cat-file", "--batch", data=b"".join(entries[p][2] + b"\n" for p in blob_paths))
    offset = 0
    failures = set()
    warnings = {}
    named_paths = re.compile(
        r"(?<![\w-])(?:" + "|".join(re.escape(p) for p in sorted(excluded)) + r")(?![\w./-])"
    ) if excluded else None
    quoted = re.compile(r'["\x27`]([^"\x27`\r\n]+)["\x27`]')
    relative_paths = re.compile(r'''(?<![\w./-])(?:\.\.?/)+[^\s"'`<>;,()]+''')
    includes = re.compile(r'include_(?:bytes|str)!\s*\(\s*(?:r#*)?"([^"\n]+)"')
    links = re.compile(r'!?\[[^\]]*\]\(\s*(?:<([^>]+)>|([^\s)]+))')
    roots = ("src/", "app/src/", "app/tests/", "tests/", "ios/", "scripts/", "app/scripts/", "app/vendor/")
    for source in blob_paths:
        end = blobs.index(b"\n", offset)
        size = int(blobs[offset:end].split()[-1])
        data = blobs[end + 1:end + 1 + size]
        offset = end + size + 2
        if b"\0" in data or source == "scripts/public-tree.exclude":
            continue
        text = data.decode("utf-8", errors="replace")
        if source.endswith(".pbxproj"):
            for resource, reason in project_resources(text, source):
                for path in excluded:
                    if path == resource or path.startswith(resource.rstrip("/") + "/"):
                        failures.add(f"{source}: {reason} {resource} requires excluded {path}")
        markdown = source.lower().endswith((".md", ".markdown"))
        watched = source.startswith(roots) or source in ("docs/merge-checks.json", "build.rs", "Cargo.toml")
        if not (watched or markdown or "include_bytes!" in text or "include_str!" in text):
            continue
        for number, line in enumerate(text.splitlines(), 1):
            found = set(named_paths.findall(line)) if named_paths else set()
            for token in quoted.findall(line) + relative_paths.findall(line):
                found.update(targets(token, source))
            if markdown:
                for angle, bare in links.findall(line):
                    token = angle or bare
                    found.update(targets(token.split("#", 1)[0], source))
                if found:
                    warnings.setdefault(source, set()).update(found)
            elif watched:
                for path in found:
                    failures.add(f"{source}:{number}: names excluded path {path}")
        if not markdown:
            for match in includes.finditer(text):
                target = posixpath.normpath(posixpath.join(posixpath.dirname(source), match[1]))
                if target in excluded:
                    failures.add(f"{source}: {match[0]} requires excluded {target}")
        if entries[source][0] == b"120000":
            for target in targets(text, source):
                failures.add(f"{source}: symlink requires excluded {target}")

    if failures:
        fail("excluded inputs are still referenced:\n" + "\n".join(sorted(failures)))
    for source, paths in sorted(warnings.items()):
        print(f"warning: {source}: links/names {len(paths)} excluded evidence file(s): "
              + ", ".join(sorted(paths)), file=sys.stderr)

    # A private, initially nonexistent index also works in linked worktrees.
    with tempfile.TemporaryDirectory(prefix="treadle-public-index-") as temporary:
        env["GIT_INDEX_FILE"] = str(Path(temporary) / "index")
        git("read-tree", tree.decode())
        if excluded:
            git("--literal-pathspecs", "rm", "--cached", "-f", "-r", "-q", "--ignore-unmatch",
                "--pathspec-from-file=-", "--pathspec-file-nul",
                data=b"".join(os.fsencode(p) + b"\0" for p in sorted(excluded)))
        result = git("write-tree").strip().decode()
        actual = set(os.fsdecode(p) for p in git("ls-tree", "-rz", "--name-only", result).split(b"\0") if p)
        if actual != kept:
            fail("public tree does not equal the input tree minus the exclude list")

    png = {p for p in entries if p.lower().endswith(".png")}
    total = lambda paths: sum(entries[p][3] for p in paths)
    print(f"Excluded {len(excluded)} files ({total(excluded)} bytes); "
          f"PNGs: excluded {len(png & excluded)} ({total(png & excluded)} bytes), "
          f"kept {len(png & kept)} ({total(png & kept)} bytes).", file=sys.stderr)
    print(f"Public tree: {len(kept)} files ({total(kept)} bytes of blob content).", file=sys.stderr)
    print(result)


try:
    main()
except (ValueError, OSError) as error:
    print(f"public-tree: {error}", file=sys.stderr)
    sys.exit(1)
PY
