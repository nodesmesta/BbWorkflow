#!/usr/bin/env python3
"""Manage the per-protocol Immunefi audit queue."""

from __future__ import annotations

import argparse
import csv
import fcntl
import json
import os
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path

FIELDS = [
    "unit_id",
    "asset_id",
    "asset_name",
    "repo_slug",
    "commit",
    "contract_path",
    "contract_name",
    "priority",
    "status",
    "attempts",
    "report_path",
    "blocker",
    "updated_at",
]
STATUSES = {"pending", "in_progress", "done", "blocked", "skipped"}


def utc_now() -> str:
    return datetime.now(timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")


class Queue:
    def __init__(self, protocol_dir: Path):
        self.protocol_dir = protocol_dir.resolve()
        self.path = self.protocol_dir / "audit-queue.tsv"
        self.lock_path = self.protocol_dir / ".audit-queue.lock"
        if not self.protocol_dir.is_dir():
            raise SystemExit(f"Protocol directory not found: {protocol_dir}")
        if not self.path.is_file():
            raise SystemExit(f"Audit queue not found: {self.path} (run queue.py init first)")

    def _lock(self):
        self.lock_path.parent.mkdir(parents=True, exist_ok=True)
        self._lock_file = self.lock_path.open("a+")
        fcntl.flock(self._lock_file.fileno(), fcntl.LOCK_EX)

    def _unlock(self):
        fcntl.flock(self._lock_file.fileno(), fcntl.LOCK_UN)
        self._lock_file.close()

    def read(self) -> list[dict[str, str]]:
        with self.path.open("r", encoding="utf-8", newline="") as stream:
            reader = csv.DictReader(stream, delimiter="\t")
            if reader.fieldnames != FIELDS:
                raise SystemExit(
                    "Unexpected audit-queue.tsv header.\n"
                    f"Expected: {chr(9).join(FIELDS)}\n"
                    f"Found:    {chr(9).join(reader.fieldnames or [])}"
                )
            rows = []
            for row in reader:
                if not any((value or "").strip() for value in row.values()):
                    continue
                rows.append({field: (row.get(field) or "").strip() for field in FIELDS})
            return rows

    def write(self, rows: list[dict[str, str]]) -> None:
        fd, temp_name = tempfile.mkstemp(prefix=".audit-queue.", suffix=".tmp", dir=self.protocol_dir)
        try:
            with os.fdopen(fd, "w", encoding="utf-8", newline="") as stream:
                writer = csv.DictWriter(stream, fieldnames=FIELDS, delimiter="\t", lineterminator="\n")
                writer.writeheader()
                for row in rows:
                    writer.writerow({field: row.get(field, "") for field in FIELDS})
                stream.flush()
                os.fsync(stream.fileno())
            os.chmod(temp_name, 0o600)
            os.replace(temp_name, self.path)
        except BaseException:
            try:
                os.unlink(temp_name)
            finally:
                raise

    def find(self, rows: list[dict[str, str]], unit_id: str) -> dict[str, str]:
        matches = [row for row in rows if row["unit_id"] == unit_id]
        if not matches:
            raise SystemExit(f"Unknown unit_id: {unit_id}")
        if len(matches) > 1:
            raise SystemExit(f"Duplicate unit_id in queue: {unit_id}")
        return matches[0]


def priority_value(row: dict[str, str]) -> int:
    try:
        return int(row.get("priority") or 0)
    except ValueError:
        return 9


def cmd_init(args: argparse.Namespace) -> int:
    protocol_dir = Path(args.protocol_dir).resolve()
    if not protocol_dir.is_dir():
        raise SystemExit(f"Protocol directory not found: {protocol_dir}")
    path = protocol_dir / "audit-queue.tsv"
    if path.exists():
        raise SystemExit(f"Refusing to overwrite existing queue: {path}")
    with path.open("w", encoding="utf-8", newline="") as stream:
        csv.DictWriter(stream, fieldnames=FIELDS, delimiter="\t", lineterminator="\n").writeheader()
    os.chmod(path, 0o600)
    print(f"Initialized {path}")
    return 0


def cmd_next(args: argparse.Namespace) -> int:
    queue = Queue(Path(args.protocol_dir))
    queue._lock()
    try:
        rows = queue.read()
        pending = [(index, row) for index, row in enumerate(rows) if row["status"] == "pending"]
        resumable = [(index, row) for index, row in enumerate(rows) if row["status"] == "in_progress"]
        # Resume an interrupted unit before starting a new one.
        candidates = resumable or pending
        if not candidates:
            print("No pending or resumable queue unit.", file=sys.stderr)
            return 1
        index, row = min(candidates, key=lambda item: (priority_value(item[1]), item[0]))
        if args.mark:
            row["status"] = "in_progress"
            row["attempts"] = str(int(row.get("attempts") or 0) + 1)
            row["updated_at"] = utc_now()
            rows[index] = row
            queue.write(rows)
        print(json.dumps(row, ensure_ascii=False))
        return 0
    finally:
        queue._unlock()


def cmd_set(args: argparse.Namespace) -> int:
    if args.status not in STATUSES:
        raise SystemExit(f"Invalid status: {args.status}")
    queue = Queue(Path(args.protocol_dir))
    queue._lock()
    try:
        rows = queue.read()
        row = queue.find(rows, args.unit_id)
        if args.report:
            row["report_path"] = args.report
        if args.status == "done":
            report = row.get("report_path") or ""
            expected_prefix = f"reports/{row['asset_id']}/{row['commit']}/"
            if not report:
                raise SystemExit(f"Refusing to mark {args.unit_id} done without a report_path")
            if Path(report).is_absolute() or not report.startswith(expected_prefix):
                raise SystemExit(
                    f"Refusing to mark {args.unit_id} done; report_path must start with {expected_prefix}: {report}"
                )
            if not (queue.protocol_dir / report).is_file():
                raise SystemExit(f"Refusing to mark {args.unit_id} done; report is missing: {report}")
        row["status"] = args.status
        if args.blocker is not None:
            row["blocker"] = args.blocker
        elif args.status != "blocked":
            row["blocker"] = ""
        row["updated_at"] = utc_now()
        queue.write(rows)
        print(json.dumps(row, ensure_ascii=False))
        return 0
    finally:
        queue._unlock()


def cmd_list(args: argparse.Namespace) -> int:
    queue = Queue(Path(args.protocol_dir))
    rows = queue.read()
    if args.status:
        rows = [row for row in rows if row["status"] == args.status]
    if args.format == "json":
        print(json.dumps(rows, ensure_ascii=False, indent=2))
    else:
        print("\t".join(FIELDS))
        for row in rows:
            print("\t".join(row.get(field, "") for field in FIELDS))
    return 0


def cmd_summary(args: argparse.Namespace) -> int:
    rows = Queue(Path(args.protocol_dir)).read()
    counts = {status: 0 for status in sorted(STATUSES)}
    by_asset: dict[str, list[str]] = {}
    for row in rows:
        counts[row["status"]] = counts.get(row["status"], 0) + 1
        by_asset.setdefault(row["asset_id"], []).append(row["status"])
    completed = {"done", "skipped"}
    payload = {
        "protocol_dir": str(Path(args.protocol_dir).resolve()),
        "total": len(rows),
        "counts": counts,
        "assets": len(by_asset),
        "done_assets": sum(all(status in completed for status in statuses) for statuses in by_asset.values()),
    }
    print(json.dumps(payload, ensure_ascii=False, indent=2))
    return 0


def git_output(repo: Path, *arguments: str) -> str:
    result = subprocess.run(
        ["git", "-C", str(repo), *arguments],
        check=False,
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        raise RuntimeError(result.stderr.strip() or f"git {' '.join(arguments)} failed")
    return result.stdout.strip()


def cmd_validate(args: argparse.Namespace) -> int:
    queue = Queue(Path(args.protocol_dir))
    rows = queue.read()
    errors: list[str] = []
    seen: set[str] = set()
    targets: dict[tuple[str, str, str], str] = {}
    reports: dict[str, str] = {}
    for index, row in enumerate(rows, start=2):
        unit = row["unit_id"] or f"row-{index}"
        if not row["unit_id"]:
            errors.append(f"line {index}: missing unit_id")
            continue
        if unit in seen:
            errors.append(f"line {index}: duplicate unit_id {unit}")
        seen.add(unit)
        for field in ("asset_id", "repo_slug", "commit", "contract_path", "status"):
            if not row[field]:
                errors.append(f"{unit}: missing {field}")
        if row["status"] not in STATUSES:
            errors.append(f"{unit}: invalid status {row['status']}")
        if row["repo_slug"] and row["commit"] and row["contract_path"]:
            target = (row["repo_slug"], row["commit"], row["contract_path"])
            if target in targets:
                errors.append(
                    f"{unit}: duplicate audit target {row['repo_slug']}@{row['commit']}:{row['contract_path']} "
                    f"(already queued as {targets[target]})"
                )
            else:
                targets[target] = unit
        report = row.get("report_path") or ""
        if report:
            if report in reports:
                errors.append(f"{unit}: duplicate report_path {report} (already used by {reports[report]})")
            else:
                reports[report] = unit
        expected_prefix = f"reports/{row['asset_id']}/{row['commit']}/"
        if report and (Path(report).is_absolute() or not report.startswith(expected_prefix)):
            errors.append(f"{unit}: report_path must start with {expected_prefix}: {report}")
        if row["status"] == "done" and not report:
            errors.append(f"{unit}: done without report_path")
        if args.require_reports and row["status"] == "done" and not (queue.protocol_dir / report).is_file():
            errors.append(f"{unit}: done but report missing: {report}")
        repo = queue.protocol_dir / "repos" / row["repo_slug"]
        if not (repo / ".git").exists():
            errors.append(f"{unit}: repository not cloned: {repo}")
            continue
        try:
            head = git_output(repo, "rev-parse", "HEAD")
            if head != row["commit"]:
                errors.append(f"{unit}: HEAD {head} does not match commit {row['commit']}")
            git_output(repo, "cat-file", "-e", f"{row['commit']}:{row['contract_path']}")
        except RuntimeError as error:
            errors.append(f"{unit}: {error}")
    if errors:
        print("Queue validation failed:", file=sys.stderr)
        for error in errors:
            print(f"  - {error}", file=sys.stderr)
        return 1
    print(f"Queue valid: {len(rows)} units")
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    init_parser = subparsers.add_parser("init", help="Create an empty audit queue")
    init_parser.add_argument("protocol_dir")
    init_parser.set_defaults(func=cmd_init)

    next_parser = subparsers.add_parser("next", help="Print the next pending or resumable unit")
    next_parser.add_argument("protocol_dir")
    next_parser.add_argument("--mark", action="store_true", help="Mark the returned unit in_progress")
    next_parser.set_defaults(func=cmd_next)

    set_parser = subparsers.add_parser("set", help="Update one queue unit")
    set_parser.add_argument("protocol_dir")
    set_parser.add_argument("unit_id")
    set_parser.add_argument("status", choices=sorted(STATUSES))
    set_parser.add_argument("--report", help="Set report_path, relative to the protocol directory")
    set_parser.add_argument("--blocker", help="Set the blocker text")
    set_parser.set_defaults(func=cmd_set)

    list_parser = subparsers.add_parser("list", help="List queue rows")
    list_parser.add_argument("protocol_dir")
    list_parser.add_argument("--status", choices=sorted(STATUSES))
    list_parser.add_argument("--format", choices=["tsv", "json"], default="tsv")
    list_parser.set_defaults(func=cmd_list)

    summary_parser = subparsers.add_parser("summary", help="Summarize queue progress")
    summary_parser.add_argument("protocol_dir")
    summary_parser.set_defaults(func=cmd_summary)

    validate_parser = subparsers.add_parser("validate", help="Validate queue rows against cloned repositories")
    validate_parser.add_argument("protocol_dir")
    validate_parser.add_argument("--require-reports", action="store_true")
    validate_parser.set_defaults(func=cmd_validate)

    return parser


def main() -> int:
    parser = build_parser()
    args = parser.parse_args()
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
