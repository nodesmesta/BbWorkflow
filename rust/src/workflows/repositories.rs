use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use laravel::model::update;
use laravel::process::Process;
use laravel::queue::Queueable;
use laravel::workflow::{Run, workflow};
use serde::{Deserialize, Serialize};

use crate::models::{AuditUnit, Protocol, Repository};

#[derive(Queueable)]
pub struct PrepareRepositoriesWorkflow {
    pub protocol_id: i64,
    pub workspace: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct RepositoryTarget {
    pub(crate) id: i64,
    pub(crate) slug: String,
    pub(crate) url: String,
    pub(crate) revision: String,
    pub(crate) sparse_paths: String,
}

#[workflow(name = "immunefy.prepare-repositories")]
impl PrepareRepositoriesWorkflow {
    async fn handle(self, run: &Run) -> laravel::Result<()> {
        let _config_lock = crate::console::setup::runtime_config_read_lock(&self.workspace)?;
        let workflow_id = run.id().to_string();
        run.set_attribute("protocol_id", self.protocol_id.to_string());
        let plan = run
            .step(
                "snapshot-verified-repositories",
                repository_plan(self.protocol_id),
            )
            .await?;
        let project_id = run
            .step(
                "load-protocol-project-id",
                load_protocol_project_id(self.protocol_id),
            )
            .await?;
        run.step(
            "mark-preparing-repositories",
            claim_repository_preparation(self.protocol_id, &workflow_id),
        )
        .await?;

        for repository in plan {
            run.set_attribute("phase", format!("repository:{}", repository.slug));
            run.step(
                format!("prepare-repository:{}", repository.id),
                prepare_repository(
                    repository,
                    &self.workspace,
                    &project_id,
                    run.id().to_string(),
                ),
            )
            .await?;
        }

        run.step(
            "write-verified-pin-lock",
            write_pin_lock(self.protocol_id, &self.workspace, &project_id),
        )
        .await?;

        run.step(
            "mark-repositories-ready",
            mark_repositories_ready(self.protocol_id, &workflow_id),
        )
        .await?;
        Ok(())
    }

