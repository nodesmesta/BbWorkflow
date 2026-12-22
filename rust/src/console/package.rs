use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use laravel::console::{Console, command};
use laravel::process::Process;
use sha2::{Digest, Sha256};

const MANIFEST: &str = ".package-manifest.tsv";
const TEMPLATE_SUFFIXES: &[&str] = &["md", "toml"];
const IGNORED_DIRS: &[&str] = &["__pycache__", "runs"];
const IGNORED_NAMES: &[&str] = &[
    "config.env",
    ".package-manifest.tsv",
    ".update.lock",
    ".setup.lock",
    ".register-codex.lock",
    ".runtime-config.lock",
    ".register-transaction.json",
];
const RETIRED_PAYLOAD_FILES: &[&str] = &[
    "scripts/queue.py",
    "scripts/prepare-repos.sh",
    "providers/knowledge-rag/server.py",
    "providers/knowledge-rag/indexer.py",
    "providers/knowledge-rag/requirements.in",
    "providers/knowledge-rag/requirements.lock",
];

#[command("package:install")]
pub async fn install_package(
    #[arg(long)] package_root: PathBuf,
    #[arg(long)] workspace: PathBuf,
    console: &mut Console,
) -> laravel::Result<()> {
    let package_root = package_root
        .canonicalize()
        .map_err(|error| laravel::Error::msg(format!("Invalid package root: {error}")))?;
    fs::create_dir_all(&workspace).map_err(laravel::Error::from)?;
    let workspace = workspace
        .canonicalize()
        .map_err(|error| laravel::Error::msg(format!("Invalid workspace: {error}")))?;
    let source = package_root.join("package/.auditor");
    let version_file = package_root.join("VERSION");
    let destination = workspace.join(".auditor");
    if !source.is_dir() || !version_file.is_file() {
        return Err(laravel::Error::msg(format!(
            "Package payload or VERSION file is missing under {}",
            package_root.display()
        )));
    }
    let source_metadata = fs::symlink_metadata(&source).map_err(laravel::Error::from)?;
    if source_metadata.file_type().is_symlink() || !source_metadata.is_dir() {
        return Err(laravel::Error::msg(
            "Package payload must be a regular directory",
        ));
    }
    if path_entry_exists(&destination) {
        return Err(laravel::Error::msg(format!(
            "Refusing to overwrite existing installation: {}",
            destination.display()
        )));
    }
    let _install_lock = UpdateLock::acquire(workspace.join(".auditor.install.lock"))?;
    if path_entry_exists(&destination) {
        return Err(laravel::Error::msg(format!(
            "Refusing to overwrite installation created concurrently: {}",
            destination.display()
        )));
    }

    let version = fs::read_to_string(version_file)
        .map_err(laravel::Error::from)?
        .trim()
        .to_owned();
    let files = payload_files(&package_root, &source).await?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| laravel::Error::msg(error.to_string()))?
        .as_nanos();
    let staging = workspace.join(format!(
        ".auditor.installing-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&staging).map_err(laravel::Error::from)?;
    let staged_payload = staging.join(".auditor");
    if let Err(error) = create_private_dir(&staged_payload).and_then(|()| {
        let mut baselines = BTreeMap::new();
        for file in files {
            let relative = file.strip_prefix(&source).map_err(laravel::Error::from)?;
            ensure_safe_parent_chain(&source, relative)?;
            if !regular_file(&file)? {
                continue;
            }
            let staged = staged_payload.join(relative);
            if let Some(parent) = staged.parent() {
                fs::create_dir_all(parent).map_err(laravel::Error::from)?;
            }
            fs::copy(&file, &staged).map_err(laravel::Error::from)?;
            set_script_permissions(&staged, relative)?;
            render_template(&staged, relative, &destination, &workspace)?;
            baselines.insert(
                relative.to_string_lossy().replace('\\', "/"),
                digest_file(&staged)?,
            );
        }
        if baselines.is_empty() {
            return Err(laravel::Error::msg("Refusing to install an empty payload"));
        }
        write_manifest(&staged_payload.join(MANIFEST), &version, &baselines)
    }) {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }

    if path_entry_exists(&destination) {
        let _ = fs::remove_dir_all(&staging);
        return Err(laravel::Error::msg(format!(
            "Refusing to overwrite installation created concurrently: {}",
            destination.display()
        )));
    }
    if let Err(error) = fs::rename(&staged_payload, &destination) {
        let _ = fs::remove_dir_all(&staging);
        return Err(laravel::Error::from(error));
    }
    let _ = fs::remove_dir(&staging);
    fs::create_dir_all(workspace.join("protocols")).map_err(laravel::Error::from)?;
    fs::create_dir_all(workspace.join("state")).map_err(laravel::Error::from)?;
    console.success(format!(
        "Installed audit workspace at {}",
        workspace.display()
    ));
    console.info("Next: run immunefy-workflow setup, then immunefy-workflow register.");
    Ok(())
}

#[command("package:update")]
pub async fn update_package(
    #[arg(long)] package_root: PathBuf,
    #[arg(long)] workspace: PathBuf,
    console: &mut Console,
) -> laravel::Result<()> {
    let package_root = package_root
        .canonicalize()
        .map_err(|error| laravel::Error::msg(format!("Invalid package root: {error}")))?;
    let workspace = workspace
        .canonicalize()
        .map_err(|error| laravel::Error::msg(format!("Invalid workspace: {error}")))?;
    let source = package_root.join("package/.auditor");
    let installed = workspace.join(".auditor");
    let installed_manifest = installed.join(MANIFEST);
    let version_file = package_root.join("VERSION");
    if !source.is_dir() || !version_file.is_file() {
        return Err(laravel::Error::msg(format!(
            "Package payload or VERSION file is missing under {}",
            package_root.display()
        )));
    }
    let source_metadata = fs::symlink_metadata(&source).map_err(laravel::Error::from)?;
    if source_metadata.file_type().is_symlink() || !source_metadata.is_dir() {
        return Err(laravel::Error::msg(
            "Package payload must be a regular directory",
        ));
    }
    let installed_metadata = fs::symlink_metadata(&installed).map_err(laravel::Error::from)?;
    if installed_metadata.file_type().is_symlink() || !installed_metadata.is_dir() {
        return Err(laravel::Error::msg(format!(
            "Installed .auditor path must be a regular directory: {}",
            installed.display()
        )));
    }
    if !installed_manifest.is_file() {
        return Err(laravel::Error::msg(format!(
            "No package-managed .auditor installation found at {}",
            installed.display()
        )));
    }
    let manifest_metadata =
        fs::symlink_metadata(&installed_manifest).map_err(laravel::Error::from)?;
    if manifest_metadata.file_type().is_symlink() || !manifest_metadata.is_file() {
        return Err(laravel::Error::msg(
            "Package manifest must be a regular file",
        ));
    }
    let _update_lock = UpdateLock::acquire(installed.join(".update.lock"))?;

    let source_version = fs::read_to_string(version_file)
        .map_err(laravel::Error::from)?
        .trim()
        .to_owned();
    let (old_version, baselines) = read_manifest(&installed_manifest)?;
    let files = payload_files(&package_root, &source).await?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| laravel::Error::msg(error.to_string()))?
        .as_nanos();
    let staging = workspace.join(format!(".auditor-update-{}-{nonce}", std::process::id()));
    fs::create_dir(&staging).map_err(laravel::Error::from)?;

    let result = update_files(
        &source,
        &installed,
        &installed_manifest,
        &staging,
        &workspace,
        &baselines,
        &source_version,
        files,
    );
    let _ = fs::remove_dir_all(&staging);
    let report = result?;

    console.info(format!(
        "Updated .auditor metadata: {old_version} -> {source_version}"
    ));
    console.info(format!(
        "Updated files: {}; added files: {}; kept local deletions: {}; obsolete upstream: {}; conflicts: {}",
        report.updated.len(),
        report.added.len(),
        report.kept_local.len(),
        report.obsolete.len(),
        report.conflicts.len()
    ));
    for path in report.updated {
        console.success(format!("UPDATED {path}"));
    }
    for path in report.added {
        console.success(format!("ADDED {path}"));
    }
    for path in report.kept_local {
        console.info(format!(
            "KEPT-LOCAL-DELETION {path} (deleted locally; not re-added)"
        ));
    }
    for path in report.obsolete {
        console.info(format!("OBSOLETE {path} (left installed)"));
    }
    for conflict in &report.conflicts {
        console.warn(format!("REVIEW {conflict}"));
    }
    if !report.conflicts.is_empty() {
        return Err(laravel::Error::msg(format!(
            "{} local change conflict(s) need review; proposed updates are saved as .new files",
            report.conflicts.len()
        )));
    }
    Ok(())
}

