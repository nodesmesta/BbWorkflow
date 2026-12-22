use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use laravel::console::{Console, command};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::mcp_probe;
use super::setup::{RuntimeConfigLock, SetupLock, load_shell_environment};
use crate::mcp_config::{
    ENV_IMMUNEFI_SERVER, ENV_KNOWLEDGE_MANAGED, ENV_KNOWLEDGE_SERVER, ENV_WEB_SERVER, McpServers,
};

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
const MCP_REQUIRED_KEY: &str = "required";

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
    let journal_path = auditor.join(".register-transaction.json");
    match fs::symlink_metadata(&journal_path) {
        Ok(_) => {
            let _recovery_lock =
                RuntimeConfigLock::try_exclusive(&auditor.join(".runtime-config.lock"))?;
            recover_register_transaction(&journal_path)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(laravel::Error::from(error)),
    }
    let config_original = fs::read_to_string(&config).map_err(laravel::Error::from)?;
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
    let codex_config = codex_home.join("config.toml");
    let codex_config_metadata = match fs::symlink_metadata(&codex_config) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(laravel::Error::msg(format!(
                "Codex config is missing: {}",
                codex_config.display()
            )));
        }
        Err(error) => return Err(laravel::Error::from(error)),
    };
    if codex_config_metadata.file_type().is_symlink() || !codex_config_metadata.is_file() {
        return Err(laravel::Error::msg(format!(
            "Codex config is not a regular file: {}",
            codex_config.display()
        )));
    }
    let codex_config_original =
        fs::read_to_string(&codex_config).map_err(laravel::Error::from)?;
    let manifest = package_root.join("rust/Cargo.toml");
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

    let probed = mcp_probe::probe_configured_servers(&codex, &codex_home, Some(&env)).await?;
    for env_var in [ENV_WEB_SERVER, ENV_IMMUNEFI_SERVER, ENV_KNOWLEDGE_SERVER] {
        probed.ensure_unambiguous(env_var)?;
    }

    let immunefi_plan = if probed.missing(ENV_IMMUNEFI_SERVER) {
        let immunefi_dir = required_env(&env, "AUDITOR_IMMUNEFI_MCP_DIR", &config)?;
        let immunefi_python = required_env(&env, "AUDITOR_IMMUNEFI_MCP_PYTHON", &config)?;
        let script = format!("{immunefi_dir}/immunefi.py");
        Some(BundledServerPlan {
            name: "immunefi",
            command: immunefi_python.to_owned(),
            args: vec![script.clone()],
            env: BTreeMap::new(),
            add_args: vec![immunefi_python.to_owned(), script],
        })
    } else {
        if let Some(provider) = probed.provider(ENV_IMMUNEFI_SERVER) {
            println!(
                "Immunefi capability is already provided by MCP server {provider}; skipping bundled server registration."
            );
        }
        None
    };
    let knowledge_plan = if probed.missing(ENV_KNOWLEDGE_SERVER) {
        let knowledge_corpus = required_env(&env, "AUDITOR_KNOWLEDGE_CORPUS", &config)?;
        let knowledge_db = required_env(&env, "AUDITOR_KNOWLEDGE_INDEX_DB", &config)?;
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
        let (knowledge_program, knowledge_args) =
            knowledge_server_command(&package_root, &manifest, &env)?;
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
        Some(BundledServerPlan {
            name: "knowledge-rag",
            command: knowledge_program.to_string_lossy().into_owned(),
            args: knowledge_args,
            env: knowledge_env,
            add_args: knowledge_add_args,
        })
    } else {
        if let Some(provider) = probed.provider(ENV_KNOWLEDGE_SERVER) {
            println!(
                "Knowledge capability is already provided by MCP server {provider}; skipping bundled server registration."
            );
        }
        None
    };

    let web_provider = probed.provider(ENV_WEB_SERVER);
    if web_provider.is_none() {
        let _ = probed.resolve()?;
        return Err(laravel::Error::msg(
            "No enabled Codex MCP server provides the required web/browser capability",
        ));
    }
    let resolved_servers = McpServers {
        web: web_provider.expect("checked web provider"),
        immunefi: if immunefi_plan.is_some() {
            "immunefi".to_owned()
        } else {
            probed
                .provider(ENV_IMMUNEFI_SERVER)
                .expect("immunefi provider checked")
        },
        knowledge: if knowledge_plan.is_some() {
            "knowledge-rag".to_owned()
        } else {
            probed
                .provider(ENV_KNOWLEDGE_SERVER)
                .expect("knowledge provider checked")
        },
    };
    let knowledge_managed = knowledge_plan.is_some();

    let stage = StagedCodexHome::create(&codex_home, &codex_config_original)?;
    if let Some(plan) = &immunefi_plan {
        reconcile_mcp_staged(&codex, &stage.path, plan)?;
    }
    if let Some(plan) = &knowledge_plan {
        reconcile_mcp_staged(&codex, &stage.path, plan)?;
    }
    let staged_config_path = stage.path.join("config.toml");
    let staged_contents =
        fs::read_to_string(&staged_config_path).map_err(laravel::Error::from)?;
    let settings_changed = if let Some(updated) = apply_mcp_server_settings(
        &staged_contents,
        &required_mcp_settings(&resolved_servers),
    )? {
        fs::write(&staged_config_path, updated.as_bytes()).map_err(laravel::Error::from)?;
        true
    } else {
        false
    };
    mcp_probe::verify_required_servers_with_environment(
        &codex,
        &stage.path,
        &resolved_servers,
        Some(&env),
    )
    .await?;
    let final_codex_config =
        fs::read(&staged_config_path).map_err(laravel::Error::from)?;
    drop(stage);
    if settings_changed {
        println!(
            "Enforced {MCP_REQUIRED_KEY} = true and {MCP_APPROVAL_MODE_KEY} = \"{MCP_APPROVAL_MODE}\" for MCP servers: {}.",
            resolved_servers.names().join(", ")
        );
    } else {
        println!("Required MCP server settings are already current.");
    }

    let mut env_values = resolved_servers.env_pairs().to_vec();
    env_values.push((
        ENV_KNOWLEDGE_MANAGED,
        if knowledge_managed { "true" } else { "false" },
    ));
    let updated_config_env = apply_shell_env_values(&config_original, &env_values);

    fs::create_dir_all(&agents_dir).map_err(laravel::Error::from)?;
    fs::create_dir_all(&skills_dir).map_err(laravel::Error::from)?;
    let mut changes = StagedChanges::new();
    if final_codex_config != codex_config_original.as_bytes() {
        let metadata = preserved_metadata(&codex_config)?;
        let staged = write_staged_file(
            &codex_config,
            &final_codex_config,
            metadata,
            0o600,
        )?;
        changes.push(PendingChange {
            destination: codex_config.clone(),
            staged,
            directory: false,
            existed: true,
            original_metadata: metadata,
            backup_label: Some("Codex config"),
        });
    }
    if updated_config_env != config_original {
        let metadata = preserved_metadata(&config)?;
        let staged = write_staged_file(
            &config,
            updated_config_env.as_bytes(),
            metadata,
            0o600,
        )?;
        changes.push(PendingChange {
            destination: config.clone(),
            staged,
            directory: false,
            existed: true,
            original_metadata: metadata,
            backup_label: Some("runtime configuration"),
        });
    }
    let mut installed_messages = Vec::new();
    for name in AGENTS {
        if let Some(change) = stage_agent_change(
            &auditor.join(format!("agents/{name}.toml")),
            &agents_dir.join(format!("{name}.toml")),
            &auditor,
            &audit_home,
            refresh,
        )? {
            changes.push(change);
        }
        installed_messages.push(format!("Installed Codex agent {name}."));
    }
    for name in SKILLS {
        if let Some(change) = stage_skill_change(
            &auditor.join("skills").join(name),
            &skills_dir.join(name),
            &auditor,
            &audit_home,
            refresh,
        )? {
            changes.push(change);
        }
        installed_messages.push(format!("Installed Codex skill {name}."));
    }
    let _runtime_lock = if changes.is_empty() {
        None
    } else {
        Some(RuntimeConfigLock::try_exclusive(
            &auditor.join(".runtime-config.lock"),
        )?)
    };
    changes.commit(&journal_path)?;
    for message in installed_messages {
        console.line(message);
    }
    println!(
        "Resolved required MCP servers: web/browser = {}, Immunefi = {}, Knowledge = {}.",
        resolved_servers.web, resolved_servers.immunefi, resolved_servers.knowledge
    );

    console.success(format!(
        "Registered Immunefy workflow for workspace {}",
        audit_home.display()
    ));
    console
        .line("Start a fresh Codex session to load newly registered servers, skills, and agents.");
    Ok(())
}

