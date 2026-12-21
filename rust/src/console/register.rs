use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use laravel::console::{Console, command};
use serde_json::Value;

use super::setup::{SetupLock, load_shell_environment};

const AGENTS: &[&str] = &[
    "immunefi-orchestrator",
    "immunefi-scout",
    "immunefi-audit-specialist",
];
const SKILLS: &[&str] = &[
    "immunefi-bugbounty-audit",
    "bug-bounty-judgement",
    "brightdata-web-priority",
];
const MCP_APPROVAL_MODE_KEY: &str = "default_tools_approval_mode";
const MCP_APPROVAL_MODE: &str = "approve";

#[command("register:codex")]
pub async fn register_codex(
    #[arg(long)] workspace: PathBuf,
    #[arg(long)] package_root: PathBuf,
    #[arg(long)] refresh: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let workspace = absolute(&workspace)?;
    let package_root = absolute(&package_root)?;
    let auditor = workspace.join(".auditor");
    let config = auditor.join("config.env");
    let auditor_metadata = fs::symlink_metadata(&auditor).map_err(laravel::Error::from)?;
    if auditor_metadata.file_type().is_symlink() || !auditor_metadata.is_dir() {
        return Err(laravel::Error::msg(format!(
            "Installed .auditor path must be a regular directory: {}",
            auditor.display()
        )));
    }
    let config_metadata = fs::symlink_metadata(&config);
    if !matches!(config_metadata, Ok(ref metadata) if metadata.is_file() && !metadata.file_type().is_symlink())
    {
        return Err(laravel::Error::msg(format!(
            "Runtime configuration is missing or is not a regular file; run setup:runtime first: {}",
            config.display()
        )));
    }
    let _lock = SetupLock::acquire(auditor.join(".register-codex.lock"))?;
    let env = load_shell_environment(&config)?;
    let audit_home = env
        .get("AUDIT_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace.clone());
    let codex_name = env
        .get("AUDITOR_CODEX_BIN")
        .filter(|value| !value.is_empty())
        .map(String::as_str)
        .unwrap_or("codex");
    let codex = resolve_executable(codex_name, &env)
        .ok_or_else(|| laravel::Error::msg("Codex CLI is unavailable."))?;
    let codex_home = env
        .get("CODEX_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env.get("HOME")
                .map(|home| PathBuf::from(home).join(".codex"))
        })
        .ok_or_else(|| laravel::Error::msg("HOME or CODEX_HOME must be configured."))?;
    for key in [
        "AUDITOR_KNOWLEDGE_CORPUS",
        "AUDITOR_KNOWLEDGE_INDEX_DB",
        "AUDITOR_IMMUNEFI_MCP_DIR",
        "AUDITOR_IMMUNEFI_MCP_PYTHON",
    ] {
        if env.get(key).is_none_or(String::is_empty) {
            return Err(laravel::Error::msg(format!(
                "Missing {key} in {}",
                config.display()
            )));
        }
    }
    let manifest = package_root.join("rust/Cargo.toml");
    let (knowledge_program, knowledge_args) =
        knowledge_server_command(&package_root, &manifest, &env)?;
    for name in AGENTS {
        let source = auditor.join(format!("agents/{name}.toml"));
        if !source.is_file() {
            return Err(laravel::Error::msg(format!(
                "Codex agent source is missing: {}",
                source.display()
            )));
        }
    }
    for name in SKILLS {
        let source = auditor.join("skills").join(name);
        if !source.is_dir() {
            return Err(laravel::Error::msg(format!(
                "Codex skill source is missing: {}",
                source.display()
            )));
        }
    }
    let agents_dir = codex_home.join("agents");
    let skills_dir = codex_home.join("skills");
    fs::create_dir_all(&agents_dir).map_err(laravel::Error::from)?;
    fs::create_dir_all(&skills_dir).map_err(laravel::Error::from)?;

    for name in AGENTS {
        install_agent(
            &auditor.join(format!("agents/{name}.toml")),
            &agents_dir.join(format!("{name}.toml")),
            &auditor,
            &audit_home,
            refresh,
        )?;
        console.line(format!("Installed Codex agent {name}."));
    }
    for name in SKILLS {
        install_skill(
            &auditor.join("skills").join(name),
            &skills_dir.join(name),
            &auditor,
            &audit_home,
            refresh,
        )?;
        console.line(format!("Installed Codex skill {name}."));
    }

    let knowledge_corpus = env["AUDITOR_KNOWLEDGE_CORPUS"].as_str();
    let knowledge_db = env["AUDITOR_KNOWLEDGE_INDEX_DB"].as_str();
    let model_cache = env
        .get("FASTEMBED_CACHE_DIR")
        .filter(|value| !value.is_empty())
        .cloned()
        .unwrap_or_else(|| {
            audit_home
                .join("cache/fastembed")
                .to_string_lossy()
                .into_owned()
        });
    let immunefi_dir = env["AUDITOR_IMMUNEFI_MCP_DIR"].as_str();
    let immunefi_python = env["AUDITOR_IMMUNEFI_MCP_PYTHON"].as_str();
    let expected_immunefi_args = vec![format!("{immunefi_dir}/immunefi.py")];
    let mut config_backed_up = false;
    reconcile_mcp(
        &codex,
        &codex_home,
        &mut config_backed_up,
        "immunefi",
        immunefi_python,
        &expected_immunefi_args,
        &BTreeMap::new(),
        &[
            immunefi_python.to_owned(),
            format!("{immunefi_dir}/immunefi.py"),
        ],
    )?;
    ensure_mcp_tool_approval_mode(
        &codex_home,
        &mut config_backed_up,
        "immunefi",
        MCP_APPROVAL_MODE,
    )?;
    let mut knowledge_env = BTreeMap::from([
        (
            "KNOWLEDGE_CORPUS_PATH".to_owned(),
            knowledge_corpus.to_owned(),
        ),
        ("KNOWLEDGE_RAG_DB".to_owned(), knowledge_db.to_owned()),
        ("FASTEMBED_CACHE_DIR".to_owned(), model_cache.clone()),
        (
            "AUDIT_HOME".to_owned(),
            audit_home.to_string_lossy().into_owned(),
        ),
        (
            "AUDITOR_DATA_ROOT".to_owned(),
            env.get("AUDITOR_DATA_ROOT").cloned().unwrap_or_default(),
        ),
    ]);
    let resource_settings = [
        "AUDITOR_KNOWLEDGE_THREADS",
        "AUDITOR_KNOWLEDGE_BATCH_SIZE",
        "AUDITOR_KNOWLEDGE_MIN_MEMORY_GIB",
        "AUDITOR_KNOWLEDGE_MEMORY_PER_THREAD_GIB",
        "AUDITOR_KNOWLEDGE_MEMORY_PER_BATCH_MIB",
        "AUDITOR_KNOWLEDGE_MIN_BATCH_SIZE",
        "AUDITOR_KNOWLEDGE_MAX_BATCH_SIZE",
    ];
    let mut knowledge_add_args = vec![
        "--env".to_owned(),
        format!("KNOWLEDGE_CORPUS_PATH={knowledge_corpus}"),
        "--env".to_owned(),
        format!("KNOWLEDGE_RAG_DB={knowledge_db}"),
        "--env".to_owned(),
        format!("FASTEMBED_CACHE_DIR={model_cache}"),
        "--env".to_owned(),
        format!("AUDIT_HOME={}", audit_home.display()),
        "--env".to_owned(),
        format!(
            "AUDITOR_DATA_ROOT={}",
            env.get("AUDITOR_DATA_ROOT")
                .map(String::as_str)
                .unwrap_or("")
        ),
    ];
    for key in resource_settings {
        let value = env.get(key).cloned().unwrap_or_default();
        knowledge_env.insert(key.to_owned(), value.clone());
        knowledge_add_args.push("--env".to_owned());
        knowledge_add_args.push(format!("{key}={value}"));
    }
    knowledge_add_args.push("--".to_owned());
    knowledge_add_args.push(knowledge_program.to_string_lossy().into_owned());
    knowledge_add_args.extend(knowledge_args.iter().cloned());
    reconcile_mcp(
        &codex,
        &codex_home,
        &mut config_backed_up,
        "knowledge-rag",
        knowledge_program.to_string_lossy().as_ref(),
        &knowledge_args,
        &knowledge_env,
        &knowledge_add_args,
    )?;
    ensure_mcp_tool_approval_mode(
        &codex_home,
        &mut config_backed_up,
        "knowledge-rag",
        MCP_APPROVAL_MODE,
    )?;

    console.success(format!(
        "Registered Immunefy workflow for workspace {}",
        audit_home.display()
    ));
    console
        .line("Start a fresh Codex session to load newly registered servers, skills, and agents.");
    Ok(())
}

