#!/usr/bin/env python3
"""Conservative updater for an installed .auditor workflow payload."""

from __future__ import annotations

import hashlib
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


MANIFEST = ".package-manifest.tsv"
TEMPLATE_SUFFIXES = {".md", ".toml"}
IGNORED_DIRS = {"__pycache__", "runs"}
IGNORED_NAMES = {
    "config.env",
    ".package-manifest.tsv",
    ".setup.lock",
    ".register-codex.lock",
}
IGNORED_SUFFIXES = {".pyc", ".pyo"}


def digest(path: Path) -> str:
    hasher = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            hasher.update(block)
    return hasher.hexdigest()


def read_manifest(path: Path) -> tuple[str, dict[str, str]]:
    version = "unknown"
    files: dict[str, str] = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        first, separator, rest = line.partition("\t")
        if not separator:
            continue
        if first == "version":
            version = rest
        else:
            files[rest] = first
    return version, files


def is_ignored(relative: Path) -> bool:
    if any(part in IGNORED_DIRS for part in relative.parts):
        return True
    name = relative.name
    if name in IGNORED_NAMES or ".tmp." in name:
        return True
    return relative.suffix in IGNORED_SUFFIXES


def git_payload_files(package_root: Path) -> list[Path] | None:
    """Return tracked payload files, or None when the source is not its own git checkout."""
    try:
        toplevel = subprocess.run(
            ["git", "-C", str(package_root), "rev-parse", "--show-toplevel"],
            check=False,
            capture_output=True,
            text=True,
        )
    except OSError:
        return None
    if toplevel.returncode != 0 or not toplevel.stdout.strip():
        return None
    try:
        # An npm-installed payload sits inside node_modules without its own git
        # directory. Only treat a checkout as authoritative when it is the root
        # of the repository, never when a parent repository happens to contain it.
        if Path(toplevel.stdout.strip()).resolve() != package_root.resolve():
            return None
    except OSError:
        return None
    try:
        result = subprocess.run(
            [
                "git",
                "-C",
                str(package_root),
                "ls-files",
                "-z",
                "--cached",
                "--",
                "package/.auditor",
            ],
            check=False,
            capture_output=True,
        )
    except OSError:
        return None
    if result.returncode != 0:
        return None
    paths = []
    for raw in result.stdout.split(b"\0"):
        if not raw:
            continue
        path = package_root / raw.decode("utf-8", "surrogateescape")
        if path.is_file():
            paths.append(path)
    return paths


def payload_files(package_root: Path, source: Path) -> list[tuple[Path, Path]]:
    tracked = git_payload_files(package_root)
    if tracked is not None:
        if not tracked:
            raise SystemExit(f"No tracked payload files found under {source.relative_to(package_root)}")
        return [(path, path.relative_to(source)) for path in tracked]
    return [
        (path, path.relative_to(source))
        for path in sorted(source.rglob("*"))
        if path.is_file() and not is_ignored(path.relative_to(source))
    ]


def render_payload(package_root: Path, source: Path, staging: Path, audit_home: Path) -> Path:
    target = staging / ".auditor"
    target.mkdir()
    for path, relative in payload_files(package_root, source):
        destination = target / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(path, destination)
    replacements = {
        "{{AUDITOR_DIR}}": str(audit_home / ".auditor"),
        "{{AUDIT_HOME}}": str(audit_home),
    }
    for path in target.rglob("*"):
        if path.is_file() and path.suffix in TEMPLATE_SUFFIXES:
            relative = path.relative_to(target).as_posix()
            if relative.startswith(("agents/", "skills/", "prompts/")):
                # Runtime templates are rendered by register-codex.sh and run-audit.sh.
                continue
            try:
                text = path.read_text(encoding="utf-8")
            except UnicodeDecodeError:
                continue
            for needle, replacement in replacements.items():
                text = text.replace(needle, replacement)
            path.write_text(text, encoding="utf-8")
    return target