struct UpdateReport {
    updated: Vec<String>,
    added: Vec<String>,
    kept_local: Vec<String>,
    obsolete: Vec<String>,
    conflicts: Vec<String>,
}

async fn payload_files(package_root: &Path, source: &Path) -> laravel::Result<Vec<PathBuf>> {
    if git_root_is_package_root(package_root).await? {
        let package_root_string = package_root.to_string_lossy().into_owned();
        let output = Process::new([
            "git",
            "-C",
            package_root_string.as_str(),
            "ls-files",
            "-z",
            "--cached",
            "--",
            "package/.auditor",
        ])
        .run()
        .await?
        .ensure_successful()?;
        let mut files = Vec::new();
        for relative in output.output_bytes().split(|byte| *byte == 0) {
            if relative.is_empty() {
                continue;
            }
            let relative = std::str::from_utf8(relative).map_err(|error| {
                laravel::Error::msg(format!("Tracked payload path is not UTF-8: {error}"))
            })?;
            let path = package_root.join(relative);
            if !path.starts_with(source) {
                return Err(laravel::Error::msg(format!(
                    "Tracked payload path escapes package/.auditor: {relative}"
                )));
            }
            let relative_path = path.strip_prefix(source).map_err(laravel::Error::from)?;
            ensure_safe_parent_chain(source, relative_path)?;
            if !is_retired_payload(relative_path) && regular_file(&path)? {
                files.push(path);
            }
        }
        if files.is_empty() {
            return Err(laravel::Error::msg(format!(
                "No tracked payload files found under {}",
                source.display()
            )));
        }
        return Ok(files);
    }
    let mut files = Vec::new();
    walk_payload(source, source, &mut files)?;
    Ok(files)
}