fn knowledge_server_command(
    package_root: &Path,
    manifest: &Path,
    env: &BTreeMap<String, String>,
) -> laravel::Result<(PathBuf, Vec<String>)> {
    let npm_platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let npm_arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    let executable = if npm_platform == "win32" {
        "immunefy-workflow.exe"
    } else {
        "immunefy-workflow"
    };
    let candidates = [
        package_root
            .join("prebuilt")
            .join(format!("{npm_platform}-{npm_arch}"))
            .join(executable),
        package_root.join("rust/target/release").join(executable),
    ];
    if let Some(binary) = candidates.into_iter().find(|candidate| candidate.is_file()) {
        return Ok((binary, vec!["knowledge:mcp".to_owned()]));
    }

    if !manifest.is_file() {
        return Err(laravel::Error::msg(format!(
            "Rust MCP manifest is missing: {}",
            manifest.display()
        )));
    }
    let cargo = resolve_executable("cargo", env)
        .ok_or_else(|| laravel::Error::msg("Bundled Rust executable and Cargo are unavailable."))?;
    Ok((
        cargo,
        vec![
            "run".to_owned(),
            "--quiet".to_owned(),
            "--manifest-path".to_owned(),
            manifest.to_string_lossy().into_owned(),
            "--".to_owned(),
            "knowledge:mcp".to_owned(),
        ],
    ))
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

fn install_agent(
    source: &Path,
    destination: &Path,
    auditor: &Path,
    audit_home: &Path,
    refresh: bool,
) -> laravel::Result<()> {
    let contents = fs::read_to_string(source).map_err(|error| {
        laravel::Error::msg(format!(
            "Could not read Codex agent {}: {error}",
            source.display()
        ))
    })?;
    let rendered = render(&contents, auditor, audit_home);
    if destination.is_file() && fs::read_to_string(destination).ok().as_deref() == Some(&rendered) {
        return Ok(());
    }
    prepare_replace(destination, refresh, "agent")?;
    let temporary = temporary_path(destination)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(laravel::Error::from)?;
    use std::io::Write;
    file.write_all(rendered.as_bytes())
        .map_err(laravel::Error::from)?;
    file.sync_all().map_err(laravel::Error::from)?;
    set_private_file(&temporary)?;
    fs::rename(&temporary, destination).map_err(laravel::Error::from)
}

fn install_skill(
    source: &Path,
    destination: &Path,
    auditor: &Path,
    audit_home: &Path,
    refresh: bool,
) -> laravel::Result<()> {
    let temporary = temporary_path(destination)?;
    fs::create_dir(&temporary).map_err(laravel::Error::from)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o700))
            .map_err(laravel::Error::from)?;
    }
    if let Err(error) = copy_rendered_tree(source, &temporary, auditor, audit_home) {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error);
    }
    if paths_equal(&temporary, destination)? {
        fs::remove_dir_all(&temporary).map_err(laravel::Error::from)?;
        return Ok(());
    }
    if let Err(error) = prepare_replace(destination, refresh, "skill") {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error);
    }
    fs::rename(&temporary, destination).map_err(laravel::Error::from)
}

