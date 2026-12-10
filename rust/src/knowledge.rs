use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fastembed::{EmbeddingModel, TextEmbedding, TextInitOptions};
use regex::Regex;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const MODEL_NAME: &str = "BAAI/bge-small-en-v1.5";
const EMBEDDING_DIM: usize = 384;
const MAX_EMBED_CHARS: usize = 1400;
const MAX_EXCERPT_CHARS: usize = 1800;
const STOPWORDS: &[&str] = &[
    "about", "after", "again", "against", "also", "because", "before", "being", "between", "could",
    "does", "from", "have", "into", "over", "same", "should", "such", "than", "that", "their",
    "there", "these", "this", "those", "through", "under", "using", "were", "what", "when",
    "where", "which", "while", "with", "would", "your",
];

#[derive(Clone)]
struct Document {
    kind: String,
    protocol_type: String,
    title: String,
    source_path: String,
    source_ref: String,
    source_url: String,
    excerpt: String,
    body: String,
    search_text: String,
    embed_text: String,
}

#[derive(Clone)]
struct IndexedDocument {
    id: i64,
    kind: String,
    protocol_type: String,
    title: String,
    source_path: String,
    source_ref: String,
    source_url: String,
    embedding: Vec<f32>,
}

pub struct KnowledgeIndex {
    db_path: PathBuf,
    documents: Vec<IndexedDocument>,
    model: Mutex<TextEmbedding>,
}

pub fn source_fingerprint(corpus: &Path) -> laravel::Result<String> {
    let files = corpus_files(corpus)?;
    let mut digest = Sha256::new();
    for path in files {
        let metadata = fs::metadata(&path).map_err(laravel::Error::from)?;
        let modified = metadata
            .modified()
            .map_err(laravel::Error::from)?
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| laravel::Error::msg(error.to_string()))?
            .as_nanos();
        let relative = path
            .strip_prefix(corpus)
            .map_err(|error| laravel::Error::msg(error.to_string()))?
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        digest.update(format!("{relative}\0{}\0{modified}\n", metadata.len()).as_bytes());
    }
    let fingerprint = digest.finalize();
    Ok(fingerprint
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

pub fn build_index(corpus: &Path, db_path: &Path, model_cache: &Path) -> laravel::Result<String> {
    let corpus = corpus.canonicalize().map_err(|error| {
        laravel::Error::msg(format!("Knowledge corpus is unavailable: {error}"))
    })?;
    if !corpus.join("README.md").is_file() {
        return Err(laravel::Error::msg(format!(
            "Knowledge corpus is missing or invalid: {}",
            corpus.display()
        )));
    }
    let fingerprint = source_fingerprint(&corpus)?;
    if db_path.is_file() && index_is_current(db_path, &fingerprint).unwrap_or(false) {
        return Ok(format!(
            "Knowledge RAG index is current: {}",
            db_path.display()
        ));
    }

    let documents = collect_documents(&corpus)?;
    if documents.is_empty() {
        return Err(laravel::Error::msg(
            "No Markdown category guides or JSON findings were found in the Knowledge corpus.",
        ));
    }
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent).map_err(laravel::Error::from)?;
    }
    fs::create_dir_all(model_cache).map_err(laravel::Error::from)?;

    let mut model = TextEmbedding::try_new(
        TextInitOptions::new(EmbeddingModel::BGESmallENV15)
            .with_cache_dir(model_cache.to_owned())
            .with_show_download_progress(true),
    )
    .map_err(|error| {
        laravel::Error::msg(format!(
            "Could not load the Knowledge embedding model: {error}"
        ))
    })?;
    let temp_path = temporary_database_path(db_path)?;
    let result = build_database(&mut model, &documents, &corpus, &fingerprint, &temp_path);
    if let Err(error) = result {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    fs::rename(&temp_path, db_path).map_err(laravel::Error::from)?;

    let category_count = documents
        .iter()
        .filter(|document| document.kind == "category_guide")
        .count();
    Ok(format!(
        "Built {}: {category_count} category chunks, {} historical findings\nEmbedding model: {MODEL_NAME}",
        db_path.display(),
        documents.len() - category_count
    ))
}

