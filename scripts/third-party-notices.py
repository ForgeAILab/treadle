#!/usr/bin/env python3
"""Collect release dependency licenses offline; use --self-test for regression tests."""

import argparse
import json
from pathlib import Path
import re
import subprocess
import sys


TARGET = "aarch64-apple-darwin"
ALLOWED = frozenset({
    "MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "0BSD",
    "Unlicense", "CC0-1.0", "MIT-0", "BSL-1.0", "Unicode-3.0", "MPL-2.0",
    "OFL-1.1", "CDLA-Permissive-2.0", "NCSA", "LLVM-exception",
})


class NoticeError(Exception):
    pass


def allowed_expression(expression):
    # Cargo's deprecated slash syntax means OR, including with surrounding spaces.
    tokens = re.findall(r"[A-Za-z0-9.+-]+|[()/]|\S", expression)
    position = 0

    def take(token):
        nonlocal position
        if position < len(tokens) and tokens[position] == token:
            position += 1
            return True
        return False

    def identifier():
        nonlocal position
        if position == len(tokens) or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9.+-]*", tokens[position]):
            raise NoticeError(f"invalid license expression: {expression!r}")
        token = tokens[position]
        if token in {"AND", "OR", "WITH"}:
            raise NoticeError(f"invalid license expression: {expression!r}")
        position += 1
        return token in ALLOWED

    def term():
        if take("("):
            result = alternatives()
            if not take(")"):
                raise NoticeError(f"unclosed license expression: {expression!r}")
            return result
        result = identifier()
        if take("WITH"):
            exception = identifier()
            result = result and exception
        return result

    def conjunction():
        result = term()
        while take("AND"):
            right = term()
            result = result and right
        return result

    def alternatives():
        result = conjunction()
        while take("OR") or take("/"):
            right = conjunction()
            result = result or right
        return result

    result = alternatives()
    if position != len(tokens):
        raise NoticeError(f"invalid license expression: {expression!r}")
    return result


def metadata(manifest):
    command = [
        "cargo", "metadata", "--offline", "--locked", "--format-version", "1",
        "--filter-platform", TARGET, "--manifest-path", str(manifest),
    ]
    result = subprocess.run(command, cwd=manifest.parent, capture_output=True, text=True)
    if result.returncode:
        raise NoticeError(f"cargo metadata failed for {manifest}:\n{result.stderr.strip()}")
    return json.loads(result.stdout)


def release_packages(graph):
    nodes = {node["id"]: node for node in graph["resolve"]["nodes"]}
    root = graph["resolve"]["root"]
    if root is None:
        raise NoticeError("expected a binary package at the manifest root")
    pending = [root]
    linked = set()
    while pending:
        package_id = pending.pop()
        if package_id in linked:
            continue
        linked.add(package_id)
        for dependency in nodes[package_id]["deps"]:
            if any(kind["kind"] is None for kind in dependency["dep_kinds"]):
                pending.append(dependency["pkg"])
    return [package for package in graph["packages"] if package["id"] in linked]