def update(package_root: Path, audit_home: Path) -> int:
    package_root = package_root.resolve()
    audit_home = audit_home.expanduser().resolve(strict=True)
    installed = audit_home / ".auditor"
    source = package_root / "package" / ".auditor"
    installed_manifest = installed / MANIFEST
    source_version = (package_root / "VERSION").read_text(encoding="utf-8").strip()

    if not installed.is_dir() or not installed_manifest.is_file():
        raise SystemExit(f"No package-managed .auditor installation found at {installed}")

    old_version, baselines = read_manifest(installed_manifest)
    stage_root = Path(tempfile.mkdtemp(prefix=".auditor-update.", dir=audit_home))
    conflicts: list[str] = []
    updated: list[str] = []
    added: list[str] = []
    kept_local: list[str] = []
    next_baselines = dict(baselines)
    try:
        staged = render_payload(package_root, source, stage_root, audit_home)
        candidates = sorted(path for path in staged.rglob("*") if path.is_file())
        source_relatives: set[str] = set()
        for candidate in candidates:
            relative = candidate.relative_to(staged).as_posix()
            source_relatives.add(relative)
            destination = installed / relative
            destination.parent.mkdir(parents=True, exist_ok=True)
            candidate_hash = digest(candidate)

            if not destination.exists() and not destination.is_symlink():
                if relative in baselines:
                    # The operator deleted this managed file; do not silently restore it.
                    kept_local.append(relative)
                    continue
                shutil.copy2(candidate, destination)
                next_baselines[relative] = candidate_hash
                added.append(relative)
                continue

            if destination.is_file() and not destination.is_symlink():
                current_hash = digest(destination)
                old_hash = baselines.get(relative)
                if current_hash == candidate_hash:
                    next_baselines[relative] = candidate_hash
                    continue
                if old_hash is not None and current_hash == old_hash:
                    shutil.copy2(candidate, destination)
                    next_baselines[relative] = candidate_hash
                    updated.append(relative)
                    continue

            sidecar = destination.with_name(destination.name + ".new")
            if sidecar.exists() or sidecar.is_symlink():
                conflicts.append(f"{relative} (conflict; existing .new preserved)")
            else:
                shutil.copy2(candidate, sidecar)
                conflicts.append(f"{relative} (local changes kept; proposed update at {relative}.new)")

        # Report files that this package no longer ships, but never delete local copies.
        obsolete = sorted(set(baselines) - source_relatives)

        # Keep the baseline for locally edited, deleted, or obsolete files so updates never silently adopt or delete them.
        for relative, old_hash in baselines.items():
            next_baselines.setdefault(relative, old_hash)

        manifest_tmp = installed / f"{MANIFEST}.tmp.{os.getpid()}"
        with manifest_tmp.open("w", encoding="utf-8") as stream:
            stream.write(f"version\t{source_version}\n")
            for relative, file_hash in sorted(next_baselines.items()):
                stream.write(f"{file_hash}\t{relative}\n")
        os.chmod(manifest_tmp, 0o600)
        os.replace(manifest_tmp, installed_manifest)
    finally:
        shutil.rmtree(stage_root, ignore_errors=True)

    print(f"Updated .auditor metadata: {old_version} -> {source_version}")
    print(
        f"Updated files: {len(updated)}; added files: {len(added)}; "
        f"kept local deletions: {len(kept_local)}; obsolete upstream: {len(obsolete)}; "
        f"conflicts: {len(conflicts)}"
    )
    for relative in updated:
        print(f"UPDATED {relative}")
    for relative in added:
        print(f"ADDED {relative}")
    for relative in kept_local:
        print(f"KEPT-LOCAL-DELETION {relative} (deleted locally; not re-added)")
    for relative in obsolete:
        print(f"OBSOLETE {relative} (no longer shipped upstream; left installed)")
    for conflict in conflicts:
        print(f"REVIEW {conflict}")
    return 1 if conflicts else 0


def main() -> int:
    if len(sys.argv) != 4 or sys.argv[1] != "update":
        print("Usage: package-manager.py update PACKAGE_ROOT AUDIT_HOME", file=sys.stderr)
        return 2
    return update(Path(sys.argv[2]), Path(sys.argv[3]).expanduser())


if __name__ == "__main__":
    raise SystemExit(main())