impl KnowledgeIndex {
    pub fn open(corpus: PathBuf, db_path: PathBuf, model_cache: PathBuf) -> laravel::Result<Self> {
        if !corpus.is_dir() {
            return Err(laravel::Error::msg(format!(
                "Knowledge corpus is missing: {}. Run setup:runtime or set KNOWLEDGE_CORPUS_PATH.",
                corpus.display()
            )));
        }
        if !db_path.is_file() {
            return Err(laravel::Error::msg(format!(
                "Knowledge RAG index is missing: {}. Run setup:runtime or set KNOWLEDGE_RAG_DB.",
                db_path.display()
            )));
        }
        let fingerprint = source_fingerprint(&corpus)?;
        let connection = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(laravel::Error::from)?;
        let meta = read_meta(&connection)?;
        if meta.get("source_fingerprint") != Some(&fingerprint) {
            return Err(laravel::Error::msg(
                "Knowledge corpus changed since indexing. Rebuild the local RAG index before searching.",
            ));
        }
        if meta.get("model_name").map(String::as_str) != Some(MODEL_NAME) {
            return Err(laravel::Error::msg(
                "RAG embedding model differs from the indexed model. Rebuild the local index.",
            ));
        }
        let mut statement = connection
            .prepare("SELECT id, kind, protocol_type, title, source_path, source_ref, source_url, excerpt, embedding FROM docs ORDER BY id")
            .map_err(laravel::Error::from)?;
        let rows = statement
            .query_map([], |row| {
                let blob: Vec<u8> = row.get(8)?;
                Ok(IndexedDocument {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    protocol_type: row.get(2)?,
                    title: row.get(3)?,
                    source_path: row.get(4)?,
                    source_ref: row.get(5)?,
                    source_url: row.get(6)?,
                    embedding: decode_vector(&blob),
                })
            })
            .map_err(laravel::Error::from)?;
        let documents = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(laravel::Error::from)?;
        if documents.is_empty() {
            return Err(laravel::Error::msg("Knowledge RAG index is empty."));
        }
        if documents.iter().any(|document| {
            document.embedding.len() != EMBEDDING_DIM
                || document.embedding.iter().any(|value| !value.is_finite())
        }) {
            return Err(laravel::Error::msg(
                "Knowledge RAG index contains a malformed embedding vector. Rebuild the local index.",
            ));
        }
        fs::create_dir_all(&model_cache).map_err(laravel::Error::from)?;
        let model = TextEmbedding::try_new(
            TextInitOptions::new(EmbeddingModel::BGESmallENV15)
                .with_cache_dir(model_cache)
                .with_show_download_progress(true),
        )
        .map_err(|error| {
            laravel::Error::msg(format!(
                "Could not load the Knowledge embedding model: {error}"
            ))
        })?;
        Ok(Self {
            db_path,
            documents,
            model: Mutex::new(model),
        })
    }