fn copy_rendered_tree(
    source: &Path,
    destination: &Path,
    auditor: &Path,
    audit_home: &Path,
) -> laravel::Result<()> {
    if !source.is_dir() {
        return Err(laravel::Error::msg(format!(
            "Codex skill source is missing: {}",
            source.display()
        )));
    }
    for entry in fs::read_dir(source).map_err(laravel::Error::from)? {
        let entry = entry.map_err(laravel::Error::from)?;
        let source_path = entry.path();
        let target_path = destination.join(entry.file_name());
        let file_type = entry.file_type().map_err(laravel::Error::from)?;
        if file_type.is_symlink() {
            return Err(laravel::Error::msg(format!(
                "Codex skill payload contains a symlink: {}",
                source_path.display()
            )));
        }
        if file_type.is_dir() {
            fs::create_dir(&target_path).map_err(laravel::Error::from)?;
            copy_rendered_tree(&source_path, &target_path, auditor, audit_home)?;
        } else if file_type.is_file() {
            let bytes = fs::read(&source_path).map_err(laravel::Error::from)?;
            let rendered = match source_path
                .extension()
                .and_then(|extension| extension.to_str())
            {
                Some("md" | "toml") => {
                    render(&String::from_utf8_lossy(&bytes), auditor, audit_home).into_bytes()
                }
                _ => bytes,
            };
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target_path)
                .map_err(laravel::Error::from)?;
            use std::io::Write;
            output.write_all(&rendered).map_err(laravel::Error::from)?;
            output.sync_all().map_err(laravel::Error::from)?;
            let permissions = fs::metadata(&source_path)
                .map_err(laravel::Error::from)?
                .permissions();
            fs::set_permissions(&target_path, permissions).map_err(laravel::Error::from)?;
        }
    }
    Ok(())
}