async fn git_root_is_package_root(package_root: &Path) -> laravel::Result<bool> {
    let package_root_string = package_root.to_string_lossy().into_owned();
    let result = Process::new([
        "git",
        "-C",
        package_root_string.as_str(),
        "rev-parse",
        "--show-toplevel",
    ])
    .run()
    .await;
    let Ok(result) = result else {
        return Ok(false);
    };
    if !result.successful() || result.output().trim().is_empty() {
        return Ok(false);
    }
    let top = PathBuf::from(result.output().trim())
        .canonicalize()
        .map_err(laravel::Error::from)?;
    Ok(top == package_root)
}

fn walk_payload(root: &Path, directory: &Path, files: &mut Vec<PathBuf>) -> laravel::Result<()> {
    let mut entries = fs::read_dir(directory)
        .map_err(laravel::Error::from)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(laravel::Error::from)?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let metadata = fs::symlink_metadata(&path).map_err(laravel::Error::from)?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            if IGNORED_DIRS.contains(&name.as_ref()) {
                continue;
            }
            walk_payload(root, &path, files)?;
        } else if metadata.is_file() && !is_ignored_file(&path) {
            let relative = path.strip_prefix(root).map_err(laravel::Error::from)?;
            if safe_relative(relative) && !is_retired_payload(relative) {
                files.push(path);
            }
        }
    }
    Ok(())
}