struct BundledServerPlan {
    name: &'static str,
    command: String,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    add_args: Vec<String>,
}

struct StagedCodexHome {
    path: PathBuf,
}

impl StagedCodexHome {
    fn create(codex_home: &Path, config_contents: &str) -> laravel::Result<Self> {
        let parent = codex_home.parent().ok_or_else(|| {
            laravel::Error::msg("Codex home has no parent directory for staging")
        })?;
        let base = codex_home
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("codex");
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| laravel::Error::msg(error.to_string()))?
            .as_nanos();
        let path = parent.join(format!(
            ".{base}.register-stage-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&path).map_err(laravel::Error::from)?;
        set_mode(&path, 0o700)?;
        let config = path.join("config.toml");
        write_new_file_sync(&config, config_contents.as_bytes(), 0o600)?;
        Ok(Self { path })
    }
}

impl Drop for StagedCodexHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn reconcile_mcp_staged(
    codex: &Path,
    stage_home: &Path,
    plan: &BundledServerPlan,
) -> laravel::Result<()> {
    if mcp_is_current(
        codex,
        stage_home,
        plan.name,
        &plan.command,
        &plan.args,
        &plan.env,
    ) {
        println!("MCP server {} is current; left unchanged.", plan.name);
        return Ok(());
    }
    if command_success(codex, stage_home, &["mcp", "get", plan.name]) {
        return Err(laravel::Error::msg(format!(
            "Codex already has an MCP server named {} with a different configuration, but no enabled server provides the required bundled capability. Refusing to overwrite the existing server; rename or remove it, or make it provide the required capability, then rerun `bbWorkflow register`.",
            plan.name
        )));
    }
    let mut args = vec![
        "mcp".to_owned(),
        "add".to_owned(),
        plan.name.to_owned(),
    ];
    args.extend(plan.add_args.iter().cloned());
    run_codex(codex, stage_home, &args)?;
    if !mcp_is_current(
        codex,
        stage_home,
        plan.name,
        &plan.command,
        &plan.args,
        &plan.env,
    ) {
        return Err(laravel::Error::msg(format!(
            "MCP server {} did not register with the expected configuration",
            plan.name
        )));
    }
    println!("Registered MCP server {}.", plan.name);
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

fn required_env<'a>(
    env: &'a BTreeMap<String, String>,
    key: &str,
    config: &Path,
) -> laravel::Result<&'a str> {
    env.get(key)
        .filter(|value| !value.is_empty())
        .map(String::as_str)
        .ok_or_else(|| {
            laravel::Error::msg(format!(
                "Missing {key} in {}; configure it or provide that capability through an existing Codex MCP server",
                config.display()
            ))
        })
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

fn required_mcp_settings(servers: &McpServers) -> Vec<(String, Vec<(&'static str, &'static str)>)> {
    let mut settings: BTreeMap<String, BTreeMap<&'static str, &'static str>> = BTreeMap::new();
    for name in servers.names() {
        let entry = settings.entry(name.to_owned()).or_default();
        entry.insert(MCP_APPROVAL_MODE_KEY, "\"approve\"");
        entry.insert(MCP_REQUIRED_KEY, "true");
    }
    settings
        .into_iter()
        .map(|(name, keys)| (name, keys.into_iter().collect()))
        .collect()
}

fn apply_mcp_server_settings(
    original: &str,
    settings: &[(String, Vec<(&'static str, &'static str)>)],
) -> laravel::Result<Option<String>> {
    let mut lines: Vec<String> = original.lines().map(str::to_owned).collect();
    let mut changed = false;
    for (name, keys) in settings {
        let Some(start) = lines
            .iter()
            .position(|line| crate::mcp_config::is_mcp_server_header(line, name))
        else {
            return Err(laravel::Error::msg(format!(
                "MCP server {name} is missing from Codex config"
            )));
        };
        let mut insertions = Vec::new();
        for (key, value) in keys {
            let end = lines
                .iter()
                .enumerate()
                .skip(start + 1)
                .find(|(_, line)| line.trim_start().starts_with('['))
                .map(|(index, _)| index)
                .unwrap_or(lines.len());
            let desired_line = format!("{key} = {value}");
            let existing = (start + 1..end).find(|index| {
                lines[*index]
                    .trim_start()
                    .split_once('=')
                    .is_some_and(|(existing_key, _)| existing_key.trim() == *key)
            });
            match existing {
                Some(index) => {
                    let indentation = lines[index].len() - lines[index].trim_start().len();
                    let desired = format!("{}{desired_line}", &lines[index][..indentation]);
                    if lines[index] != desired {
                        lines[index] = desired;
                        changed = true;
                    }
                }
                None => {
                    insertions.push(desired_line);
                    changed = true;
                }
            }
        }
        if !insertions.is_empty() {
            lines.splice(start + 1..start + 1, insertions);
        }
    }
    if !changed {
        return Ok(None);
    }
    let mut contents = lines.join("\n");
    if original.ends_with('\n') {
        contents.push('\n');
    }
    Ok(Some(contents))
}

fn apply_shell_env_values(original: &str, values: &[(&str, &str)]) -> String {
    let mut lines = original
        .lines()
        .filter(|line| {
            !values.iter().any(|(key, _)| {
                line.trim_start()
                    .strip_prefix(key)
                    .is_some_and(|rest| rest.trim_start().starts_with('='))
            })
        })
        .map(str::to_owned)
        .collect::<Vec<_>>();
    for (key, value) in values {
        let escaped = value.replace('\'', "'\\''");
        lines.push(format!("{key}='{escaped}'"));
    }
    let mut contents = lines.join("\n");
    contents.push('\n');
    contents
}

fn codex_command(codex: &Path, codex_home: &Path) -> Command {
    let mut command = Command::new(codex);
    command.env("CODEX_HOME", codex_home);
    command
}

fn mcp_is_current(
    codex: &Path,
    codex_home: &Path,
    name: &str,
    expected_command: &str,
    expected_args: &[String],
    expected_env: &BTreeMap<String, String>,
) -> bool {
    let Ok(output) = codex_command(codex, codex_home)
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

fn command_success(program: &Path, codex_home: &Path, args: &[&str]) -> bool {
    codex_command(program, codex_home)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn run_codex(codex: &Path, codex_home: &Path, args: &[String]) -> laravel::Result<()> {
    let status = codex_command(codex, codex_home)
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

#[derive(Clone, Copy, Serialize, Deserialize)]
struct PreservedMetadata {
    #[cfg(unix)]
    mode: u32,
    #[cfg(unix)]
    uid: u32,
    #[cfg(unix)]
    gid: u32,
}

#[derive(Serialize, Deserialize)]
struct RegisterJournal {
    entries: Vec<RegisterJournalEntry>,
}

#[derive(Serialize, Deserialize)]
struct RegisterJournalEntry {
    destination: PathBuf,
    staged: PathBuf,
    backup: Option<PathBuf>,
    directory: bool,
    existed: bool,
    metadata: Option<PreservedMetadata>,
}

struct PendingChange {
    destination: PathBuf,
    staged: PathBuf,
    directory: bool,
    existed: bool,
    original_metadata: Option<PreservedMetadata>,
    backup_label: Option<&'static str>,
}

struct StagedChanges {
    entries: Vec<PendingChange>,
    committed: bool,
}

impl StagedChanges {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            committed: false,
        }
    }

    fn push(&mut self, change: PendingChange) {
        self.entries.push(change);
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn commit(mut self, journal_path: &Path) -> laravel::Result<()> {
        let entries = std::mem::take(&mut self.entries);
        self.committed = true;
        commit_changes(entries, journal_path)
    }
}

impl Drop for StagedChanges {
    fn drop(&mut self) {
        if !self.committed {
            for change in &self.entries {
                let _ = cleanup_staged(change);
            }
        }
    }
}

fn set_mode(path: &Path, mode: u32) -> laravel::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(laravel::Error::from)?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
    Ok(())
}

fn write_new_file_sync(path: &Path, contents: &[u8], mode: u32) -> laravel::Result<()> {
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(laravel::Error::from)?;
    file.write_all(contents).map_err(laravel::Error::from)?;
    file.sync_all().map_err(laravel::Error::from)?;
    drop(file);
    set_mode(path, mode)
}

fn preserved_metadata(path: &Path) -> laravel::Result<Option<PreservedMetadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(laravel::Error::msg(format!(
                    "Refusing to replace symbolic link: {}",
                    path.display()
                )));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                Ok(Some(PreservedMetadata {
                    mode: metadata.mode() & 0o7777,
                    uid: metadata.uid(),
                    gid: metadata.gid(),
                }))
            }
            #[cfg(not(unix))]
            {
                let _ = metadata;
                Ok(Some(PreservedMetadata {}))
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(laravel::Error::from(error)),
    }
}