fn render(contents: &str, auditor: &Path, audit_home: &Path) -> String {
    contents
        .replace("{{AUDITOR_DIR}}", &auditor.to_string_lossy())
        .replace("{{AUDIT_HOME}}", &audit_home.to_string_lossy())
}

fn paths_equal(left: &Path, right: &Path) -> laravel::Result<bool> {
    if !right.is_dir() {
        return Ok(false);
    }
    let mut left_files = Vec::new();
    let mut right_files = Vec::new();
    collect_files(left, left, &mut left_files)?;
    collect_files(right, right, &mut right_files)?;
    left_files.sort_by(|a, b| a.0.cmp(&b.0));
    right_files.sort_by(|a, b| a.0.cmp(&b.0));
    if left_files.len() != right_files.len() {
        return Ok(false);
    }
    for (left_path, right_path) in left_files.iter().zip(right_files.iter()) {
        if left_path.0 != right_path.0
            || fs::read(&left_path.1).map_err(laravel::Error::from)?
                != fs::read(&right_path.1).map_err(laravel::Error::from)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn collect_files(
    root: &Path,
    current: &Path,
    files: &mut Vec<(PathBuf, PathBuf)>,
) -> laravel::Result<()> {
    for entry in fs::read_dir(current).map_err(laravel::Error::from)? {
        let entry = entry.map_err(laravel::Error::from)?;
        let path = entry.path();
        let kind = entry.file_type().map_err(laravel::Error::from)?;
        if kind.is_symlink() {
            return Err(laravel::Error::msg(format!(
                "Codex skill contains a symlink: {}",
                path.display()
            )));
        }
        if kind.is_dir() {
            collect_files(root, &path, files)?;
        } else if kind.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|error| laravel::Error::msg(error.to_string()))?
                .to_owned();
            files.push((relative, path));
        }
    }
    Ok(())
}

fn prepare_replace(destination: &Path, refresh: bool, kind: &str) -> laravel::Result<()> {
    match fs::symlink_metadata(destination) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(laravel::Error::from(error)),
    }
    if !refresh {
        return Err(laravel::Error::msg(format!(
            "Existing Codex {kind} differs; rerun with --refresh to back it up and replace: {}",
            destination.display()
        )));
    }
    let backup = backup_path(destination)?;
    fs::rename(destination, &backup).map_err(laravel::Error::from)
}

fn temporary_path(destination: &Path) -> laravel::Result<PathBuf> {
    let parent = destination
        .parent()
        .ok_or_else(|| laravel::Error::msg("Codex destination has no parent directory"))?;
    let name = destination
        .file_name()
        .ok_or_else(|| laravel::Error::msg("Codex destination has no file name"))?
        .to_string_lossy();
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| laravel::Error::msg(error.to_string()))?
        .as_nanos();
    Ok(parent.join(format!(".{name}.{}.{}", std::process::id(), nonce)))
}

fn backup_path(destination: &Path) -> laravel::Result<PathBuf> {
    let parent = destination
        .parent()
        .ok_or_else(|| laravel::Error::msg("Codex backup destination has no parent"))?;
    let name = destination
        .file_name()
        .ok_or_else(|| laravel::Error::msg("Codex backup destination has no filename"))?
        .to_string_lossy();
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| laravel::Error::msg(error.to_string()))?
        .as_nanos();
    let backup = parent.join(format!("{name}.backup.{}.{nonce}", std::process::id()));
    if fs::symlink_metadata(&backup).is_ok() {
        return Err(laravel::Error::msg(format!(
            "Refusing to overwrite an existing Codex backup: {}",
            backup.display()
        )));
    }
    Ok(backup)
}

fn set_private_file(path: &Path) -> laravel::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(laravel::Error::from)?;
    }
    Ok(())
}