    async fn failed(self, error: &laravel::Error) {
        tracing::error!(protocol_id = self.protocol_id, %error, "Repository preparation failed");
    }
}

async fn load_protocol_project_id(protocol_id: i64) -> laravel::Result<String> {
    let protocol = Protocol::find_or_fail(protocol_id).await?;
    if !safe_segment(&protocol.project_id) {
        return Err(laravel::Error::msg(
            "Protocol ID is not a safe workspace directory name",
        ));
    }
    Ok(protocol.project_id)
}

pub(crate) async fn write_pin_lock(
    protocol_id: i64,
    workspace: &str,
    project_id: &str,
) -> laravel::Result<()> {
    if !safe_segment(project_id) {
        return Err(laravel::Error::msg(
            "Protocol ID is not a safe path segment",
        ));
    }
    let repositories = Repository::query()
        .filter(Repository::protocol_id.eq(protocol_id) & Repository::status.eq("verified"))
        .order_by(Repository::slug.asc())
        .get()
        .await?;
    let workspace_root = PathBuf::from(workspace)
        .canonicalize()
        .map_err(laravel::Error::from)?;
    let protocol_dir = canonical_directory_inside(
        &workspace_root.join("protocols").join(project_id),
        &workspace_root,
        "protocol",
    )?;
    let scope_path = protocol_dir.join("scope");
    if !path_entry_exists(&scope_path) {
        fs::create_dir(&scope_path).map_err(laravel::Error::from)?;
    }
    let scope_dir = canonical_directory_inside(&scope_path, &protocol_dir, "scope")?;
    let destination = scope_dir.join("repos.lock.tsv");
    if path_entry_exists(&destination) {
        let metadata = fs::symlink_metadata(&destination).map_err(laravel::Error::from)?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(laravel::Error::msg(format!(
                "Repository pin lock must be a regular file: {}",
                destination.display()
            )));
        }
    }
    let mut content = String::new();
    for repository in repositories {
        if let Some(head) = repository.head.as_deref()
            && head == repository.revision
        {
            content.push_str(&format!(
                "{}\t{}\t{}\n",
                repository.slug, repository.url, head
            ));
        }
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(laravel::Error::from)?
        .as_nanos();
    let temp = scope_dir.join(format!(
        ".repos.lock.tsv.{}-{nonce}.tmp",
        std::process::id()
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(laravel::Error::from)?;
    if let Err(error) = file
        .write_all(content.as_bytes())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        let _ = fs::remove_file(&temp);
        return Err(laravel::Error::from(error));
    }
    fs::rename(temp, destination).map_err(laravel::Error::from)?;
    Ok(())
}

async fn claim_repository_preparation(protocol_id: i64, workflow_id: &str) -> laravel::Result<()> {
    let workflow_id = workflow_id.to_owned();
    laravel::db::transaction(async move |_tx| {
        let mut protocol = Protocol::find_or_fail(protocol_id).await?;
        let active_units = AuditUnit::query()
            .filter(
                AuditUnit::protocol_id.eq(protocol_id)
                    & AuditUnit::status.eq("in_progress"),
            )
            .get()
            .await?;
        if !active_units.is_empty() {
            return Err(laravel::Error::msg(format!(
                "Protocol {} has {} in-progress audit unit(s); resume or resolve them before preparing repositories",
                protocol.project_id,
                active_units.len()
            )));
        }
        if protocol
            .preparation_workflow_id
            .as_deref()
            .is_some_and(|active_id| active_id != workflow_id)
        {
            return Err(laravel::Error::msg(format!(
                "Protocol {} already has another preparation workflow in progress",
                protocol.project_id
            )));
        }
        if matches!(
            protocol.status.as_str(),
            "preparing_scope" | "preparation_blocked"
        ) {
            return Err(laravel::Error::msg(format!(
                "Protocol {} must finish scope preparation before repository preparation",
                protocol.project_id
            )));
        }
        if !matches!(
            protocol.status.as_str(),
            "imported"
                | "scope_prepared"
                | "repositories_ready"
                | "repository_preparation_blocked"
                | "preparing_repositories"
        ) {
            return Err(laravel::Error::msg(format!(
                "Protocol {} has no imported or prepared scope (status: {})",
                protocol.project_id, protocol.status
            )));
        }
        update!(protocol {
            status: "preparing_repositories".to_owned(),
            blocker: None::<String>,
            preparation_workflow_id: Some(workflow_id)
        })
        .await?;
        Ok(())
    })
    .await?;
    Ok(())
}

async fn mark_repositories_ready(protocol_id: i64, workflow_id: &str) -> laravel::Result<()> {
    let workflow_id = workflow_id.to_owned();
    laravel::db::transaction(async move |_tx| {
        let mut protocol = Protocol::find_or_fail(protocol_id).await?;
        let owned_by_run =
            protocol.preparation_workflow_id.as_deref() == Some(workflow_id.as_str());
        if protocol.status != "preparing_repositories" || !owned_by_run {
            return Err(laravel::Error::msg(format!(
                "Protocol {} left repository preparation before it could be marked ready",
                protocol.project_id
            )));
        }
        update!(protocol {
            status: "repositories_ready".to_owned(),
            blocker: None::<String>,
            preparation_workflow_id: None::<String>
        })
        .await?;
        Ok(())
    })
    .await?;
    Ok(())
}

pub(crate) async fn repository_plan(protocol_id: i64) -> laravel::Result<Vec<RepositoryTarget>> {
    Repository::query()
        .filter(
            Repository::protocol_id.eq(protocol_id)
                & (Repository::status.eq("verified") | Repository::status.eq("blocked")),
        )
        .order_by(Repository::slug.asc())
        .get()
        .await
        .map(|repositories| {
            repositories
                .into_iter()
                .map(|repository| RepositoryTarget {
                    id: repository.id,
                    slug: repository.slug,
                    url: repository.url,
                    revision: repository.revision,
                    sparse_paths: repository.sparse_paths,
                })
                .collect()
        })
}

pub(crate) async fn prepare_repository(
    target: RepositoryTarget,
    workspace: &str,
    project_id: &str,
    workflow_id: String,
) -> laravel::Result<String> {
    let result = prepare_repository_filesystem(&target, workspace, project_id, &workflow_id).await;
    match result {
        Ok(head) => {
            if let Some(mut repository) = Repository::find(target.id).await? {
                update!(repository {
                    head: Some(head.clone()),
                    status: "verified".to_owned(),
                    blocker: None::<String>
                })
                .await?;
            }
            Ok(head)
        }
        Err(error) => {
            if let Some(mut repository) = Repository::find(target.id).await? {
                update!(repository {
                    status: "blocked".to_owned(),
                    blocker: Some(error.to_string())
                })
                .await?;
            }
            Err(error)
        }
    }
}

async fn prepare_repository_filesystem(
    target: &RepositoryTarget,
    workspace: &str,
    project_id: &str,
    workflow_id: &str,
) -> laravel::Result<String> {
    if !safe_segment(project_id) || !safe_segment(&target.slug) || !is_commit_hash(&target.revision)
    {
        return Err(laravel::Error::msg(
            "Protocol ID, repository slug, or pinned revision is invalid",
        ));
    }
    let workspace_root = PathBuf::from(workspace)
        .canonicalize()
        .map_err(laravel::Error::from)?;
    let protocol_dir = workspace_root.join("protocols").join(project_id);
    let protocol_dir = canonical_directory_inside(&protocol_dir, &workspace_root, "protocol")?;
    let repositories_path = protocol_dir.join("repos");
    if !path_entry_exists(&repositories_path) {
        fs::create_dir(&repositories_path).map_err(laravel::Error::from)?;
    }
    let repositories_dir =
        canonical_directory_inside(&repositories_path, &protocol_dir, "repositories")?;
    let target_dir = repositories_dir.join(&target.slug);
    let stage_dir = repositories_dir.join(format!(".{}.prepare-{}", target.slug, workflow_id));
    let is_source_snapshot = target.url.starts_with("sources/");
    let url = resolve_repository_url(&target.url, &protocol_dir, is_source_snapshot)?;

    if path_entry_exists(&target_dir) {
        let canonical_target =
            canonical_directory_inside(&target_dir, &repositories_dir, "repository checkout")?;
        if !canonical_target.join(".git").exists() {
            return Err(laravel::Error::msg(format!(
                "Existing repository path is not a Git checkout: {}",
                target_dir.display()
            )));
        }
        verify_checkout_root(&canonical_target, &workspace_root).await?;
        let origin = git_output(&target_dir, &["config", "--get", "remote.origin.url"]).await?;
        if origin != url {
            return Err(laravel::Error::msg(format!(
                "Repository origin mismatch for {}: expected {}, found {}",
                target.slug, url, origin
            )));
        }
        let dirty = git_output(
            &target_dir,
            &["status", "--porcelain", "--untracked-files=normal"],
        )
        .await?;
        if !dirty.is_empty() {
            return Err(laravel::Error::msg(format!(
                "Repository has local changes; refusing to move its checkout: {}",
                target_dir.display()
            )));
        }
        git_success(
            &target_dir,
            &["fetch", "--filter=blob:none", "--prune", "origin"],
        )
        .await?;
        checkout_and_sparse(&target_dir, target).await?;
        if !is_source_snapshot {
            prepare_submodules(&target_dir).await?;
        }
        return verify_head(&target_dir, &target.revision).await;
    }

    if path_entry_exists(&stage_dir) {
        let canonical_stage =
            canonical_directory_inside(&stage_dir, &repositories_dir, "repository staging")?;
        if !canonical_stage.join(".git").exists() {
            fs::remove_dir_all(&canonical_stage).map_err(laravel::Error::from)?;
        }
    }
    if !path_entry_exists(&stage_dir) {
        fs::create_dir(&stage_dir).map_err(laravel::Error::from)?;
        let canonical_stage =
            canonical_directory_inside(&stage_dir, &repositories_dir, "repository staging")?;
        let clone = Process::new([
            "git",
            "clone",
            "--filter=blob:none",
            "--no-checkout",
            "--",
            &url,
            &canonical_stage.to_string_lossy(),
        ])
        .timeout(std::time::Duration::from_secs(30 * 60))
        .run()
        .await?;
        clone.ensure_successful()?;
    }
    let canonical_stage =
        canonical_directory_inside(&stage_dir, &repositories_dir, "repository staging")?;
    if !canonical_stage.join(".git").exists() {
        return Err(laravel::Error::msg(format!(
            "Repository staging path is incomplete: {}",
            stage_dir.display()
        )));
    }
    verify_checkout_root(&canonical_stage, &workspace_root).await?;
    let staged_origin =
        git_output(&canonical_stage, &["config", "--get", "remote.origin.url"]).await?;
    if staged_origin != url {
        return Err(laravel::Error::msg(format!(
            "Repository staging origin mismatch for {}",
            target.slug
        )));
    }
    checkout_and_sparse(&canonical_stage, target).await?;
    if !is_source_snapshot {
        prepare_submodules(&canonical_stage).await?;
    }
    let head = verify_head(&canonical_stage, &target.revision).await?;
    if path_entry_exists(&target_dir) {
        return Err(laravel::Error::msg(format!(
            "Repository checkout appeared during preparation; refusing to replace it: {}",
            target_dir.display()
        )));
    }
    fs::rename(&canonical_stage, &target_dir).map_err(laravel::Error::from)?;
    Ok(head)
}

async fn prepare_submodules(path: &Path) -> laravel::Result<()> {
    if std::env::var("AUDITOR_PREPARE_SUBMODULES").as_deref() == Ok("1")
        && path.join(".gitmodules").is_file()
    {
        git_success(
            path,
            &[
                "submodule",
                "update",
                "--init",
                "--recursive",
                "--depth",
                "1",
            ],
        )
        .await?;
    }
    Ok(())
}

async fn checkout_and_sparse(path: &Path, target: &RepositoryTarget) -> laravel::Result<()> {
    if !target.sparse_paths.trim().is_empty() {
        let paths = target
            .sparse_paths
            .split(',')
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .collect::<Vec<_>>();
        if paths.iter().any(|path| !safe_relative_path(path)) {
            return Err(laravel::Error::msg(
                "Sparse checkout contains an unsafe path",
            ));
        }
        git_success(path, &["sparse-checkout", "init", "--no-cone"]).await?;
        let mut args = vec!["sparse-checkout", "set", "--no-cone"];
        args.extend(paths);
        git_success(path, &args).await?;
    } else {
        let _ = git_output(path, &["sparse-checkout", "disable"]).await;
    }
    git_success(path, &["checkout", "--detach", "--quiet", &target.revision]).await
}

async fn verify_head(path: &Path, expected: &str) -> laravel::Result<String> {
    let head = git_output(path, &["rev-parse", "HEAD"]).await?;
    if head != expected {
        return Err(laravel::Error::msg(format!(
            "Repository HEAD mismatch: expected {expected}, found {head}"
        )));
    }
    Ok(head)
}

async fn git_success(path: &Path, arguments: &[&str]) -> laravel::Result<()> {
    let mut args = vec![
        "git".to_owned(),
        "-C".to_owned(),
        path.to_string_lossy().into_owned(),
    ];
    args.extend(arguments.iter().map(|argument| (*argument).to_owned()));
    let result = Process::new(args)
        .timeout(std::time::Duration::from_secs(30 * 60))
        .run()
        .await?;
    result.ensure_successful()?;
    Ok(())
}

async fn git_output(path: &Path, arguments: &[&str]) -> laravel::Result<String> {
    let mut args = vec![
        "git".to_owned(),
        "-C".to_owned(),
        path.to_string_lossy().into_owned(),
    ];
    args.extend(arguments.iter().map(|argument| (*argument).to_owned()));
    let result = Process::new(args).run().await?.ensure_successful()?;
    Ok(result.output().trim().to_owned())
}

fn resolve_repository_url(
    url: &str,
    protocol_dir: &Path,
    is_source_snapshot: bool,
) -> laravel::Result<String> {
    if url.trim() != url || url.is_empty() || url.chars().any(char::is_whitespace) {
        return Err(laravel::Error::msg(
            "Repository URL is empty or contains whitespace",
        ));
    }
    if is_source_snapshot {
        let relative = Path::new(url);
        if !safe_relative_path(url) || !url.starts_with("sources/") {
            return Err(laravel::Error::msg(
                "Verified source snapshot path must stay under sources/",
            ));
        }
        let sources_path = protocol_dir.join("sources");
        let sources_metadata = fs::symlink_metadata(&sources_path).map_err(|error| {
            laravel::Error::msg(format!(
                "Verified source snapshot directory is missing: {error}"
            ))
        })?;
        if sources_metadata.file_type().is_symlink() || !sources_metadata.is_dir() {
            return Err(laravel::Error::msg(
                "Protocol sources path must be a regular directory",
            ));
        }
        let sources_root = sources_path.canonicalize().map_err(laravel::Error::from)?;
        if !sources_root.starts_with(protocol_dir) {
            return Err(laravel::Error::msg(
                "Protocol sources directory resolves outside the protocol workspace",
            ));
        }
        let snapshot = protocol_dir
            .join(relative)
            .canonicalize()
            .map_err(|error| {
                laravel::Error::msg(format!("Verified source snapshot is missing: {error}"))
            })?;
        if !snapshot.starts_with(&sources_root) || !snapshot.is_dir() {
            return Err(laravel::Error::msg(
                "Verified source snapshot resolves outside the protocol sources directory",
            ));
        }
        return Ok(snapshot.to_string_lossy().into_owned());
    }

    let scp_style_remote = url.split_once(':').is_some_and(|(host, path)| {
        host.contains('@') && !host.starts_with('-') && !path.starts_with('/') && !path.is_empty()
    });
    let secure_remote = ["https://", "ssh://"].iter().any(|scheme| {
        url.strip_prefix(scheme)
            .is_some_and(|authority| !authority.is_empty() && !authority.starts_with('/'))
    });
    if secure_remote || scp_style_remote {
        Ok(url.to_owned())
    } else {
        Err(laravel::Error::msg(
            "Repository URL must use HTTPS, SSH, or a verified sources/ snapshot path",
        ))
    }
}

fn path_entry_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn canonical_directory_inside(path: &Path, root: &Path, label: &str) -> laravel::Result<PathBuf> {
    let metadata = fs::symlink_metadata(path).map_err(laravel::Error::from)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(laravel::Error::msg(format!(
            "{} path must be a regular directory: {}",
            label,
            path.display()
        )));
    }
    let canonical = path.canonicalize().map_err(laravel::Error::from)?;
    let canonical_root = root.canonicalize().map_err(laravel::Error::from)?;
    if !canonical.starts_with(&canonical_root) {
        return Err(laravel::Error::msg(format!(
            "{} path resolves outside {}: {}",
            label,
            canonical_root.display(),
            canonical.display()
        )));
    }
    Ok(canonical)
}

async fn verify_checkout_root(path: &Path, workspace: &Path) -> laravel::Result<()> {
    let top = git_output(path, &["rev-parse", "--show-toplevel"]).await?;
    let top = PathBuf::from(top)
        .canonicalize()
        .map_err(laravel::Error::from)?;
    if top != path.canonicalize().map_err(laravel::Error::from)? {
        return Err(laravel::Error::msg(format!(
            "Git checkout root does not match repository path: {}",
            path.display()
        )));
    }
    let git_dir = git_output(path, &["rev-parse", "--absolute-git-dir"]).await?;
    let git_dir = PathBuf::from(git_dir)
        .canonicalize()
        .map_err(laravel::Error::from)?;
    let workspace = workspace.canonicalize().map_err(laravel::Error::from)?;
    if !git_dir.starts_with(&workspace) {
        return Err(laravel::Error::msg(format!(
            "Git metadata resolves outside the workspace: {}",
            git_dir.display()
        )));
    }
    Ok(())
}

fn safe_segment(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
        && value
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_alphanumeric())
}

fn safe_relative_path(value: &str) -> bool {
    let path = Path::new(value);
    !path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
        && !value.contains(['*', '?', '[', ']', '!'])
}

fn is_commit_hash(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