fn apply_preserved_metadata(path: &Path, metadata: PreservedMetadata) -> laravel::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let current = fs::symlink_metadata(path).map_err(laravel::Error::from)?;
        if current.uid() != metadata.uid || current.gid() != metadata.gid {
            std::os::unix::fs::chown(path, Some(metadata.uid), Some(metadata.gid)).map_err(
                |error| {
                    laravel::Error::msg(format!(
                        "Could not preserve ownership on {}: {error}",
                        path.display()
                    ))
                },
            )?;
        }
        if current.mode() & 0o7777 != metadata.mode {
            fs::set_permissions(path, fs::Permissions::from_mode(metadata.mode))
                .map_err(laravel::Error::from)?;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, metadata);
    }
    Ok(())
}

fn write_staged_file(
    destination: &Path,
    contents: &[u8],
    metadata: Option<PreservedMetadata>,
    default_mode: u32,
) -> laravel::Result<PathBuf> {
    let temporary = temporary_path(destination)?;
    write_new_file_sync(&temporary, contents, default_mode)?;
    if let Some(metadata) = metadata {
        if let Err(error) = apply_preserved_metadata(&temporary, metadata)
            .and_then(|()| copy_xattrs(destination, &temporary))
        {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
    }
    Ok(temporary)
}

#[cfg(target_os = "linux")]
fn copy_xattrs(source: &Path, destination: &Path) -> laravel::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let source_c = CString::new(source.as_os_str().as_bytes())
        .map_err(|_| laravel::Error::msg("Source path contains a NUL byte"))?;
    let destination_c = CString::new(destination.as_os_str().as_bytes())
        .map_err(|_| laravel::Error::msg("Destination path contains a NUL byte"))?;
    let size = unsafe { libc::listxattr(source_c.as_ptr(), std::ptr::null_mut(), 0) };
    if size < 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ENOTSUP) {
            return Ok(());
        }
        return Err(laravel::Error::msg(format!(
            "Could not list extended attributes on {}: {error}",
            source.display()
        )));
    }
    if size == 0 {
        return Ok(());
    }
    let mut names = vec![0u8; size as usize];
    let read = unsafe {
        libc::listxattr(
            source_c.as_ptr(),
            names.as_mut_ptr() as *mut libc::c_char,
            names.len(),
        )
    };
    if read < 0 {
        return Err(laravel::Error::msg(format!(
            "Could not read extended attribute names on {}: {}",
            source.display(),
            std::io::Error::last_os_error()
        )));
    }
    for raw_name in names[..read as usize]
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
    {
        let name = String::from_utf8_lossy(raw_name);
        if !(name.starts_with("user.") || name.starts_with("system.posix_acl_")) {
            continue;
        }
        let name_c = CString::new(raw_name)
            .map_err(|_| laravel::Error::msg("Extended attribute name contains a NUL byte"))?;
        let value_size =
            unsafe { libc::getxattr(source_c.as_ptr(), name_c.as_ptr(), std::ptr::null_mut(), 0) };
        if value_size < 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ENODATA) {
                continue;
            }
            return Err(laravel::Error::msg(format!(
                "Could not read extended attribute {name} on {}: {error}",
                source.display()
            )));
        }
        let mut value = vec![0u8; value_size as usize];
        if value_size > 0 {
            let read = unsafe {
                libc::getxattr(
                    source_c.as_ptr(),
                    name_c.as_ptr(),
                    value.as_mut_ptr() as *mut libc::c_void,
                    value.len(),
                )
            };
            if read < 0 {
                return Err(laravel::Error::msg(format!(
                    "Could not read extended attribute {name} on {}: {}",
                    source.display(),
                    std::io::Error::last_os_error()
                )));
            }
            value.truncate(read as usize);
        }
        let result = unsafe {
            libc::setxattr(
                destination_c.as_ptr(),
                name_c.as_ptr(),
                value.as_ptr() as *const libc::c_void,
                value.len(),
                0,
            )
        };
        if result < 0 {
            return Err(laravel::Error::msg(format!(
                "Could not preserve extended attribute {name} on {}: {}",
                destination.display(),
                std::io::Error::last_os_error()
            )));
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn copy_xattrs(source: &Path, destination: &Path) -> laravel::Result<()> {
    let _ = (source, destination);
    Ok(())
}

fn copy_tree_xattrs(source: &Path, destination: &Path) -> laravel::Result<()> {
    copy_xattrs(source, destination)?;
    for entry in fs::read_dir(source).map_err(laravel::Error::from)? {
        let entry = entry.map_err(laravel::Error::from)?;
        let file_type = entry.file_type().map_err(laravel::Error::from)?;
        if file_type.is_symlink() {
            continue;
        }
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        if file_type.is_dir() {
            if destination_path.is_dir() {
                copy_tree_xattrs(&source_path, &destination_path)?;
            }
        } else if file_type.is_file() && destination_path.is_file() {
            copy_xattrs(&source_path, &destination_path)?;
        }
    }
    Ok(())
}

fn stage_agent_change(
    source: &Path,
    destination: &Path,
    auditor: &Path,
    audit_home: &Path,
    refresh: bool,
) -> laravel::Result<Option<PendingChange>> {
    let contents = fs::read_to_string(source).map_err(|error| {
        laravel::Error::msg(format!(
            "Could not read Codex agent {}: {error}",
            source.display()
        ))
    })?;
    let rendered = render(&contents, auditor, audit_home);
    let existing = match fs::symlink_metadata(destination) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(laravel::Error::msg(format!(
                    "Existing Codex agent destination is not a regular file: {}",
                    destination.display()
                )));
            }
            Some(metadata)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(laravel::Error::from(error)),
    };
    if existing.is_some()
        && fs::read_to_string(destination).ok().as_deref() == Some(rendered.as_str())
    {
        return Ok(None);
    }
    if existing.is_some() && !refresh {
        return Err(laravel::Error::msg(format!(
            "Existing Codex agent differs; rerun with --refresh to back it up and replace: {}",
            destination.display()
        )));
    }
    let metadata = preserved_metadata(destination)?;
    let staged = write_staged_file(destination, rendered.as_bytes(), metadata, 0o600)?;
    Ok(Some(PendingChange {
        destination: destination.to_owned(),
        staged,
        directory: false,
        existed: existing.is_some(),
        original_metadata: metadata,
        backup_label: None,
    }))
}