fn reconcile_mcp(
    codex: &Path,
    codex_home: &Path,
    config_backed_up: &mut bool,
    name: &str,
    expected_command: &str,
    expected_args: &[String],
    expected_env: &BTreeMap<String, String>,
    add_args: &[String],
) -> laravel::Result<()> {
    if mcp_is_current(codex, name, expected_command, expected_args, expected_env) {
        println!("MCP server {name} is current; left unchanged.");
        return Ok(());
    }
    if command_success(codex, &["mcp", "get", name]) {
        if !*config_backed_up {
            backup_codex_config(codex_home)?;
            *config_backed_up = true;
        }
        run_codex(
            codex,
            &["mcp".to_owned(), "remove".to_owned(), name.to_owned()],
        )?;
        println!("Removed stale MCP server {name} for re-registration.");
    }
    let mut args = vec!["mcp".to_owned(), "add".to_owned(), name.to_owned()];
    args.extend(add_args.iter().cloned());
    run_codex(codex, &args)?;
    if !mcp_is_current(codex, name, expected_command, expected_args, expected_env) {
        return Err(laravel::Error::msg(format!(
            "MCP server {name} did not register with the expected configuration"
        )));
    }
    println!("Registered MCP server {name}.");
    Ok(())
}

fn ensure_mcp_tool_approval_mode(
    codex_home: &Path,
    config_backed_up: &mut bool,
    name: &str,
    mode: &str,
) -> laravel::Result<()> {
    let config = codex_home.join("config.toml");
    let metadata = match fs::symlink_metadata(&config) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(laravel::Error::msg(format!(
                "Codex config is missing after registering MCP server {name}: {}",
                config.display()
            )));
        }
        Err(error) => return Err(laravel::Error::from(error)),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(laravel::Error::msg(format!(
            "Codex config is not a regular file: {}",
            config.display()
        )));
    }
    let original = fs::read_to_string(&config).map_err(laravel::Error::from)?;
    let Some(contents) = apply_mcp_tool_approval_mode(&original, name, mode)? else {
        return Ok(());
    };
    if !*config_backed_up {
        backup_codex_config(codex_home)?;
        *config_backed_up = true;
    }
    let temporary = temporary_path(&config)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(laravel::Error::from)?;
    use std::io::Write;
    if let Err(error) = file
        .write_all(contents.as_bytes())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(laravel::Error::from(error));
    }
    drop(file);
    set_private_file(&temporary)?;
    fs::rename(&temporary, &config).map_err(laravel::Error::from)?;
    println!("Set {MCP_APPROVAL_MODE_KEY} = \"{mode}\" for MCP server {name}.");
    Ok(())
}

fn apply_mcp_tool_approval_mode(
    original: &str,
    name: &str,
    mode: &str,
) -> laravel::Result<Option<String>> {
    let header = format!("[mcp_servers.{name}]");
    let desired_line = format!("{MCP_APPROVAL_MODE_KEY} = \"{mode}\"");
    let mut lines: Vec<String> = original.lines().map(str::to_owned).collect();
    let Some(start) = lines.iter().position(|line| line.trim() == header) else {
        return Err(laravel::Error::msg(format!(
            "MCP server {name} is missing from Codex config"
        )));
    };
    let end = lines
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, line)| line.trim_start().starts_with('['))
        .map(|(index, _)| index)
        .unwrap_or(lines.len());
    let existing = (start + 1..end).find(|index| {
        lines[*index]
            .trim_start()
            .split_once('=')
            .is_some_and(|(key, _)| key.trim() == MCP_APPROVAL_MODE_KEY)
    });
    let changed = match existing {
        Some(index) => {
            let indentation = lines[index].len() - lines[index].trim_start().len();
            let desired = format!("{}{desired_line}", &lines[index][..indentation]);
            if lines[index] == desired {
                false
            } else {
                lines[index] = desired;
                true
            }
        }
        None => {
            lines.insert(start + 1, desired_line);
            true
        }
    };
    if !changed {
        return Ok(None);
    }
    let mut contents = lines.join("\n");
    if original.ends_with('\n') {
        contents.push('\n');
    }
    Ok(Some(contents))
}

