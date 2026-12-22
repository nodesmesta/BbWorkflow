use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use laravel::console::{Console, command};

const SOURCE_CONFIG_KEYS: &[&str] = &[
    "AUDITOR_IMMUNEFI_MCP_URL",
    "AUDITOR_IMMUNEFI_MCP_COMMIT",
    "AUDITOR_KNOWLEDGE_SOURCE_URL",
    "AUDITOR_KNOWLEDGE_BRANCH",
    "AUDITOR_KNOWLEDGE_THREADS",
    "AUDITOR_KNOWLEDGE_BATCH_SIZE",
    "AUDITOR_KNOWLEDGE_MIN_MEMORY_GIB",
    "AUDITOR_KNOWLEDGE_MEMORY_PER_THREAD_GIB",
    "AUDITOR_KNOWLEDGE_MEMORY_PER_BATCH_MIB",
    "AUDITOR_KNOWLEDGE_MIN_BATCH_SIZE",
    "AUDITOR_KNOWLEDGE_MAX_BATCH_SIZE",
];

#[command("setup:runtime")]
pub async fn setup_runtime(
    #[arg(long)] workspace: PathBuf,
    #[arg(long)] package_root: Option<PathBuf>,
    #[arg(long)] node: Option<PathBuf>,
    #[arg(long)] cli: Option<PathBuf>,
    console: &mut Console,
) -> laravel::Result<()> {
    let workspace = absolute(&workspace)?
        .canonicalize()
        .map_err(|error| laravel::Error::msg(format!("Invalid workspace: {error}")))?;
    let auditor = workspace.join(".auditor");
    let config = auditor.join("config.env");
    let auditor_metadata = fs::symlink_metadata(&auditor);
    if !matches!(auditor_metadata, Ok(ref metadata) if metadata.is_dir() && !metadata.file_type().is_symlink())
    {
        return Err(laravel::Error::msg(format!(
            "No regular installed .auditor payload at {}; install the package first",
            auditor.display()
        )));
    }

    let _lock = SetupLock::acquire(auditor.join(".setup.lock"))?;
    let mut env = load_shell_environment(&config)?;
    let workspace_template = auditor.join("config.env.example");
    let package_template = package_root
        .map(|root| root.join("package/.auditor/config.env.example"))
        .filter(|path| path.is_file());
    let template = package_template.as_deref().unwrap_or(&workspace_template);
    let template_env = load_shell_environment(template)?;
    for key in SOURCE_CONFIG_KEYS {
        if env.get(*key).is_none_or(String::is_empty) {
            if let Some(value) = template_env.get(*key).filter(|value| !value.is_empty()) {
                env.insert((*key).to_owned(), value.clone());
            }
        }
    }
    let mcp_url = configured_value(&env, "AUDITOR_IMMUNEFI_MCP_URL")?;
    let mcp_commit = configured_value(&env, "AUDITOR_IMMUNEFI_MCP_COMMIT")?;
    let knowledge_url = configured_value(&env, "AUDITOR_KNOWLEDGE_SOURCE_URL")?;
    let knowledge_branch = configured_value(&env, "AUDITOR_KNOWLEDGE_BRANCH")?;
    if !is_full_commit_hash(&mcp_commit) {
        return Err(laravel::Error::msg(
            "AUDITOR_IMMUNEFI_MCP_COMMIT must be a full 40-character Git commit hash.",
        ));
    }
    env.entry("AUDIT_HOME".to_owned())
        .or_insert_with(|| workspace.to_string_lossy().into_owned());
    if env.get("AUDIT_HOME").is_none_or(String::is_empty) {
        env.insert(
            "AUDIT_HOME".to_owned(),
            workspace.to_string_lossy().into_owned(),
        );
    }
    let audit_home = PathBuf::from(env["AUDIT_HOME"].clone());

    let python_name = env
        .get("PYTHON")
        .filter(|value| !value.is_empty())
        .cloned()
        .unwrap_or_else(|| "python3.11".to_owned());
    let python = resolve_executable(&python_name, &env).ok_or_else(|| {
        laravel::Error::msg("Python 3.11 is required. Set PYTHON to its executable path.")
    })?;
    let uv = resolve_executable("uv", &env).ok_or_else(|| {
        laravel::Error::msg("uv is required to provision the pinned Python environments")
    })?;
    let git = resolve_executable("git", &env).ok_or_else(|| {
        laravel::Error::msg("git is required to fetch the pinned MCP source and Knowledge corpus")
    })?;
    git_output(
        &git,
        &["check-ref-format", "--branch", &knowledge_branch],
        &env,
    )?;
    let configured_codex = env
        .get("AUDITOR_CODEX_BIN")
        .filter(|value| !value.is_empty())
        .cloned()
        .unwrap_or_else(|| "codex".to_owned());
    let codex = resolve_executable(&configured_codex, &env).ok_or_else(|| {
        laravel::Error::msg(format!(
            "Codex CLI is required. Configure AUDITOR_CODEX_BIN with its executable path (configured: {configured_codex})."
        ))
    })?;

    env.insert(
        "AUDIT_HOME".to_owned(),
        audit_home.to_string_lossy().into_owned(),
    );
    let data_root = configured_path(&env, "AUDITOR_DATA_ROOT", audit_home.join("runtime"));
    let cache_root = configured_path(&env, "AUDITOR_CACHE_ROOT", audit_home.join("cache"));
    let mcp_dir = data_root.join("sources/immunefi-mcp-server");
    let corpus = data_root.join("knowledge/protocol-vulnerabilities-index");
    for directory in [
        audit_home.join("state"),
        audit_home.join("protocols"),
        data_root.join("sources"),
        data_root.join("knowledge"),
        data_root.join("venvs"),
        cache_root.clone(),
    ] {
        fs::create_dir_all(directory).map_err(laravel::Error::from)?;
    }

    let mcp_dir_exists = regular_directory_exists(&mcp_dir, "Immunefi MCP source")?;
    let mcp_git = mcp_dir.join(".git");
    let mcp_git_exists = if mcp_dir_exists {
        regular_directory_exists(&mcp_git, "Immunefi MCP .git")?
    } else {
        false
    };
    if !mcp_git_exists {
        if mcp_dir_exists
            && fs::read_dir(&mcp_dir)
                .map_err(laravel::Error::from)?
                .next()
                .is_some()
        {
            return Err(laravel::Error::msg(format!(
                "Immunefy MCP source path contains data but is not a Git checkout; preserving it: {}",
                mcp_dir.display()
            )));
        }
        run_inherited(
            &git,
            &[
                "clone".into(),
                mcp_url.clone().into(),
                mcp_dir.as_os_str().into(),
            ],
            &env,
        )?;
        run_inherited(
            &git,
            &[
                "-C".into(),
                mcp_dir.as_os_str().into(),
                "checkout".into(),
                "--detach".into(),
                mcp_commit.as_str().into(),
            ],
            &env,
        )?;
    } else {
        let origin = git_output(
            &git,
            &[
                "-C",
                mcp_dir.to_str().unwrap_or_default(),
                "remote",
                "get-url",
                "origin",
            ],
            &env,
        )?;
        if origin.trim() != mcp_url {
            return Err(laravel::Error::msg(format!(
                "Existing MCP source has an unexpected origin: {}",
                mcp_dir.display()
            )));
        }
        let changes = git_output(
            &git,
            &[
                "-C",
                mcp_dir.to_str().unwrap_or_default(),
                "status",
                "--porcelain",
                "--untracked-files=normal",
            ],
            &env,
        )?;
        if !changes.trim().is_empty() {
            return Err(laravel::Error::msg(format!(
                "Existing MCP source has local changes; refusing to modify it: {}",
                mcp_dir.display()
            )));
        }
    }
    let head = git_output(
        &git,
        &[
            "-C",
            mcp_dir.to_str().unwrap_or_default(),
            "rev-parse",
            "HEAD",
        ],
        &env,
    )?;
    if head.trim() != mcp_commit {
        let pinned_commit_available = git_output(
            &git,
            &[
                "-C",
                mcp_dir.to_str().unwrap_or_default(),
                "cat-file",
                "-e",
                &format!("{mcp_commit}^{{commit}}"),
            ],
            &env,
        )
        .is_ok();
        if !pinned_commit_available {
            run_inherited(
                &git,
                &[
                    "-C".into(),
                    mcp_dir.as_os_str().into(),
                    "fetch".into(),
                    "--filter=blob:none".into(),
                    "origin".into(),
                    mcp_commit.as_str().into(),
                ],
                &env,
            )?;
        }
        run_inherited(
            &git,
            &[
                "-C".into(),
                mcp_dir.as_os_str().into(),
                "checkout".into(),
                "--detach".into(),
                mcp_commit.as_str().into(),
            ],
            &env,
        )?;
    }
    let head = git_output(
        &git,
        &[
            "-C",
            mcp_dir.to_str().unwrap_or_default(),
            "rev-parse",
            "HEAD",
        ],
        &env,
    )?;
    if head.trim() != mcp_commit {
        return Err(laravel::Error::msg(format!(
            "Immunefi MCP source is not at pinned revision {mcp_commit}."
        )));
    }
    let corpus_exists = regular_directory_exists(&corpus, "Knowledge corpus")?;
    let corpus_git = corpus.join(".git");
    let corpus_git_exists = if corpus_exists {
        regular_directory_exists(&corpus_git, "Knowledge corpus .git")?
    } else {
        false
    };
    if !corpus_git_exists {
        if corpus_exists
            && fs::read_dir(&corpus)
                .map_err(laravel::Error::from)?
                .next()
                .is_some()
        {
            return Err(laravel::Error::msg(format!(
                "Knowledge corpus path contains data but is not a Git checkout; preserving it: {}",
                corpus.display()
            )));
        }
        run_inherited(
            &git,
            &[
                "clone".into(),
                "--branch".into(),
                knowledge_branch.clone().into(),
                "--single-branch".into(),
                knowledge_url.clone().into(),
                corpus.as_os_str().into(),
            ],
            &env,
        )?;
    }

    let mcp_venv = data_root.join("venvs/immunefi-mcp");
    let audit_venv = data_root.join("venvs/audit-tools");
    for venv in [&mcp_venv, &audit_venv] {
        ensure_virtual_environment(&uv, venv, &python, &env)?;
    }
    for (venv, lockfile) in [
        (
            &mcp_venv,
            auditor.join("dependencies/immunefi-mcp-requirements.lock"),
        ),
        (
            &audit_venv,
            auditor.join("dependencies/audit-requirements.lock"),
        ),
    ] {
        let python_path = venv.join("bin/python");
        run_inherited(
            &uv,
            &[
                "pip".into(),
                "sync".into(),
                "--python".into(),
                python_path.into_os_string(),
                lockfile.into_os_string(),
            ],
            &env,
        )?;
    }

    let defaults = [
        (
            "AUDITOR_DATA_ROOT",
            data_root.to_string_lossy().into_owned(),
        ),
        ("AUDIT_HOME", audit_home.to_string_lossy().into_owned()),
        (
            "AUDITOR_CACHE_ROOT",
            cache_root.to_string_lossy().into_owned(),
        ),
        ("AUDITOR_CODEX_BIN", codex.to_string_lossy().into_owned()),
        (
            "AUDITOR_WORKFLOW_NODE",
            node.or_else(|| env.get("AUDITOR_WORKFLOW_NODE").map(PathBuf::from))
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
        ),
        (
            "AUDITOR_WORKFLOW_CLI",
            cli.or_else(|| env.get("AUDITOR_WORKFLOW_CLI").map(PathBuf::from))
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
        ),
        (
            "AUDITOR_AUDIT_TOOLS_BIN",
            audit_venv.join("bin").to_string_lossy().into_owned(),
        ),
        (
            "AUDITOR_KNOWLEDGE_CORPUS",
            corpus.to_string_lossy().into_owned(),
        ),
        (
            "AUDITOR_KNOWLEDGE_INDEX_DB",
            cache_root
                .join("index.sqlite3")
                .to_string_lossy()
                .into_owned(),
        ),
        (
            "FASTEMBED_CACHE_DIR",
            cache_root.join("fastembed").to_string_lossy().into_owned(),
        ),
        (
            "AUDITOR_IMMUNEFI_MCP_DIR",
            mcp_dir.to_string_lossy().into_owned(),
        ),
        (
            "AUDITOR_IMMUNEFI_MCP_PYTHON",
            mcp_venv.join("bin/python").to_string_lossy().into_owned(),
        ),
        ("AUDITOR_IMMUNEFI_MCP_URL", mcp_url),
        ("AUDITOR_IMMUNEFI_MCP_COMMIT", mcp_commit),
        ("AUDITOR_KNOWLEDGE_SOURCE_URL", knowledge_url),
        ("AUDITOR_KNOWLEDGE_BRANCH", knowledge_branch),
        (
            "AUDITOR_KNOWLEDGE_THREADS",
            env.get("AUDITOR_KNOWLEDGE_THREADS")
                .cloned()
                .unwrap_or_else(|| "auto".to_owned()),
        ),
        (
            "AUDITOR_KNOWLEDGE_BATCH_SIZE",
            env.get("AUDITOR_KNOWLEDGE_BATCH_SIZE")
                .cloned()
                .unwrap_or_else(|| "auto".to_owned()),
        ),
        (
            "AUDITOR_KNOWLEDGE_MIN_MEMORY_GIB",
            env.get("AUDITOR_KNOWLEDGE_MIN_MEMORY_GIB")
                .cloned()
                .unwrap_or_else(|| "2".to_owned()),
        ),
        (
            "AUDITOR_KNOWLEDGE_MEMORY_PER_THREAD_GIB",
            env.get("AUDITOR_KNOWLEDGE_MEMORY_PER_THREAD_GIB")
                .cloned()
                .unwrap_or_else(|| "4".to_owned()),
        ),
        (
            "AUDITOR_KNOWLEDGE_MEMORY_PER_BATCH_MIB",
            env.get("AUDITOR_KNOWLEDGE_MEMORY_PER_BATCH_MIB")
                .cloned()
                .unwrap_or_else(|| "256".to_owned()),
        ),
        (
            "AUDITOR_KNOWLEDGE_MIN_BATCH_SIZE",
            env.get("AUDITOR_KNOWLEDGE_MIN_BATCH_SIZE")
                .cloned()
                .unwrap_or_else(|| "8".to_owned()),
        ),
        (
            "AUDITOR_KNOWLEDGE_MAX_BATCH_SIZE",
            env.get("AUDITOR_KNOWLEDGE_MAX_BATCH_SIZE")
                .cloned()
                .unwrap_or_else(|| "128".to_owned()),
        ),
    ];
    write_config_defaults(&config, template, &defaults)?;

    let configured_env = load_shell_environment(&config)?;
    let sync_result = match crate::workflows::knowledge::sync_knowledge(&configured_env, None).await
    {
        Ok(result) => result,
        Err(error)
            if error
                .to_string()
                .starts_with(crate::knowledge::INDEX_MEMORY_DEFERRED_PREFIX) =>
        {
            let message = error.to_string();
            console.warn(message.clone());
            format!(
                "Knowledge RAG index is pending. Runtime setup completed; rerun `bbWorkflow knowledge:sync` when memory is available.\n{message}"
            )
        }
        Err(error) => return Err(error),
    };
    console.success(format!(
        "Runtime dependencies installed under {}",
        data_root.display()
    ));
    console.line(sync_result);
    console
        .line("Next: run immunefy-workflow register to register MCP servers, skills, and agents.");
    Ok(())
}

