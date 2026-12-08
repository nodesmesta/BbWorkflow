#!/usr/bin/env python3
"""Build the local SQLite hybrid retrieval index for Knowledge."""

from __future__ import annotations

import argparse
import json
import os
import re
import sqlite3
import tempfile
from pathlib import Path
from typing import Any, Iterable

import numpy as np
from fastembed import TextEmbedding

from server import MODEL_NAME, source_fingerprint


MAX_EMBED_CHARS = 1400
MAX_EXCERPT_CHARS = 1800
HEADING_RE = re.compile(r"^(#{1,4})\s+(.+?)\s*#*\s*$", re.MULTILINE)


def markdown_docs(corpus: Path) -> Iterable[dict[str, Any]]:
    for path in sorted(corpus.glob("categories/**/*.md")):
        text = path.read_text(encoding="utf-8", errors="replace")
        headings = list(HEADING_RE.finditer(text))
        if not headings:
            headings = [None]
        for index, heading in enumerate(headings):
            start = heading.start() if heading else 0
            end = headings[index + 1].start() if heading and index + 1 < len(headings) else len(text)
            section = text[start:end].strip()
            if not section:
                continue
            line_start = text.count("\n", 0, start) + 1
            line_end = text.count("\n", 0, end) + 1
            title = heading.group(2) if heading else path.stem.replace("-", " ")
            protocol_type = path.parent.name
            rel = path.relative_to(corpus).as_posix()
            yield {
                "kind": "category_guide", "protocol_type": protocol_type, "title": title,
                "source_path": rel, "source_ref": f"{rel}#L{line_start}-L{line_end}",
                "source_url": "", "excerpt": section[:MAX_EXCERPT_CHARS],
                "body": section, "search_text": section, "embed_text": section[:MAX_EMBED_CHARS],
            }


def finding_docs(corpus: Path) -> Iterable[dict[str, Any]]:
    for path in sorted(corpus.glob("data/findings/protocols/*.json")):
        protocol_type = path.stem
        rows = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(rows, list):
            continue
        rel = path.relative_to(corpus).as_posix()
        for row in rows:
            if not isinstance(row, dict):
                continue
            title = str(row.get("title") or "Untitled finding").strip()
            summary = str(row.get("summary") or "").strip()
            content = str(row.get("content") or "").strip()
            finding_id = str(row.get("id") or "unknown")
            excerpt = (summary or content)[:MAX_EXCERPT_CHARS]
            embed_text = f"{title}\n{summary}"[:MAX_EMBED_CHARS]
            yield {
                "kind": "historical_finding", "protocol_type": protocol_type, "title": title,
                "source_path": rel, "source_ref": f"{rel}#id={finding_id}",
                "source_url": str(row.get("source_link") or ""), "excerpt": excerpt,
                "body": f"{title}\n\n{summary}\n\n{content}",
                "search_text": f"{title}\n\n{summary}\n\n{content}", "embed_text": embed_text,
            }


def all_docs(corpus: Path) -> list[dict[str, Any]]:
    return [*markdown_docs(corpus), *finding_docs(corpus)]


def build(corpus: Path, db_path: Path, force: bool = False) -> None:
    corpus = corpus.resolve()
    if not (corpus / "README.md").is_file():
        raise SystemExit(f"Knowledge corpus not found or invalid: {corpus}")
    fingerprint = source_fingerprint(corpus)
    if db_path.is_file() and not force:
        try:
            with sqlite3.connect(db_path) as existing:
                meta = dict(existing.execute("SELECT key, value FROM meta"))
            if meta.get("source_fingerprint") == fingerprint and meta.get("model_name") == MODEL_NAME:
                print(f"Knowledge RAG index is current: {db_path}")
                return
        except sqlite3.Error:
            pass
    documents = all_docs(corpus)
    if not documents:
        raise SystemExit("No Markdown category guides or JSON findings were found.")

    db_path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(prefix="knowledge-rag-", suffix=".sqlite3", dir=db_path.parent, delete=False) as tmp:
        temp_path = Path(tmp.name)
    try:
        db = sqlite3.connect(temp_path)
        db.execute("PRAGMA journal_mode=OFF")
        db.execute("PRAGMA synchronous=OFF")
        db.executescript("""
            CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE docs (
                id INTEGER PRIMARY KEY,
                kind TEXT NOT NULL,
                protocol_type TEXT NOT NULL,
                title TEXT NOT NULL,
                source_path TEXT NOT NULL,
                source_ref TEXT NOT NULL,
                source_url TEXT NOT NULL,
                excerpt TEXT NOT NULL,
                body TEXT NOT NULL,
                embedding BLOB NOT NULL
            );
            CREATE VIRTUAL TABLE docs_fts USING fts5(title, protocol_type, body, tokenize='unicode61');
        """)

        model = TextEmbedding(model_name=MODEL_NAME, threads=4)
        batch_size = 128
        for offset in range(0, len(documents), batch_size):
            batch = documents[offset:offset + batch_size]
            vectors = model.passage_embed([d["embed_text"] for d in batch])
            for doc, vector in zip(batch, vectors):
                vector = np.asarray(vector, dtype=np.float32)
                cur = db.execute(
                    "INSERT INTO docs(kind, protocol_type, title, source_path, source_ref, source_url, excerpt, body, embedding) "
                    "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    (doc["kind"], doc["protocol_type"], doc["title"], doc["source_path"], doc["source_ref"],
                     doc["source_url"], doc["excerpt"], doc["body"], vector.tobytes()),
                )
                db.execute(
                    "INSERT INTO docs_fts(rowid, title, protocol_type, body) VALUES (?, ?, ?, ?)",
                    (cur.lastrowid, doc["title"], doc["protocol_type"], doc["search_text"]),
                )
            if (offset + len(batch)) % 512 == 0 or offset + len(batch) == len(documents):
                print(f"Indexed {offset + len(batch)}/{len(documents)} documents", flush=True)

        db.executemany("INSERT INTO meta(key, value) VALUES (?, ?)", [
            ("model_name", MODEL_NAME),
            ("source_fingerprint", fingerprint),
            ("corpus_path", str(corpus)),
            ("document_count", str(len(documents))),
        ])
        db.commit()
        db.close()
        os.replace(temp_path, db_path)
    except BaseException:
        try:
            temp_path.unlink(missing_ok=True)
        finally:
            raise

    categories = sum(d["kind"] == "category_guide" for d in documents)
    findings = len(documents) - categories
    print(f"Built {db_path}: {categories} category chunks, {findings} historical findings")
    print(f"Embedding model: {MODEL_NAME}")


def main() -> None:
    default_corpus = Path(__file__).resolve().parents[4] / "Knowledge" / "protocol-vulnerabilities-index"
    cache = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache"))
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build", choices=["build"], help="Build or replace the local RAG index")
    parser.add_argument("--corpus", type=Path, default=Path(os.environ.get("KNOWLEDGE_CORPUS_PATH", default_corpus)))
    parser.add_argument("--db", type=Path, default=Path(os.environ.get("KNOWLEDGE_RAG_DB", cache / "immunefi-knowledge-rag" / "index.sqlite3")))
    parser.add_argument("--force", action="store_true", help="Rebuild even when the corpus fingerprint is unchanged")
    args = parser.parse_args()
    build(args.corpus, args.db, force=args.force)


if __name__ == "__main__":
    main()