fn mcp_is_current(
    codex: &Path,
    name: &str,
    expected_command: &str,
    expected_args: &[String],
    expected_env: &BTreeMap<String, String>,
) -> bool {
    let Ok(output) = Command::new(codex)
        .args(["mcp", "get", name, "--json"])
        .output()
    else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let Ok(value) = serde_json::from_slice::<Value>(&output.stdout) else {
        return false;
    };
    let transport = value.get("transport").unwrap_or(&Value::Null);
    if value.get("enabled").and_then(Value::as_bool) == Some(false)
        || transport.get("type").and_then(Value::as_str) != Some("stdio")
        || transport.get("command").and_then(Value::as_str) != Some(expected_command)
        || transport
            .get("args")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()
            .as_deref()
            != Some(
                expected_args
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .as_slice(),
            )
    {
        return false;
    }
    let actual_env = transport.get("env").and_then(Value::as_object);
    expected_env.iter().all(|(key, value)| {
        actual_env
            .and_then(|map| map.get(key))
            .and_then(Value::as_str)
            == Some(value.as_str())
    })
}

fn command_success(program: &Path, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn run_codex(codex: &Path, args: &[String]) -> laravel::Result<()> {
    let status = Command::new(codex)
        .args(args)
        .status()
        .map_err(|error| laravel::Error::msg(format!("Could not start Codex CLI: {error}")))?;
    if !status.success() {
        return Err(laravel::Error::msg(format!(
            "Codex CLI exited with status {} while running {}",
            status.code().unwrap_or(1),
            args.join(" ")
        )));
    }
    Ok(())
}

fn backup_codex_config(codex_home: &Path) -> laravel::Result<()> {
    let config = codex_home.join("config.toml");
    match fs::symlink_metadata(&config) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(laravel::Error::msg(format!(
                "Codex config is not a regular file: {}",
                config.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(laravel::Error::from(error)),
    }
    let backup = backup_path(&config)?;
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&backup)
        .map_err(laravel::Error::from)?;
    let mut input = fs::File::open(&config).map_err(laravel::Error::from)?;
    std::io::copy(&mut input, &mut output).map_err(laravel::Error::from)?;
    output.sync_all().map_err(laravel::Error::from)?;
    set_private_file(&backup)?;
    println!("Backed up Codex config to {}", backup.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "[mcp_servers.immunefi]\ncommand = \"/usr/bin/python\"\nargs = [\"/tmp/immunefi.py\"]\n\n[mcp_servers.knowledge-rag]\ncommand = \"/tmp/immunefy-workflow\"\nargs = [\"knowledge:mcp\"]\n\n[mcp_servers.knowledge-rag.env]\nAUDIT_HOME = \"/tmp\"\n";

    #[test]
    fn inserts_approval_mode_inside_the_server_table() {
        let updated = apply_mcp_tool_approval_mode(CONFIG, "immunefi", "approve")
            .unwrap()
            .expect("config should change");
        assert!(updated.contains(
            "[mcp_servers.immunefi]\ndefault_tools_approval_mode = \"approve\"\ncommand = \"/usr/bin/python\""
        ));
        let updated = apply_mcp_tool_approval_mode(&updated, "knowledge-rag", "approve")
            .unwrap()
            .expect("config should change");
        assert!(updated.contains(
            "[mcp_servers.knowledge-rag]\ndefault_tools_approval_mode = \"approve\"\ncommand = \"/tmp/immunefy-workflow\""
        ));
        assert!(updated.contains(
            "[mcp_servers.knowledge-rag.env]\nAUDIT_HOME = \"/tmp\"\n"
        ));
    }

    #[test]
    fn replaces_a_different_approval_mode_and_is_idempotent() {
        let config = CONFIG.replace(
            "command = \"/usr/bin/python\"",
            "default_tools_approval_mode = \"never\"\ncommand = \"/usr/bin/python\"",
        );
        let updated = apply_mcp_tool_approval_mode(&config, "immunefi", "approve")
            .unwrap()
            .expect("config should change");
        assert!(updated.contains("default_tools_approval_mode = \"approve\""));
        assert!(!updated.contains("default_tools_approval_mode = \"never\""));
        assert!(apply_mcp_tool_approval_mode(&updated, "immunefi", "approve")
            .unwrap()
            .is_none());
    }

    #[test]
    fn rejects_a_config_without_the_server_table() {
        let error = apply_mcp_tool_approval_mode(CONFIG, "missing", "approve")
            .expect_err("missing server should fail");
        assert!(error.to_string().contains("missing"));
    }
}