fn absolute(path: &Path) -> laravel::Result<PathBuf> {
    if path.is_absolute() {
        Ok(path.to_owned())
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .map_err(laravel::Error::from)
    }
}

fn configured_value(environment: &BTreeMap<String, String>, key: &str) -> laravel::Result<String> {
    environment
        .get(key)
        .filter(|value| !value.trim().is_empty())
        .cloned()
        .ok_or_else(|| laravel::Error::msg(format!("Missing required setting {key}.")))
}

fn is_full_commit_hash(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn configured_path(env: &BTreeMap<String, String>, key: &str, fallback: PathBuf) -> PathBuf {
    env.get(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or(fallback)
}

fn regular_directory_exists(path: &Path, label: &str) -> laravel::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            Err(laravel::Error::msg(format!(
                "{label} path must be a regular directory: {}",
                path.display()
            )))
        }
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(laravel::Error::from(error)),
    }
}

pub(crate) fn load_shell_environment(config: &Path) -> laravel::Result<BTreeMap<String, String>> {
    match fs::symlink_metadata(config) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(laravel::Error::msg(format!(
                "Runtime config must be a regular file: {}",
                config.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(std::env::vars().collect());
        }
        Err(error) => return Err(laravel::Error::from(error)),
    }
    let output = Command::new("bash")
        .args(["-c", "set -a; source \"$1\" && env -0", "immunefy-config"])
        .arg(config)
        .output()
        .map_err(|error| {
            laravel::Error::msg(format!("Could not read runtime configuration: {error}"))
        })?;
    if !output.status.success() {
        return Err(laravel::Error::msg(format!(
            "Could not load runtime configuration at {}: {}",
            config.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let mut env = BTreeMap::new();
    for entry in output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        if let Some(separator) = entry.iter().position(|byte| *byte == b'=') {
            let key = String::from_utf8_lossy(&entry[..separator]).into_owned();
            let value = String::from_utf8_lossy(&entry[separator + 1..]).into_owned();
            env.insert(key, value);
        }
    }
    Ok(env)
}

fn resolve_executable(name: &str, env: &BTreeMap<String, String>) -> Option<PathBuf> {
    let candidate = Path::new(name);
    if candidate.components().count() > 1 {
        return is_executable(candidate).then(|| candidate.to_owned());
    }
    let path = env.get("PATH").cloned().unwrap_or_default();
    std::env::split_paths(&path)
        .map(|directory| directory.join(name))
        .find(|path| is_executable(path))
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn ensure_virtual_environment(
    uv: &Path,
    venv: &Path,
    python: &Path,
    env: &BTreeMap<String, String>,
) -> laravel::Result<()> {
    let rebuild = match fs::symlink_metadata(venv) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(laravel::Error::msg(format!(
                "Python environment path is not a regular directory; preserving it: {}",
                venv.display()
            )));
        }
        Ok(_) => {
            let existing_python = venv.join("bin/python");
            if is_executable(&existing_python)
                && Command::new(&existing_python)
                    .arg("--version")
                    .envs(env)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success())
            {
                return Ok(());
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(laravel::Error::from(error)),
    };

    let mut args = vec![
        "venv".into(),
        venv.as_os_str().into(),
        "--python".into(),
        python.as_os_str().into(),
    ];
    if rebuild {
        args.push("--clear".into());
    }
    run_inherited(uv, &args, env)
}

fn run_inherited(
    program: &Path,
    args: &[std::ffi::OsString],
    env: &BTreeMap<String, String>,
) -> laravel::Result<()> {
    let mut command = Command::new(program);
    command
        .args(args)
        .envs(env)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let status = command.status().map_err(|error| {
        laravel::Error::msg(format!("Could not start {}: {error}", program.display()))
    })?;
    if !status.success() {
        return Err(laravel::Error::msg(format!(
            "{} exited with status {}",
            program.display(),
            status.code().unwrap_or(1)
        )));
    }
    Ok(())
}

fn git_output(
    program: &Path,
    args: &[&str],
    env: &BTreeMap<String, String>,
) -> laravel::Result<String> {
    let output: Output = Command::new(program)
        .args(args)
        .envs(env)
        .output()
        .map_err(|error| laravel::Error::msg(format!("Could not start git: {error}")))?;
    if !output.status.success() {
        return Err(laravel::Error::msg(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    String::from_utf8(output.stdout)
        .map_err(|error| laravel::Error::msg(format!("git returned non-UTF-8 output: {error}")))
}

fn write_config_defaults(
    config: &Path,
    example: &Path,
    defaults: &[(&str, String)],
) -> laravel::Result<()> {
    match fs::symlink_metadata(config) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(laravel::Error::msg(format!(
                "Runtime config must be a regular file: {}",
                config.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(laravel::Error::from(error)),
    }
    let mut contents = if config.is_file() {
        fs::read(config).map_err(laravel::Error::from)?
    } else {
        fs::read(example).map_err(|error| {
            laravel::Error::msg(format!("Runtime config template is unavailable: {error}"))
        })?
    };
    let existing = load_file_config(config)?;
    let mut additions = Vec::new();
    for (key, value) in defaults {
        if existing.get(*key).is_none_or(String::is_empty) {
            additions.extend(shell_assignment(key, value)?);
        }
    }
    if !additions.is_empty() {
        if !contents.is_empty() && contents.last() != Some(&b'\n') {
            contents.push(b'\n');
        }
        contents.extend(additions);
    } else {
        return Ok(());
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(laravel::Error::from)?
        .as_nanos();
    let temporary = config.with_extension(format!("env.tmp-{}-{nonce}", std::process::id()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(laravel::Error::from)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))
            .map_err(laravel::Error::from)?;
    }
    file.write_all(&contents).map_err(laravel::Error::from)?;
    file.sync_all().map_err(laravel::Error::from)?;
    fs::rename(&temporary, config).map_err(laravel::Error::from)
}

fn load_file_config(config: &Path) -> laravel::Result<BTreeMap<String, String>> {
    match fs::symlink_metadata(config) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(laravel::Error::msg(format!(
                "Runtime config must be a regular file: {}",
                config.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(BTreeMap::new());
        }
        Err(error) => return Err(laravel::Error::from(error)),
    }
    let output = Command::new("bash")
        .args([
            "-c",
            "unset AUDIT_HOME AUDITOR_DATA_ROOT AUDITOR_CACHE_ROOT AUDITOR_CODEX_BIN AUDITOR_AUDIT_TOOLS_BIN AUDITOR_KNOWLEDGE_CORPUS AUDITOR_KNOWLEDGE_INDEX_DB FASTEMBED_CACHE_DIR AUDITOR_IMMUNEFI_MCP_DIR AUDITOR_IMMUNEFI_MCP_PYTHON; set -a; source \"$1\" && env -0",
            "immunefy-config",
        ])
        .arg(config)
        .output()
        .map_err(|error| {
            laravel::Error::msg(format!("Could not read runtime config file: {error}"))
        })?;
    if !output.status.success() {
        return Err(laravel::Error::msg(format!(
            "Could not load runtime config at {}: {}",
            config.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let mut env = BTreeMap::new();
    for entry in output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        if let Some(separator) = entry.iter().position(|byte| *byte == b'=') {
            env.insert(
                String::from_utf8_lossy(&entry[..separator]).into_owned(),
                String::from_utf8_lossy(&entry[separator + 1..]).into_owned(),
            );
        }
    }
    Ok(env)
}

fn shell_assignment(key: &str, value: &str) -> laravel::Result<Vec<u8>> {
    let output = Command::new("bash")
        .args([
            "-c",
            "printf '%s=%q\\n' \"$1\" \"$2\"",
            "immunefy-quote",
            key,
            value,
        ])
        .output()
        .map_err(|error| {
            laravel::Error::msg(format!("Could not quote runtime configuration: {error}"))
        })?;
    if !output.status.success() {
        return Err(laravel::Error::msg(
            "Could not encode runtime configuration value",
        ));
    }
    Ok(output.stdout)
}

pub(crate) struct SetupLock(File);

impl SetupLock {
    pub(crate) fn acquire(path: PathBuf) -> laravel::Result<Self> {
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(&path).map_err(|error| {
            laravel::Error::msg(format!(
                "Could not open Immunefy lock {} without following symlinks: {error}",
                path.display()
            ))
        })?;
        let metadata = file.metadata().map_err(laravel::Error::from)?;
        if !metadata.is_file() {
            return Err(laravel::Error::msg(format!(
                "Immunefy lock path is not a regular file: {}",
                path.display()
            )));
        }
        #[cfg(unix)]
        {
            let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if result != 0 {
                return Err(laravel::Error::msg(format!(
                    "Another process holds the Immunefy lock at {}",
                    path.display()
                )));
            }
        }
        #[cfg(not(unix))]
        {
            let _ = path;
        }
        Ok(Self(file))
    }
}

#[derive(Debug)]
pub(crate) struct RuntimeConfigLock(File);

impl RuntimeConfigLock {
    fn open(path: &Path) -> laravel::Result<File> {
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(path).map_err(|error| {
            laravel::Error::msg(format!(
                "Could not open workflow configuration lock {} without following symlinks: {error}",
                path.display()
            ))
        })?;
        let metadata = file.metadata().map_err(laravel::Error::from)?;
        if !metadata.is_file() {
            return Err(laravel::Error::msg(format!(
                "Workflow configuration lock path is not a regular file: {}",
                path.display()
            )));
        }
        Ok(file)
    }

    pub(crate) fn shared(path: &Path) -> laravel::Result<Self> {
        let file = Self::open(path)?;
        #[cfg(unix)]
        {
            let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH) };
            if result != 0 {
                return Err(laravel::Error::msg(format!(
                    "Could not acquire shared workflow configuration lock at {}: {}",
                    path.display(),
                    std::io::Error::last_os_error()
                )));
            }
        }
        Ok(Self(file))
    }

    pub(crate) fn try_exclusive(path: &Path) -> laravel::Result<Self> {
        let file = Self::open(path)?;
        #[cfg(unix)]
        {
            let result =
                unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if result != 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() == Some(libc::EWOULDBLOCK) {
                    return Err(laravel::Error::msg(format!(
                        "A workflow is currently running and holds the shared configuration lock at {}; retry after it finishes",
                        path.display()
                    )));
                }
                return Err(laravel::Error::msg(format!(
                    "Could not acquire exclusive workflow configuration lock at {}: {error}",
                    path.display()
                )));
            }
        }
        Ok(Self(file))
    }
}

impl Drop for RuntimeConfigLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

pub(crate) fn runtime_config_read_lock(workspace: &str) -> laravel::Result<RuntimeConfigLock> {
    RuntimeConfigLock::shared(&Path::new(workspace).join(".auditor/.runtime-config.lock"))
}

impl Drop for SetupLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}