fn stage_skill_change(
    source: &Path,
    destination: &Path,
    auditor: &Path,
    audit_home: &Path,
    refresh: bool,
) -> laravel::Result<Option<PendingChange>> {
    let existing = match fs::symlink_metadata(destination) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(laravel::Error::msg(format!(
                    "Existing Codex skill destination is not a regular directory: {}",
                    destination.display()
                )));
            }
            Some(metadata)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(laravel::Error::from(error)),
    };
    let temporary = temporary_path(destination)?;
    fs::create_dir(&temporary).map_err(laravel::Error::from)?;
    set_mode(&temporary, 0o700)?;
    if let Err(error) = copy_rendered_tree(source, &temporary, auditor, audit_home) {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error);
    }
    if existing.is_some() && paths_equal(&temporary, destination)? {
        fs::remove_dir_all(&temporary).map_err(laravel::Error::from)?;
        return Ok(None);
    }
    if existing.is_some() && !refresh {
        let _ = fs::remove_dir_all(&temporary);
        return Err(laravel::Error::msg(format!(
            "Existing Codex skill differs; rerun with --refresh to back it up and replace: {}",
            destination.display()
        )));
    }
    let metadata = preserved_metadata(destination)?;
    if let Some(metadata) = metadata {
        if let Err(error) = apply_preserved_metadata(&temporary, metadata)
            .and_then(|()| copy_tree_xattrs(destination, &temporary))
        {
            let _ = fs::remove_dir_all(&temporary);
            return Err(error);
        }
    }
    Ok(Some(PendingChange {
        destination: destination.to_owned(),
        staged: temporary,
        directory: true,
        existed: existing.is_some(),
        original_metadata: metadata,
        backup_label: None,
    }))
}