fn update_files(
    source: &Path,
    installed: &Path,
    installed_manifest: &Path,
    staging: &Path,
    workspace: &Path,
    baselines: &BTreeMap<String, String>,
    source_version: &str,
    files: Vec<PathBuf>,
) -> laravel::Result<UpdateReport> {
    let staged_payload = staging.join(".auditor");
    fs::create_dir(&staged_payload).map_err(laravel::Error::from)?;
    for file in files {
        let relative = file.strip_prefix(source).map_err(laravel::Error::from)?;
        if !safe_relative(relative) || !regular_file(&file)? {
            continue;
        }
        let staged = staged_payload.join(relative);
        if let Some(parent) = staged.parent() {
            fs::create_dir_all(parent).map_err(laravel::Error::from)?;
        }
        fs::copy(&file, &staged).map_err(laravel::Error::from)?;
        set_script_permissions(&staged, relative)?;
        render_template(&staged, relative, installed, workspace)?;
    }

    let mut next_baselines = baselines.clone();
    let mut source_relatives = HashSet::new();
    let mut report = UpdateReport {
        updated: Vec::new(),
        added: Vec::new(),
        kept_local: Vec::new(),
        obsolete: Vec::new(),
        conflicts: Vec::new(),
    };
    for candidate in list_regular_files(&staged_payload)? {
        let relative = candidate
            .strip_prefix(&staged_payload)
            .map_err(laravel::Error::from)?;
        let relative_text = relative.to_string_lossy().replace('\\', "/");
        source_relatives.insert(relative_text.clone());
        let destination = installed.join(relative);
        ensure_safe_parent_chain(installed, relative)?;
        if !destination.exists() && !path_entry_exists(&destination) {
            if baselines.contains_key(&relative_text) {
                report.kept_local.push(relative_text);
                continue;
            }
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent).map_err(laravel::Error::from)?;
            }
            atomic_copy(&candidate, &destination)?;
            next_baselines.insert(relative_text.clone(), digest_file(&candidate)?);
            report.added.push(relative_text);
            continue;
        }

        if regular_file(&destination).unwrap_or(false) {
            let current_hash = digest_file(&destination)?;
            let candidate_hash = digest_file(&candidate)?;
            let old_hash = baselines.get(&relative_text);
            if current_hash == candidate_hash {
                next_baselines.insert(relative_text, candidate_hash);
                continue;
            }
            if old_hash.is_some_and(|old_hash| current_hash == *old_hash) {
                atomic_copy(&candidate, &destination)?;
                next_baselines.insert(relative_text.clone(), candidate_hash);
                report.updated.push(relative_text);
                continue;
            }
        }

        let sidecar = destination.with_file_name(format!(
            "{}.new",
            destination
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("payload")
        ));
        if path_entry_exists(&sidecar) {
            report
                .conflicts
                .push(format!("{relative_text} (existing .new preserved)"));
        } else {
            ensure_safe_parent_chain(installed, relative)?;
            if let Some(parent) = sidecar.parent() {
                fs::create_dir_all(parent).map_err(laravel::Error::from)?;
            }
            atomic_copy(&candidate, &sidecar)?;
            report.conflicts.push(format!(
                "{relative_text} (local changes kept; proposed update at {relative_text}.new)"
            ));
        }
    }

    report.obsolete = baselines
        .keys()
        .filter(|relative| !source_relatives.contains(*relative))
        .cloned()
        .collect();
    for (relative, old_hash) in baselines {
        next_baselines
            .entry(relative.clone())
            .or_insert(old_hash.clone());
    }
    write_manifest(installed_manifest, source_version, &next_baselines)?;
    Ok(report)
}

fn render_template(
    path: &Path,
    relative: &Path,
    installed: &Path,
    workspace: &Path,
) -> laravel::Result<()> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    if !TEMPLATE_SUFFIXES.contains(&extension) {
        return Ok(());
    }
    let relative_text = relative.to_string_lossy().replace('\\', "/");
    if ["agents/", "skills/", "prompts/"]
        .iter()
        .any(|prefix| relative_text.starts_with(prefix))
    {
        return Ok(());
    }
    let Ok(mut contents) = fs::read_to_string(path) else {
        return Ok(());
    };
    contents = contents
        .replace("{{AUDITOR_DIR}}", &installed.to_string_lossy())
        .replace("{{AUDIT_HOME}}", &workspace.to_string_lossy());
    fs::write(path, contents).map_err(laravel::Error::from)
}

fn read_manifest(path: &Path) -> laravel::Result<(String, BTreeMap<String, String>)> {
    let contents = fs::read_to_string(path).map_err(laravel::Error::from)?;
    let mut version = "unknown".to_owned();
    let mut files = BTreeMap::new();
    for line in contents.lines() {
        let Some((first, rest)) = line.split_once('\t') else {
            continue;
        };
        if first == "version" {
            version = rest.to_owned();
        } else {
            files.insert(rest.to_owned(), first.to_owned());
        }
    }
    Ok((version, files))
}

