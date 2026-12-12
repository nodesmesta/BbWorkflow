use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use laravel::process::Process;

pub async fn sync_knowledge(
    environment: &BTreeMap<String, String>,
    run_dir: Option<&Path>,
) -> laravel::Result<String> {
    let corpus = required_path(environment, "AUDITOR_KNOWLEDGE_CORPUS")?;
    let audit_home = environment
        .get("AUDIT_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| corpus.parent().unwrap_or(Path::new(".")).to_owned());
    let index_db = environment
        .get("AUDITOR_KNOWLEDGE_INDEX_DB")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| audit_home.join("cache/index.sqlite3"));
    let source_url = required_setting(environment, "AUDITOR_KNOWLEDGE_SOURCE_URL")?;
    let configured_branch = required_setting(environment, "AUDITOR_KNOWLEDGE_BRANCH")?;
    if !corpus.join(".git").is_dir() {
        return Err(laravel::Error::msg(
            "Knowledge corpus checkout is missing; configure AUDITOR_KNOWLEDGE_CORPUS.",
        ));
    }

    let origin = git_output(&corpus, &["remote", "get-url", "origin"], environment).await?;
    if !same_git_origin(origin.trim(), source_url) {
        return Err(laravel::Error::msg(format!(
            "Unexpected Knowledge corpus origin: {} (configured source: {source_url})",
            origin.trim(),
        )));
    }
    let changes = git_output(
        &corpus,
        &["status", "--porcelain", "--untracked-files=normal"],
        environment,
    )
    .await?;
    if !changes.trim().is_empty() {
        return Err(laravel::Error::msg(
            "Knowledge corpus has local changes; refusing to update over them.",
        ));
    }
    let current_branch = git_output(&corpus, &["branch", "--show-current"], environment).await?;
    if current_branch.trim() != configured_branch {
        return Err(laravel::Error::msg(
            "Knowledge corpus is not on the configured branch; rerun setup or select the configured branch.",
        ));
    }

    run_git(&corpus, &["fetch", "--prune", "origin"], environment).await?;
    let upstream_branch = format!("origin/{configured_branch}");
    run_git(
        &corpus,
        &["merge", "--ff-only", upstream_branch.as_str()],
        environment,
    )
    .await?;
    let head = git_output(&corpus, &["rev-parse", "HEAD"], environment).await?;
    let upstream_ref = format!("origin/{configured_branch}");
    let upstream_head =
        git_output(&corpus, &["rev-parse", upstream_ref.as_str()], environment).await?;
    if head.trim() != upstream_head.trim() {
        return Err(laravel::Error::msg(
            "Knowledge corpus HEAD does not match the configured upstream branch.",
        ));
    }
    let head_date = git_output(
        &corpus,
        &["show", "-s", "--format=%cI", "HEAD"],
        environment,
    )
    .await?;
    let content_commit = git_output(
        &corpus,
        &[
            "log",
            "-1",
            "--format=%H",
            "HEAD",
            "--",
            "categories",
            "data/findings/protocols",
        ],
        environment,
    )
    .await?;
    let content_date = git_output(
        &corpus,
        &[
            "log",
            "-1",
            "--format=%cI",
            "HEAD",
            "--",
            "categories",
            "data/findings/protocols",
        ],
        environment,
    )
    .await?;
    let checked_at = command_output(
        Path::new("date"),
        &["-u", "+%Y-%m-%dT%H:%M:%SZ"],
        environment,
    )
    .await?;

    let model_cache = environment
        .get("FASTEMBED_CACHE_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| audit_home.join("cache/fastembed"));
    let index_output =
        crate::knowledge::build_index(&corpus, &index_db, &model_cache, environment)?;

    if let Some(run_dir) = run_dir {
        fs::create_dir_all(run_dir).map_err(laravel::Error::from)?;
        let one_line_index_output = index_output.replace('\n', "; ");
        let status = format!(
            "# Knowledge source status\n\n- Checked at: {}\n- Upstream: {} (origin/{})\n- Local HEAD: {}\n- Upstream HEAD: {}\n- HEAD commit date: {}\n- Latest corpus-content commit: {} ({})\n- Source sync: verified\n- RAG index: verified against the synced corpus fingerprint\n- Indexer: built in the Rust application\n- Index status: {}\n\nThe corpus is historical reference material. An old content date alone does not mean the synchronized index is stale. Current program rules and target-code evidence remain authoritative.\n",
            checked_at.trim(),
            origin.trim(),
            configured_branch,
            head.trim(),
            upstream_head.trim(),
            head_date.trim(),
            content_commit.trim(),
            content_date.trim(),
            one_line_index_output,
        );
        atomic_write(
            &run_dir.join("knowledge-source-status.md"),
            status.as_bytes(),
        )?;
    }

    Ok(format!(
        "Knowledge source synced at {}\nSource commit: {} ({})\nLatest corpus-content commit: {} ({})\n{}",
        checked_at.trim(),
        head.trim(),
        head_date.trim(),
        content_commit.trim(),
        content_date.trim(),
        index_output,
    ))
}

fn required_setting<'a>(
    environment: &'a BTreeMap<String, String>,
    key: &str,
) -> laravel::Result<&'a str> {
    environment
        .get(key)
        .map(String::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            laravel::Error::msg(format!(
                "Missing {key} in runtime configuration; rerun setup:runtime."
            ))
        })
}