    pub fn search(
        &self,
        query: &str,
        protocol_type: Option<&str>,
        top_k: usize,
    ) -> laravel::Result<Vec<Value>> {
        if query.trim().is_empty() {
            return Err(laravel::Error::msg("query must not be empty"));
        }
        let top_k = top_k.clamp(1, 10);
        let allowed = protocol_type
            .map(|value| value.trim().to_lowercase().replace('_', "-"))
            .filter(|value| !value.is_empty());
        let query_vector = self
            .model
            .lock()
            .map_err(|_| laravel::Error::msg("Knowledge embedding model lock was poisoned"))?
            .embed([query], None)
            .map_err(|error| {
                laravel::Error::msg(format!("Could not embed Knowledge search query: {error}"))
            })?
            .into_iter()
            .next()
            .ok_or_else(|| {
                laravel::Error::msg("Knowledge embedding model returned no query vector")
            })?;
        if query_vector.len() != EMBEDDING_DIM
            || query_vector.iter().any(|value| !value.is_finite())
        {
            return Err(laravel::Error::msg(
                "Knowledge embedding model returned a malformed query vector",
            ));
        }
        let eligible = self
            .documents
            .iter()
            .enumerate()
            .filter(|(_, document)| {
                allowed.as_ref().is_none_or(|allowed| {
                    document.protocol_type == *allowed || document.protocol_type == "general"
                })
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        let mut dense_order = eligible;
        dense_order.sort_by(|left, right| {
            dot(&self.documents[*right].embedding, &query_vector)
                .total_cmp(&dot(&self.documents[*left].embedding, &query_vector))
        });
        dense_order.truncate(80);

        let terms = query_terms(query);
        let lexical_order = self.lexical_search(&terms, allowed.as_deref())?;
        let mut fused: Vec<(usize, f64)> = Vec::new();
        let mut position_by_index: HashMap<usize, usize> = HashMap::new();
        for order in [&dense_order[..], &lexical_order[..]] {
            for (rank, index) in order.iter().copied().enumerate() {
                let contribution = 1.0 / (60 + rank + 1) as f64;
                if let Some(position) = position_by_index.get(&index).copied() {
                    fused[position].1 += contribution;
                } else {
                    position_by_index.insert(index, fused.len());
                    fused.push((index, contribution));
                }
            }
        }
        fused.sort_by(|left, right| right.1.total_cmp(&left.1));

        let connection = Connection::open_with_flags(
            &self.db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(laravel::Error::from)?;
        let mut output = Vec::new();
        for (index, score) in fused.into_iter().take(top_k) {
            let document = &self.documents[index];
            let body: String = connection
                .query_row(
                    "SELECT body FROM docs WHERE id = ?1",
                    [document.id],
                    |row| row.get(0),
                )
                .map_err(laravel::Error::from)?;
            output.push(json!({
                "rank": output.len() + 1,
                "score": (score * 1_000_000.0).round() / 1_000_000.0,
                "kind": document.kind,
                "protocol_type": document.protocol_type,
                "title": document.title,
                "source": document.source_path,
                "citation": document.source_ref,
                "source_url": document.source_url,
                "excerpt": extract_excerpt(&body, &terms),
            }));
        }
        Ok(output)
    }

    fn lexical_search(
        &self,
        terms: &[String],
        allowed: Option<&str>,
    ) -> laravel::Result<Vec<usize>> {
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let fts_query = terms
            .iter()
            .map(|term| format!("\"{term}\""))
            .collect::<Vec<_>>()
            .join(" OR ");
        let connection = Connection::open_with_flags(
            &self.db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(laravel::Error::from)?;
        let sql = if allowed.is_some() {
            "SELECT rowid FROM docs_fts WHERE docs_fts MATCH ?1 AND protocol_type IN (?2, 'general') ORDER BY bm25(docs_fts, 4.0, 1.0, 1.0) LIMIT 80"
        } else {
            "SELECT rowid FROM docs_fts WHERE docs_fts MATCH ?1 ORDER BY bm25(docs_fts, 4.0, 1.0, 1.0) LIMIT 80"
        };
        let mut statement = connection.prepare(sql).map_err(laravel::Error::from)?;
        let rows = if let Some(allowed) = allowed {
            statement
                .query_map(params![fts_query, allowed], |row| row.get::<_, i64>(0))?
                .collect::<Result<Vec<_>, _>>()
        } else {
            statement
                .query_map(params![fts_query], |row| row.get::<_, i64>(0))?
                .collect::<Result<Vec<_>, _>>()
        }
        .map_err(laravel::Error::from)?;
        let index_by_id = self
            .documents
            .iter()
            .enumerate()
            .map(|(index, document)| (document.id, index))
            .collect::<HashMap<_, _>>();
        let mut order = Vec::new();
        for row_id in rows {
            if let Some(index) = index_by_id.get(&row_id) {
                order.push(*index);
            }
        }
        Ok(order)
    }
}

fn build_database(
    model: &mut TextEmbedding,
    documents: &[Document],
    corpus: &Path,
    fingerprint: &str,
    destination: &Path,
) -> laravel::Result<()> {
    let mut connection = Connection::open(destination).map_err(laravel::Error::from)?;
    connection
        .execute_batch(
            "PRAGMA journal_mode=OFF;
             PRAGMA synchronous=OFF;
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
             CREATE VIRTUAL TABLE docs_fts USING fts5(title, protocol_type, body, tokenize='unicode61');",
        )
        .map_err(laravel::Error::from)?;
    let tx = connection.transaction().map_err(laravel::Error::from)?;
    for batch in documents.chunks(128) {
        let embedding_texts = batch
            .iter()
            .map(|document| document.embed_text.as_str())
            .collect::<Vec<_>>();
        let embeddings = model.embed(&embedding_texts, None).map_err(|error| {
            laravel::Error::msg(format!("Could not embed Knowledge corpus: {error}"))
        })?;
        if embeddings.len() != batch.len() {
            return Err(laravel::Error::msg(
                "Knowledge embedding model returned an incomplete batch",
            ));
        }
        for (document, embedding) in batch.iter().zip(embeddings) {
            if embedding.len() != EMBEDDING_DIM || embedding.iter().any(|value| !value.is_finite())
            {
                return Err(laravel::Error::msg(format!(
                    "Knowledge embedding for {:?} has an invalid vector shape or value",
                    document.source_path
                )));
            }
            let blob = encode_vector(&embedding);
            tx.execute(
                "INSERT INTO docs(kind, protocol_type, title, source_path, source_ref, source_url, excerpt, body, embedding) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![document.kind, document.protocol_type, document.title, document.source_path, document.source_ref, document.source_url, document.excerpt, document.body, blob],
            )
            .map_err(laravel::Error::from)?;
            let rowid = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO docs_fts(rowid, title, protocol_type, body) VALUES (?1, ?2, ?3, ?4)",
                params![
                    rowid,
                    document.title,
                    document.protocol_type,
                    document.search_text
                ],
            )
            .map_err(laravel::Error::from)?;
        }
    }
    for (key, value) in [
        ("model_name", MODEL_NAME.to_owned()),
        ("source_fingerprint", fingerprint.to_owned()),
        ("corpus_path", corpus.to_string_lossy().into_owned()),
        ("document_count", documents.len().to_string()),
    ] {
        tx.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2)",
            params![key, value],
        )
        .map_err(laravel::Error::from)?;
    }
    tx.commit().map_err(laravel::Error::from)
}

fn index_is_current(path: &Path, fingerprint: &str) -> laravel::Result<bool> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(laravel::Error::from)?;
    let meta = read_meta(&connection)?;
    Ok(
        meta.get("source_fingerprint").map(String::as_str) == Some(fingerprint)
            && meta.get("model_name").map(String::as_str) == Some(MODEL_NAME),
    )
}