fn write_manifest(
    path: &Path,
    version: &str,
    baselines: &BTreeMap<String, String>,
) -> laravel::Result<()> {
    let mut contents = format!("version\t{version}\n");
    for (relative, digest) in baselines {
        contents.push_str(&format!("{digest}\t{relative}\n"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| laravel::Error::msg("Manifest path has no parent"))?;
    let temporary = parent.join(format!(".{MANIFEST}.tmp.{}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(laravel::Error::from)?;
    file.write_all(contents.as_bytes())
        .map_err(laravel::Error::from)?;
    file.sync_all().map_err(laravel::Error::from)?;
    set_private_permissions(&temporary)?;
    fs::rename(&temporary, path).map_err(laravel::Error::from)
}

fn atomic_copy(source: &Path, destination: &Path) -> laravel::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| laravel::Error::msg("Destination path has no parent"))?;
    fs::create_dir_all(parent).map_err(laravel::Error::from)?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| laravel::Error::msg(error.to_string()))?
        .as_nanos();
    let name = destination
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("payload");
    let temporary = parent.join(format!(".{name}.update-{}-{nonce}", std::process::id()));
    fs::copy(source, &temporary).map_err(laravel::Error::from)?;
    fs::rename(&temporary, destination).map_err(laravel::Error::from)
}

fn digest_file(path: &Path) -> laravel::Result<String> {
    let bytes = fs::read(path).map_err(laravel::Error::from)?;
    Ok(Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn list_regular_files(root: &Path) -> laravel::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    collect_regular_files(root, &mut files)?;
    files.sort();
    Ok(files)
}

fn collect_regular_files(root: &Path, files: &mut Vec<PathBuf>) -> laravel::Result<()> {
    for entry in fs::read_dir(root).map_err(laravel::Error::from)? {
        let entry = entry.map_err(laravel::Error::from)?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(laravel::Error::from)?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            collect_regular_files(&path, files)?;
        } else if metadata.is_file() {
            files.push(path);
        }
    }
    Ok(())
}

fn regular_file(path: &Path) -> laravel::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.is_file() && !metadata.file_type().is_symlink()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(laravel::Error::from(error)),
    }
}

fn path_entry_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn is_ignored_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    IGNORED_NAMES.contains(&name)
        || name.contains(".tmp.")
        || matches!(
            path.extension().and_then(|value| value.to_str()),
            Some("pyc" | "pyo")
        )
}

fn is_retired_payload(path: &Path) -> bool {
    let normalized = path.to_string_lossy().replace('\\', "/");
    RETIRED_PAYLOAD_FILES.contains(&normalized.as_str())
}

fn safe_relative(path: &Path) -> bool {
    !path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn safe_parent_chain(root: &Path, relative: &Path) -> laravel::Result<bool> {
    let mut current = root.to_path_buf();
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Ok(false);
        };
        current.push(name);
        if components.peek().is_none() {
            break;
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Ok(false);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(laravel::Error::from(error)),
        }
    }
    Ok(true)
}

fn ensure_safe_parent_chain(root: &Path, relative: &Path) -> laravel::Result<()> {
    if !safe_relative(relative) || !safe_parent_chain(root, relative)? {
        return Err(laravel::Error::msg(format!(
            "Payload path contains an unsafe parent: {}",
            relative.display()
        )));
    }
    Ok(())
}

struct UpdateLock(PathBuf);

impl UpdateLock {
    fn acquire(path: PathBuf) -> laravel::Result<Self> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    laravel::Error::msg(format!(
                        "Another package update may be running, or a stale lock exists at {}",
                        path.display()
                    ))
                } else {
                    laravel::Error::from(error)
                }
            })?;
        if let Err(error) = file.write_all(std::process::id().to_string().as_bytes()) {
            let _ = fs::remove_file(&path);
            return Err(laravel::Error::from(error));
        }
        if let Err(error) = file.sync_all() {
            let _ = fs::remove_file(&path);
            return Err(laravel::Error::from(error));
        }
        Ok(Self(path))
    }
}

impl Drop for UpdateLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(unix)]
fn set_private_permissions(path: &Path) -> laravel::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(laravel::Error::from)
}

#[cfg(not(unix))]
fn set_private_permissions(_path: &Path) -> laravel::Result<()> {
    Ok(())
}

fn create_private_dir(path: &Path) -> laravel::Result<()> {
    fs::create_dir(path).map_err(laravel::Error::from)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(laravel::Error::from)?;
    }
    Ok(())
}

fn set_script_permissions(path: &Path, relative: &Path) -> laravel::Result<()> {
    let relative = relative.to_string_lossy().replace('\\', "/");
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    if relative.starts_with("scripts/") && matches!(extension, "sh" | "py") {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))
                .map_err(laravel::Error::from)?;
        }
    }
    Ok(())
}