fn copy_file_backup(source: &Path, backup: &Path) -> laravel::Result<()> {
    let mut input = fs::File::open(source).map_err(laravel::Error::from)?;
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(backup)
        .map_err(laravel::Error::from)?;
    if let Err(error) = std::io::copy(&mut input, &mut output)
        .and_then(|_| output.sync_all())
    {
        drop(output);
        let _ = fs::remove_file(backup);
        return Err(laravel::Error::from(error));
    }
    drop(output);
    set_mode(backup, 0o600)?;
    if let Err(error) = copy_xattrs(source, backup) {
        let _ = fs::remove_file(backup);
        return Err(error);
    }
    Ok(())
}

fn cleanup_staged(change: &PendingChange) -> laravel::Result<()> {
    match fs::symlink_metadata(&change.staged) {
        Ok(metadata) if metadata.is_dir() => {
            fs::remove_dir_all(&change.staged).map_err(laravel::Error::from)
        }
        Ok(_) => fs::remove_file(&change.staged).map_err(laravel::Error::from),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(laravel::Error::from(error)),
    }
}

fn restore_change(change: &PendingChange, backup: Option<&Path>) -> laravel::Result<()> {
    if let Some(backup) = backup {
        if change.directory {
            if change.destination.exists() {
                fs::remove_dir_all(&change.destination).map_err(laravel::Error::from)?;
            }
            fs::rename(backup, &change.destination).map_err(laravel::Error::from)?;
        } else {
            fs::rename(backup, &change.destination).map_err(laravel::Error::from)?;
            if let Some(metadata) = change.original_metadata {
                apply_preserved_metadata(&change.destination, metadata)?;
            }
        }
    } else if change.directory {
        if change.destination.exists() {
            fs::remove_dir_all(&change.destination).map_err(laravel::Error::from)?;
        }
    } else {
        match fs::symlink_metadata(&change.destination) {
            Ok(_) => fs::remove_file(&change.destination).map_err(laravel::Error::from)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(laravel::Error::from(error)),
        }
    }
    sync_parent(&change.destination);
    Ok(())
}