fn read_meta(connection: &Connection) -> laravel::Result<HashMap<String, String>> {
    let mut statement = connection
        .prepare("SELECT key, value FROM meta")
        .map_err(laravel::Error::from)?;
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(laravel::Error::from)?;
    rows.collect::<Result<HashMap<_, _>, _>>()
        .map_err(laravel::Error::from)
}

fn corpus_files(corpus: &Path) -> laravel::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    walk(corpus, corpus, &mut files)?;
    files.sort_by_key(|path| {
        path.strip_prefix(corpus)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    });
    Ok(files)
}

fn walk(root: &Path, directory: &Path, files: &mut Vec<PathBuf>) -> laravel::Result<()> {
    for entry in fs::read_dir(directory).map_err(laravel::Error::from)? {
        let entry = entry.map_err(laravel::Error::from)?;
        let path = entry.path();
        let kind = entry.file_type().map_err(laravel::Error::from)?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            walk(root, &path, files)?;
        } else if kind.is_file() && is_index_source(root, &path) {
            files.push(path);
        }
    }
    Ok(())
}

fn is_index_source(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let components = relative.components().collect::<Vec<_>>();
    matches!(components.first(), Some(std::path::Component::Normal(category)) if *category == std::ffi::OsStr::new("categories"))
        && path.extension().and_then(|extension| extension.to_str()) == Some("md")
        || relative.starts_with("data/findings/protocols")
            && path.extension().and_then(|extension| extension.to_str()) == Some("json")
            && components.len() == 4
}