fn same_git_origin(actual: &str, configured: &str) -> bool {
    strip_git_suffix(actual.trim()) == strip_git_suffix(configured.trim())
}

fn strip_git_suffix(value: &str) -> &str {
    value.strip_suffix(".git").unwrap_or(value)
}

fn atomic_write(path: &Path, contents: &[u8]) -> laravel::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(laravel::Error::msg(format!(
                "Knowledge status output {} must be a regular file",
                path.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(laravel::Error::from(error)),
    }
    let parent = path
        .parent()
        .ok_or_else(|| laravel::Error::msg("Knowledge status output has no parent directory"))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| laravel::Error::msg("Knowledge status output has an invalid filename"))?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(laravel::Error::from)?
        .as_nanos();
    let temporary = parent.join(format!(".{name}.{}.{}.tmp", std::process::id(), nonce));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(laravel::Error::from)?;
    if let Err(error) = file.write_all(contents).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(laravel::Error::from(error));
    }
    drop(file);
    fs::rename(temporary, path).map_err(laravel::Error::from)
}

fn required_path(environment: &BTreeMap<String, String>, key: &str) -> laravel::Result<PathBuf> {
    environment
        .get(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| laravel::Error::msg(format!("{key} must be configured")))
}

async fn git_output(
    corpus: &Path,
    args: &[&str],
    environment: &BTreeMap<String, String>,
) -> laravel::Result<String> {
    let command = git_command(corpus, args, environment);
    let result = command.run().await?.ensure_successful()?;
    Ok(result.output().trim().to_owned())
}

async fn run_git(
    corpus: &Path,
    args: &[&str],
    environment: &BTreeMap<String, String>,
) -> laravel::Result<()> {
    let result = git_command(corpus, args, environment)
        .run()
        .await?
        .ensure_successful()?;
    if !result.error_output().trim().is_empty() {
        tracing::info!(output = %result.error_output().trim(), "git knowledge sync");
    }
    Ok(())
}

fn git_command(corpus: &Path, args: &[&str], environment: &BTreeMap<String, String>) -> Process {
    let mut command = vec![
        "git".to_owned(),
        "-C".to_owned(),
        corpus.to_string_lossy().into_owned(),
    ];
    command.extend(args.iter().map(|arg| (*arg).to_owned()));
    Process::new(command)
        .envs(environment)
        .timeout(std::time::Duration::from_secs(900))
}

async fn command_output(
    program: &Path,
    args: &[&str],
    environment: &BTreeMap<String, String>,
) -> laravel::Result<String> {
    let result = Process::new(
        std::iter::once(program.to_string_lossy().into_owned())
            .chain(args.iter().map(|arg| (*arg).to_owned())),
    )
    .envs(environment)
    .run()
    .await?
    .ensure_successful()?;
    Ok(result.output().trim().to_owned())
}