LICENSE_PREFIXES = ("LICENSE", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE")
SKIP_LICENSE_DIRS = frozenset({
    "target", ".git", "tests", "test", "testdata", "benches", "examples",
    "node_modules", "html5lib-tests", "xml5lib-tests",
})
SKIP_LICENSE_SUFFIXES = frozenset({
    ".rs", ".svg", ".c", ".h", ".cc", ".cpp", ".js", ".ts", ".py", ".go",
    ".swift", ".sh", ".json", ".toml", ".yaml", ".yml", ".lock",
})


def is_license_filename(name):
    upper = name.upper()
    if not upper.startswith(LICENSE_PREFIXES):
        return False
    return Path(name).suffix.lower() not in SKIP_LICENSE_SUFFIXES


def license_files(package):
    directory = Path(package["manifest_path"]).parent
    files = set()
    for path in directory.iterdir():
        if path.name.upper().startswith(LICENSE_PREFIXES):
            if path.is_file() and is_license_filename(path.name):
                files.add(path)
            elif path.is_dir():
                files.update(
                    child for child in path.rglob("*")
                    if child.is_file() and child.suffix.lower() not in SKIP_LICENSE_SUFFIXES
                )
    for path in directory.rglob("*"):
        if not path.is_file() or path.parent == directory:
            continue
        rel_parts = path.relative_to(directory).parts
        if any(part in SKIP_LICENSE_DIRS for part in rel_parts[:-1]):
            continue
        if is_license_filename(path.name):
            files.add(path)
    if package.get("license_file"):
        path = directory / package["license_file"]
        if not path.is_file():
            raise NoticeError(f"{package['name']} {package['version']}: missing license-file {path}")
        files.add(path)
    return sorted(files)


def read_license(path):
    text = path.read_text(encoding="utf-8").strip()
    if not text:
        raise NoticeError(f"empty license file: {path}")
    return text


def package_notices(package):
    label = f"{package['name']} {package['version']}"
    try:
        files = license_files(package)
        expression = package.get("license")
        if not expression and not files:
            raise NoticeError("no license expression or license file")
        if expression and not allowed_expression(expression):
            raise NoticeError(f"license outside the allow-list: {expression}")
        directory = Path(package["manifest_path"]).parent
        return [(str(path.relative_to(directory)), read_license(path)) for path in files]
    except (NoticeError, OSError, UnicodeError) as error:
        raise NoticeError(f"{label}: {error}") from error


def ghostty_license(packages, targets):
    for package in packages:
        if package["name"] in {"ghostty-vt", "ghostty-vt-sys"}:
            for path in license_files(package):
                if "GHOSTTY" in path.name.upper():
                    return path.name, read_license(path)
    for target in sorted(targets):
        # ghostty-vt-sys copies the pinned Ghostty source to its build output.
        for profile in ("release", f"{TARGET}/release"):
            for path in sorted(target.glob(f"{profile}/build/ghostty-vt*/out/src/LICENSE*")):
                if path.is_file():
                    return "Ghostty source / " + path.name, read_license(path)
    raise NoticeError(
        "ghostty-vt: Ghostty license not found; expected LICENSE-GHOSTTY in the "
        "crate or LICENSE in ghostty-vt-sys release build output. Build the release "
        "offline with the pinned Ghostty source available, then retry."
    )


def asset_notices(repository):
    entries = []
    agents_notice = repository / "app/assets/agents/NOTICE.md"
    if agents_notice.is_file():
        entries.append(("Agent logos (`app/assets/agents/NOTICE.md`)", read_license(agents_notice)))
    return entries


def render(packages, notices, extra_notices=()):
    texts = {}
    lines = [
        "# Third-party notices", "",
        f"Normal dependencies and bundled third-party assets of the Treadle CLI and app for `{TARGET}`.", "",
        "License texts shared by packages are included once and linked below.", "",
    ]
    if extra_notices:
        lines.extend(["## Bundled third-party assets", ""])
        for name, text in extra_notices:
            number = texts.setdefault(text, len(texts) + 1)
            lines.append(f"- {name}: [License text {number}](#license-text-{number})")
        lines.append("")
    for package in packages:
        lines.extend([
            f"## {package['name']} {package['version']}", "",
            f"License expression: `{package.get('license') or 'not specified (license-file supplied)'}`", "",
        ])
        entries = notices[package["id"]]
        for name, text in entries:
            number = texts.setdefault(text, len(texts) + 1)
            lines.append(f"- {name}: [License text {number}](#license-text-{number})")
        if not entries:
            lines.append("No license files supplied in the package directory.")
        lines.append("")
    lines.extend(["# License texts", ""])
    for text, number in texts.items():
        fence = "`" * max(3, max((len(m[0]) + 1 for m in re.finditer(r"`+", text)), default=0))
        lines.extend([f"## License text {number}", "", fence + "text", text, fence, ""])
    return "\n".join(lines)


def generate(repository):
    packages = {}
    targets = set()
    first_party_manifests = {
        (repository / "Cargo.toml").resolve(),
        (repository / "app/Cargo.toml").resolve(),
    }
    for manifest in (repository / "Cargo.toml", repository / "app/Cargo.toml"):
        graph = metadata(manifest)
        targets.add(Path(graph["target_directory"]))
        for package in release_packages(graph):
            if Path(package["manifest_path"]).resolve() in first_party_manifests:
                continue
            packages[package["id"]] = package
    ordered = sorted(packages.values(), key=lambda p: (p["name"], p["version"], p["id"]))
    notices = {package["id"]: package_notices(package) for package in ordered}
    ghostty = ghostty_license(ordered, targets)
    for package in ordered:
        if package["name"] == "ghostty-vt" and ghostty not in notices[package["id"]]:
            notices[package["id"]].append(ghostty)
    return render(ordered, notices, extra_notices=asset_notices(repository))


def self_test():
    import io
    import tempfile
    import unittest
    from unittest.mock import patch

    class NoticesTests(unittest.TestCase):
        def test_expressions(self):
            for expression in (
                "MIT OR GPL-3.0", "LGPL-2.1 OR Apache-2.0", "MIT / Apache-2.0",
                "(MIT OR Apache-2.0) AND Unicode-3.0",
                "Apache-2.0 WITH LLVM-exception", "MPL-2.0", "OFL-1.1",
            ):
                self.assertTrue(allowed_expression(expression), expression)
            for expression in ("GPL-3.0", "MIT AND GPL-3.0", "(MIT OR ISC) AND GPL-3.0",
                               "MIT WITH Unknown-exception", "LicenseRef-Private"):
                self.assertFalse(allowed_expression(expression), expression)
            for expression in ("", "MIT OR", "MIT GPL-3.0", "(MIT", "MIT @ ISC"):
                with self.assertRaises(NoticeError, msg=expression):
                    allowed_expression(expression)

        def test_normal_graph_only(self):
            def edge(name, kind):
                return {"pkg": name, "dep_kinds": [{"kind": kind}]}
            graph = {"resolve": {"root": "app", "nodes": [
                {"id": "app", "deps": [edge("normal", None), edge("dev", "dev"), edge("build", "build")]},
                {"id": "normal", "deps": [edge("app", None), edge("transitive", None)]},
                {"id": "transitive", "deps": []},
            ]}, "packages": [{"id": name} for name in ("app", "normal", "transitive", "dev", "build", "other-platform")]}
            self.assertEqual({p["id"] for p in release_packages(graph)}, {"app", "normal", "transitive"})

        def test_metadata_offline_target(self):
            with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 0, '{}', '')) as run:
                metadata(Path("/tmp/Cargo.toml"))
            command = run.call_args.args[0]
            self.assertIn("--offline", command)
            self.assertIn("--locked", command)
            self.assertEqual(command[command.index("--filter-platform") + 1], TARGET)

        def test_missing_and_disallowed_license_name_package(self):
            with tempfile.TemporaryDirectory() as directory:
                package = {"name": "unlicensed-fixture", "version": "1.2.3",
                           "manifest_path": str(Path(directory) / "Cargo.toml"), "license": None}
                with self.assertRaisesRegex(NoticeError, "unlicensed-fixture 1.2.3: no license"):
                    package_notices(package)
                package["id"] = "unlicensed-fixture"
                graph = {"target_directory": directory, "packages": [package],
                         "resolve": {"root": package["id"], "nodes": [{"id": package["id"], "deps": []}]}}
                output = Path(directory) / "notices.md"
                errors = io.StringIO()
                with patch.object(sys, "argv", [__file__, str(output)]), \
                     patch.object(sys, "stderr", errors), patch(__name__ + ".metadata", return_value=graph):
                    self.assertEqual(main(), 1)
                self.assertIn("unlicensed-fixture 1.2.3: no license", errors.getvalue())
                self.assertFalse(output.exists())
                package["license"] = "GPL-3.0"
                with self.assertRaisesRegex(NoticeError, "unlicensed-fixture 1.2.3: license outside"):
                    package_notices(package)

        def test_files_and_deduplication(self):
            with tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                for name in ("LICENSE-APACHE", "LICENSE-MUXY", "COPYING", "NOTICE", "custom.txt"):
                    (root / name).write_text("shared text" if name != "LICENSE-MUXY" else "Muxy MIT text")
                (root / "fonts").mkdir()
                (root / "fonts/LICENSE-JetBrainsMono.txt").write_text("SIL OFL 1.1 text")
                (root / "src").mkdir()
                (root / "src/copying.rs").write_text("// not a license")
                (root / "tests").mkdir()
                (root / "tests/LICENSE").write_text("ignored test fixture")
                package = {"id": "fixture", "name": "fixture", "version": "1",
                           "manifest_path": str(root / "Cargo.toml"), "license": None, "license_file": "custom.txt"}
                entries = package_notices(package)
                self.assertEqual(len(entries), 6)
                names = {name for name, _ in entries}
                self.assertIn("fonts/LICENSE-JetBrainsMono.txt", names)
                self.assertNotIn("src/copying.rs", names)
                self.assertNotIn("tests/LICENSE", names)
                other = dict(package, id="other", name="other")
                output = render([package, other], {"fixture": entries, "other": entries},
                                extra_notices=[("Agent logos", "Agent logo MIT text")])
                self.assertEqual(output.count("shared text"), 1)
                self.assertIn("Muxy MIT text", output)
                self.assertIn("SIL OFL 1.1 text", output)
                self.assertIn("Agent logo MIT text", output)
                self.assertIn("LICENSE-MUXY:", output)

        def test_ghostty_crate_build_output_and_failure(self):
            with tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                package = {"name": "ghostty-vt", "manifest_path": str(root / "Cargo.toml")}
                with self.assertRaisesRegex(NoticeError, "ghostty-vt: Ghostty license not found"):
                    ghostty_license([package], {root})
                source = root / "release/build/ghostty-vt-sys-hash/out/src"
                source.mkdir(parents=True)
                (source / "LICENSE").write_text("Ghostty MIT")
                self.assertEqual(ghostty_license([package], {root})[1], "Ghostty MIT")
                (root / "LICENSE-GHOSTTY").write_text("crate Ghostty MIT")
                self.assertEqual(ghostty_license([package], {root})[1], "crate Ghostty MIT")

    result = unittest.TextTestRunner().run(unittest.defaultTestLoader.loadTestsFromTestCase(NoticesTests))
    return 0 if result.wasSuccessful() else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", nargs="?", type=Path, help="destination Markdown file")
    parser.add_argument("--self-test", action="store_true", help="run offline regression tests")
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if args.output is None:
        parser.error("provide an output path or --self-test")
    try:
        output = generate(Path(__file__).resolve().parent.parent)
        args.output.write_text(output, encoding="utf-8")
    except (NoticeError, OSError, ValueError) as error:
        print(f"third-party notices: {error}", file=sys.stderr)
        return 1
    print(f"Wrote {args.output}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