fn collect_documents(corpus: &Path) -> laravel::Result<Vec<Document>> {
    let heading_re = Regex::new(r"(?m)^(#{1,4})\s+(.+?)\s*#*\s*$")
        .map_err(|error| laravel::Error::msg(error.to_string()))?;
    let mut documents = Vec::new();
    for path in corpus_files(corpus)? {
        let relative = path
            .strip_prefix(corpus)
            .map_err(|error| laravel::Error::msg(error.to_string()))?
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        if path.extension().and_then(|extension| extension.to_str()) == Some("md") {
            let bytes = fs::read(&path).map_err(laravel::Error::from)?;
            let text = String::from_utf8_lossy(&bytes);
            let headings = heading_re
                .captures_iter(&text)
                .filter_map(|captures| {
                    let whole = captures.get(0)?;
                    let title = captures.get(2)?;
                    Some((whole.start(), whole.end(), title.as_str().to_owned()))
                })
                .collect::<Vec<_>>();
            let section_starts = if headings.is_empty() {
                vec![(
                    0,
                    text.len(),
                    path.file_stem()
                        .map(|name| name.to_string_lossy().replace('-', " "))
                        .unwrap_or_default(),
                )]
            } else {
                headings
                    .iter()
                    .enumerate()
                    .map(|(index, (start, _, title))| {
                        (
                            *start,
                            headings
                                .get(index + 1)
                                .map(|heading| heading.0)
                                .unwrap_or(text.len()),
                            title.clone(),
                        )
                    })
                    .collect()
            };
            let protocol_type = path
                .parent()
                .and_then(Path::file_name)
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            for (start, end, title) in section_starts {
                let section = text[start..end].trim();
                if section.is_empty() {
                    continue;
                }
                let line_start = text[..start].bytes().filter(|byte| *byte == b'\n').count() + 1;
                let line_end = text[..end].bytes().filter(|byte| *byte == b'\n').count() + 1;
                documents.push(Document {
                    kind: "category_guide".to_owned(),
                    protocol_type: protocol_type.clone(),
                    title,
                    source_path: relative.clone(),
                    source_ref: format!("{relative}#L{line_start}-L{line_end}"),
                    source_url: String::new(),
                    excerpt: take_chars(section, MAX_EXCERPT_CHARS),
                    body: section.to_owned(),
                    search_text: section.to_owned(),
                    embed_text: take_chars(section, MAX_EMBED_CHARS),
                });
            }
        } else {
            let json: Value = serde_json::from_slice(
                &fs::read(&path).map_err(laravel::Error::from)?,
            )
            .map_err(|error| {
                laravel::Error::msg(format!(
                    "Invalid Knowledge finding JSON {}: {error}",
                    path.display()
                ))
            })?;
            let Some(rows) = json.as_array() else {
                continue;
            };
            let protocol_type = path
                .file_stem()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            for row in rows {
                let Some(row) = row.as_object() else {
                    continue;
                };
                let title = json_string(row.get("title"), "Untitled finding")
                    .trim()
                    .to_owned();
                let summary = json_string(row.get("summary"), "").trim().to_owned();
                let content = json_string(row.get("content"), "").trim().to_owned();
                let finding_id = json_string(row.get("id"), "unknown");
                let excerpt = take_chars(
                    if summary.is_empty() {
                        &content
                    } else {
                        &summary
                    },
                    MAX_EXCERPT_CHARS,
                );
                let embed_text = take_chars(&format!("{title}\n{summary}"), MAX_EMBED_CHARS);
                let body = format!("{title}\n\n{summary}\n\n{content}");
                documents.push(Document {
                    kind: "historical_finding".to_owned(),
                    protocol_type: protocol_type.clone(),
                    title: title.clone(),
                    source_path: relative.clone(),
                    source_ref: format!("{relative}#id={finding_id}"),
                    source_url: json_string(row.get("source_link"), ""),
                    excerpt,
                    search_text: body.clone(),
                    body,
                    embed_text,
                });
            }
        }
    }
    Ok(documents)
}

fn json_string(value: Option<&Value>, fallback: &str) -> String {
    match value {
        Some(Value::String(value)) => value.clone(),
        Some(Value::Null) | None => fallback.to_owned(),
        Some(value) => value.to_string(),
    }
}

fn query_terms(query: &str) -> Vec<String> {
    let token_re = Regex::new(r"[a-zA-Z0-9_]{2,}").expect("fixed Knowledge token regex is valid");
    let stopwords = STOPWORDS.iter().copied().collect::<HashSet<_>>();
    let mut seen = HashSet::new();
    token_re
        .find_iter(&query.to_lowercase())
        .map(|token| token.as_str().to_owned())
        .filter(|token| !stopwords.contains(token.as_str()) && seen.insert(token.clone()))
        .collect()
}

fn extract_excerpt(body: &str, terms: &[String]) -> String {
    if body.chars().count() <= MAX_EXCERPT_CHARS {
        return body.to_owned();
    }
    let lower = body.to_lowercase();
    let first = terms
        .iter()
        .filter_map(|term| lower.find(term))
        .min()
        .map(|byte_index| lower[..byte_index].chars().count());
    let start = first
        .map(|position| position.saturating_sub(MAX_EXCERPT_CHARS / 3))
        .unwrap_or(0);
    let chars = body.chars().collect::<Vec<_>>();
    let end = (start + MAX_EXCERPT_CHARS).min(chars.len());
    let mut excerpt = String::new();
    if start > 0 {
        excerpt.push('…');
    }
    excerpt.extend(chars[start..end].iter());
    if end < chars.len() {
        excerpt.push('…');
    }
    excerpt
}

fn dot(left: &[f32], right: &[f32]) -> f32 {
    left.iter().zip(right).map(|(a, b)| a * b).sum()
}

fn encode_vector(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn decode_vector(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect()
}

fn take_chars(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

fn temporary_database_path(path: &Path) -> laravel::Result<PathBuf> {
    let parent = path
        .parent()
        .ok_or_else(|| laravel::Error::msg("Knowledge index database path has no parent"))?;
    let name = path
        .file_name()
        .ok_or_else(|| laravel::Error::msg("Knowledge index database path has no file name"))?
        .to_string_lossy();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| laravel::Error::msg(error.to_string()))?
        .as_nanos();
    Ok(parent.join(format!(".{name}.{}.{}.tmp", std::process::id(), nonce)))
}