fn sync_parent(path: &Path) {
    #[cfg(unix)]
    {
        if let Some(parent) = path.parent() {
            if let Ok(directory) = fs::File::open(parent) {
                let _ = directory.sync_all();
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

fn write_register_journal(
    journal_path: &Path,
    prepared: &[(PendingChange, Option<PathBuf>)],
) -> laravel::Result<()> {
    let journal = RegisterJournal {
        entries: prepared
            .iter()
            .map(|(change, backup)| RegisterJournalEntry {
                destination: change.destination.clone(),
                staged: change.staged.clone(),
                backup: backup.clone(),
                directory: change.directory,
                existed: change.existed,
                metadata: change.original_metadata,
            })
            .collect(),
    };
    let bytes = serde_json::to_vec_pretty(&journal).map_err(|error| {
        laravel::Error::msg(format!("Could not serialize register transaction journal: {error}"))
    })?;
    let temporary = temporary_path(journal_path)?;
    write_new_file_sync(&temporary, &bytes, 0o600)?;
    fs::rename(&temporary, journal_path).map_err(laravel::Error::from)?;
    sync_parent(journal_path);
    Ok(())
}

fn recover_register_transaction(journal_path: &Path) -> laravel::Result<()> {
    let metadata = match fs::symlink_metadata(journal_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(laravel::Error::from(error)),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(laravel::Error::msg(format!(
            "Register transaction journal is not a regular file: {}",
            journal_path.display()
        )));
    }
    let contents = fs::read_to_string(journal_path).map_err(laravel::Error::from)?;
    let journal: RegisterJournal = serde_json::from_str(&contents).map_err(|error| {
        laravel::Error::msg(format!(
            "Invalid register transaction journal {}: {error}",
            journal_path.display()
        ))
    })?;
    let mut failures = Vec::new();
    for entry in journal.entries.iter().rev() {
        let outcome = (|| -> laravel::Result<()> {
            if entry.existed {
                if let Some(backup) = &entry.backup {
                    if fs::symlink_metadata(backup).is_ok() {
                        if entry.directory {
                            if entry.destination.exists() {
                                fs::remove_dir_all(&entry.destination)
                                    .map_err(laravel::Error::from)?;
                            }
                            fs::rename(backup, &entry.destination)
                                .map_err(laravel::Error::from)?;
                        } else {
                            fs::rename(backup, &entry.destination)
                                .map_err(laravel::Error::from)?;
                            if let Some(metadata) = entry.metadata {
                                apply_preserved_metadata(&entry.destination, metadata)?;
                            }
                        }
                    }
                }
            } else if entry.directory {
                if entry.destination.exists() {
                    fs::remove_dir_all(&entry.destination).map_err(laravel::Error::from)?;
                }
            } else {
                match fs::symlink_metadata(&entry.destination) {
                    Ok(_) => {
                        fs::remove_file(&entry.destination).map_err(laravel::Error::from)?;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(laravel::Error::from(error)),
                }
            }
            match fs::symlink_metadata(&entry.staged) {
                Ok(metadata) if metadata.is_dir() => {
                    fs::remove_dir_all(&entry.staged).map_err(laravel::Error::from)?;
                }
                Ok(_) => {
                    fs::remove_file(&entry.staged).map_err(laravel::Error::from)?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(laravel::Error::from(error)),
            }
            sync_parent(&entry.destination);
            Ok(())
        })();
        if let Err(error) = outcome {
            failures.push(format!("{}: {error}", entry.destination.display()));
        }
    }
    if !failures.is_empty() {
        return Err(laravel::Error::msg(format!(
            "Could not recover incomplete register transaction from {}: {}. The journal was kept for a retry.",
            journal_path.display(),
            failures.join("; ")
        )));
    }
    fs::remove_file(journal_path).map_err(laravel::Error::from)?;
    sync_parent(journal_path);
    println!(
        "Recovered incomplete Codex registration transaction from {}",
        journal_path.display()
    );
    Ok(())
}

fn cleanup_prepared(prepared: &[(PendingChange, Option<PathBuf>)]) {
    for (change, backup) in prepared {
        let _ = cleanup_staged(change);
        if let Some(backup) = backup {
            if let Ok(metadata) = fs::symlink_metadata(backup) {
                if metadata.is_file() {
                    let _ = fs::remove_file(backup);
                }
            }
        }
    }
}

fn commit_changes(
    changes: Vec<PendingChange>,
    journal_path: &Path,
) -> laravel::Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let mut prepared: Vec<(PendingChange, Option<PathBuf>)> = Vec::with_capacity(changes.len());
    for change in changes {
        let backup = if change.existed {
            match backup_path(&change.destination) {
                Ok(path) => Some(path),
                Err(error) => {
                    cleanup_prepared(&prepared);
                    let _ = cleanup_staged(&change);
                    return Err(error);
                }
            }
        } else {
            None
        };
        if !change.directory {
            if let Some(backup_path) = &backup {
                if let Err(error) = copy_file_backup(&change.destination, backup_path) {
                    cleanup_prepared(&prepared);
                    let _ = cleanup_staged(&change);
                    return Err(error);
                }
                if let Some(label) = change.backup_label {
                    println!("Backed up {label} to {}", backup_path.display());
                }
            }
        }
        prepared.push((change, backup));
    }
    if let Err(error) = write_register_journal(journal_path, &prepared) {
        cleanup_prepared(&prepared);
        return Err(error);
    }
    let mut committed: Vec<(PendingChange, Option<PathBuf>)> = Vec::new();
    let mut pending = prepared.into_iter();
    while let Some((change, backup)) = pending.next() {
        let outcome = (|| -> laravel::Result<()> {
            if !change.directory {
                fs::rename(&change.staged, &change.destination)
                    .map_err(laravel::Error::from)?;
            } else if let Some(backup_path) = &backup {
                if let Some(label) = change.backup_label {
                    println!("Backed up {label} to {}", backup_path.display());
                }
                fs::rename(&change.destination, backup_path).map_err(laravel::Error::from)?;
                if let Err(error) = fs::rename(&change.staged, &change.destination) {
                    let _ = fs::rename(backup_path, &change.destination);
                    return Err(laravel::Error::from(error));
                }
            } else {
                fs::rename(&change.staged, &change.destination)
                    .map_err(laravel::Error::from)?;
            }
            sync_parent(&change.destination);
            Ok(())
        })();
        match outcome {
            Ok(()) => committed.push((change, backup)),
            Err(error) => {
                let _ = cleanup_staged(&change);
                for (remaining, _) in pending {
                    let _ = cleanup_staged(&remaining);
                }
                let mut rollback_errors = Vec::new();
                for (done, done_backup) in committed.into_iter().rev() {
                    if let Err(rollback_error) =
                        restore_change(&done, done_backup.as_deref())
                    {
                        rollback_errors.push(format!(
                            "{}: {rollback_error}",
                            done.destination.display()
                        ));
                    }
                }
                if rollback_errors.is_empty() {
                    let _ = fs::remove_file(journal_path);
                    sync_parent(journal_path);
                    return Err(laravel::Error::msg(format!(
                        "{error}; earlier register changes were rolled back"
                    )));
                }
                return Err(laravel::Error::msg(format!(
                    "{error}; rollback failed for {}; recovery journal kept at {}",
                    rollback_errors.join("; "),
                    journal_path.display()
                )));
            }
        }
    }
    fs::remove_file(journal_path).map_err(laravel::Error::from)?;
    sync_parent(journal_path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "[mcp_servers.rooth]\nurl = \"https://example.invalid/mcp\"\n\n[mcp_servers.custom-immunefi]\ncommand = \"/usr/bin/python\"\nargs = [\"/tmp/immunefi.py\"]\n\n[mcp_servers.another-knowledge]\ncommand = \"/tmp/immunefy-workflow\"\nargs = [\"knowledge:mcp\"]\n\n[mcp_servers.another-knowledge.env]\nAUDIT_HOME = \"/tmp\"\n";

    fn custom_servers() -> McpServers {
        McpServers {
            web: "rooth".to_owned(),
            immunefi: "custom-immunefi".to_owned(),
            knowledge: "another-knowledge".to_owned(),
        }
    }

    #[test]
    fn applies_required_and_approval_settings_to_all_resolved_servers() {
        let settings = required_mcp_settings(&custom_servers());
        let updated = apply_mcp_server_settings(CONFIG, &settings)
            .unwrap()
            .expect("config should change");
        for (header, next_line) in [
            ("[mcp_servers.rooth]", "url = \"https://example.invalid/mcp\""),
            ("[mcp_servers.custom-immunefi]", "command = \"/usr/bin/python\""),
            (
                "[mcp_servers.another-knowledge]",
                "command = \"/tmp/immunefy-workflow\"",
            ),
        ] {
            let block = updated
                .split(header)
                .nth(1)
                .expect("server table should exist");
            assert!(block.contains("required = true"), "{header} missing required");
            assert!(
                block.contains("default_tools_approval_mode = \"approve\""),
                "{header} missing approval mode"
            );
            assert!(
                block.contains(next_line),
                "{header} lost its original first setting"
            );
        }
        assert!(updated.contains(
            "[mcp_servers.another-knowledge.env]\nAUDIT_HOME = \"/tmp\"\n"
        ));
        assert!(
            apply_mcp_server_settings(&updated, &settings)
                .unwrap()
                .is_none(),
            "second apply should be idempotent"
        );
    }

    #[test]
    fn replaces_existing_settings_and_keeps_other_keys() {
        let config = CONFIG.replace(
            "url = \"https://example.invalid/mcp\"",
            "required = false\nurl = \"https://example.invalid/mcp\"\ndefault_tools_approval_mode = \"never\"",
        );
        let settings = required_mcp_settings(&custom_servers());
        let updated = apply_mcp_server_settings(&config, &settings)
            .unwrap()
            .expect("config should change");
        assert!(!updated.contains("required = false"));
        assert!(!updated.contains("default_tools_approval_mode = \"never\""));
        assert!(updated.contains("required = true"));
        assert!(updated.contains("url = \"https://example.invalid/mcp\""));
        assert!(
            apply_mcp_server_settings(&updated, &settings)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn rejects_a_config_missing_any_resolved_server_table() {
        let servers = McpServers {
            web: "rooth".to_owned(),
            immunefi: "missing".to_owned(),
            knowledge: "another-knowledge".to_owned(),
        };
        let settings = required_mcp_settings(&servers);
        let error = apply_mcp_server_settings(CONFIG, &settings)
            .expect_err("missing server should fail");
        assert!(error.to_string().contains("missing"));
    }

    #[test]
    fn applies_settings_to_a_quoted_dotted_server_table() {
        let config = "[mcp_servers.\"a.b\"]\ncommand = \"/bin/true\"\n\n[mcp_servers.custom-immunefi]\ncommand = \"/bin/true\"\n\n[mcp_servers.another-knowledge]\ncommand = \"/bin/true\"\n";
        let servers = McpServers {
            web: "a.b".to_owned(),
            immunefi: "custom-immunefi".to_owned(),
            knowledge: "another-knowledge".to_owned(),
        };
        let settings = required_mcp_settings(&servers);
        let updated = apply_mcp_server_settings(config, &settings)
            .unwrap()
            .expect("quoted dotted table should be updated");
        let block = updated
            .split("[mcp_servers.\"a.b\"]")
            .nth(1)
            .expect("quoted table should remain");
        assert!(block.contains("required = true"));
        assert!(block.contains("default_tools_approval_mode = \"approve\""));
        assert!(block.contains("command = \"/bin/true\""));
        assert!(apply_mcp_server_settings(&updated, &settings)
            .unwrap()
            .is_none());
    }

    #[test]
    fn rolls_back_file_commit_when_later_change_fails() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "bbworkflow-register-rollback-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).expect("temp dir");
        let destination = root.join("config.toml");
        fs::write(&destination, "old\n").expect("old config");
        let staged = root.join(".config.toml.staged");
        fs::write(&staged, "new\n").expect("staged config");
        let metadata = preserved_metadata(&destination).expect("metadata");
        let failing_destination = root.join("not-a-file");
        fs::create_dir(&failing_destination).expect("failing destination");
        let failing_staged = root.join(".not-a-file.staged-missing");
        let journal = root.join(".register-transaction.json");
        let error = commit_changes(
            vec![
                PendingChange {
                    destination: destination.clone(),
                    staged,
                    directory: false,
                    existed: true,
                    original_metadata: metadata,
                    backup_label: Some("test config"),
                },
                PendingChange {
                    destination: failing_destination.clone(),
                    staged: failing_staged,
                    directory: true,
                    existed: true,
                    original_metadata: metadata,
                    backup_label: None,
                },
            ],
            &journal,
        )
        .expect_err("second commit should fail");
        assert!(error.to_string().contains("rolled back"), "{error}");
        assert!(!journal.exists(), "journal should be removed after rollback");
        assert_eq!(fs::read_to_string(&destination).unwrap(), "old\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn commit_preserves_existing_file_mode() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "bbworkflow-register-mode-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir(&root).expect("temp dir");
            let destination = root.join("config.toml");
            fs::write(&destination, "old\n").expect("old config");
            fs::set_permissions(&destination, fs::Permissions::from_mode(0o640))
                .expect("mode");
            let metadata = preserved_metadata(&destination).expect("metadata");
            let staged = write_staged_file(&destination, b"new\n", metadata, 0o600)
                .expect("staged");
            let journal = root.join(".register-transaction.json");
            commit_changes(
                vec![PendingChange {
                    destination: destination.clone(),
                    staged,
                    directory: false,
                    existed: true,
                    original_metadata: metadata,
                    backup_label: None,
                }],
                &journal,
            )
            .expect("commit");
            let mode = fs::metadata(&destination).unwrap().permissions().mode() & 0o7777;
            assert_eq!(mode, 0o640);
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn exclusive_runtime_lock_refuses_while_shared_reader_is_active() {
        #[cfg(unix)]
        {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "bbworkflow-runtime-lock-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir_all(root.join(".auditor")).expect("temp workspace");
            let lock_path = root.join(".auditor/.runtime-config.lock");
            let shared = crate::console::setup::runtime_config_read_lock(
                root.to_string_lossy().as_ref(),
            )
            .expect("shared lock");
            let error = RuntimeConfigLock::try_exclusive(&lock_path)
                .expect_err("exclusive lock must fail while workflow reads");
            assert!(error.to_string().contains("workflow is currently running"), "{error}");
            drop(shared);
            let exclusive = RuntimeConfigLock::try_exclusive(&lock_path)
                .expect("exclusive lock after reader releases");
            drop(exclusive);
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn staged_file_preserves_user_extended_attribute() {
        #[cfg(target_os = "linux")]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt;
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "bbworkflow-register-xattr-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir(&root).expect("temp dir");
            let destination = root.join("config.toml");
            fs::write(&destination, "old\n").expect("old config");
            let source_path = CString::new(destination.as_os_str().as_bytes()).unwrap();
            let attr_name = CString::new("user.bbworkflow_test").unwrap();
            let attr_value = b"preserved";
            let set = unsafe {
                libc::setxattr(
                    source_path.as_ptr(),
                    attr_name.as_ptr(),
                    attr_value.as_ptr() as *const libc::c_void,
                    attr_value.len(),
                    0,
                )
            };
            if set != 0 {
                let _ = fs::remove_dir_all(&root);
                return;
            }
            let metadata = preserved_metadata(&destination).expect("metadata");
            let staged = write_staged_file(&destination, b"new\n", metadata, 0o600)
                .expect("staged");
            let staged_path = CString::new(staged.as_os_str().as_bytes()).unwrap();
            let mut value = [0u8; 32];
            let read = unsafe {
                libc::getxattr(
                    staged_path.as_ptr(),
                    attr_name.as_ptr(),
                    value.as_mut_ptr() as *mut libc::c_void,
                    value.len(),
                )
            };
            assert_eq!(read, attr_value.len() as isize);
            assert_eq!(&value[..attr_value.len()], attr_value);
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn recovers_interrupted_commit_from_journal() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "bbworkflow-register-recover-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir(&root).expect("temp dir");
            let destination = root.join("config.toml");
            fs::write(&destination, "new\n").expect("new config");
            fs::set_permissions(&destination, fs::Permissions::from_mode(0o640))
                .expect("mode");
            let backup = root.join("config.toml.backup.simulated");
            fs::write(&backup, "old\n").expect("backup");
            let metadata = preserved_metadata(&destination).expect("metadata");
            let journal_path = root.join(".register-transaction.json");
            let journal = RegisterJournal {
                entries: vec![RegisterJournalEntry {
                    destination: destination.clone(),
                    staged: root.join(".config.toml.staged-missing"),
                    backup: Some(backup.clone()),
                    directory: false,
                    existed: true,
                    metadata,
                }],
            };
            fs::write(
                &journal_path,
                serde_json::to_vec(&journal).expect("journal json"),
            )
            .expect("journal");
            recover_register_transaction(&journal_path).expect("recovery");
            assert_eq!(fs::read_to_string(&destination).unwrap(), "old\n");
            assert_eq!(
                fs::metadata(&destination).unwrap().permissions().mode() & 0o7777,
                0o640
            );
            assert!(!journal_path.exists(), "journal must be removed");
            assert!(!backup.exists(), "backup must be consumed");
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn refuses_to_overwrite_existing_bundled_server_name() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "bbworkflow-register-conflict-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir(&root).expect("temp dir");
            let stage = root.join("stage");
            fs::create_dir(&stage).expect("stage");
            let fake_codex = root.join("codex");
            fs::write(
                &fake_codex,
                "#!/bin/sh\nif [ \"$1\" = \"mcp\" ] && [ \"$2\" = \"get\" ] && [ \"$3\" = \"immunefi\" ]; then\n  if [ \"$4\" = \"--json\" ]; then\n    printf '%s\\n' '{\"enabled\":true,\"transport\":{\"type\":\"stdio\",\"command\":\"/bin/true\",\"args\":[]}}'\n  fi\n  exit 0\nfi\nexit 1\n",
            )
            .expect("fake codex");
            fs::set_permissions(&fake_codex, fs::Permissions::from_mode(0o755))
                .expect("mode");
            let plan = BundledServerPlan {
                name: "immunefi",
                command: "/opt/other/immunefi-python".to_owned(),
                args: vec!["/opt/other/immunefi.py".to_owned()],
                env: BTreeMap::new(),
                add_args: vec!["/opt/other/immunefi-python".to_owned()],
            };
            let error = reconcile_mcp_staged(&fake_codex, &stage, &plan)
                .expect_err("existing different server must not be overwritten");
            assert!(error.to_string().contains("Refusing to overwrite"), "{error}");
            assert!(error.to_string().contains("immunefi"), "{error}");
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn shell_env_mapping_replaces_old_values_atomically_in_memory() {
        let original = "AUDITOR_MCP_WEB_SERVER='old'\nAUDIT_HOME=/tmp/audit\n";
        let updated = apply_shell_env_values(
            original,
            &[
                ("AUDITOR_MCP_WEB_SERVER", "rooth"),
                ("AUDITOR_MCP_KNOWLEDGE_SERVER", "another-knowledge"),
            ],
        );
        assert!(!updated.contains("'old'"));
        assert!(updated.contains("AUDITOR_MCP_WEB_SERVER='rooth'\n"));
        assert!(updated.contains("AUDITOR_MCP_KNOWLEDGE_SERVER='another-knowledge'\n"));
        assert!(updated.contains("AUDIT_HOME=/tmp/audit\n"));
    }
}
