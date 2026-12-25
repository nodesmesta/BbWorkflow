use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use laravel::console::{Console, command};
use laravel::model::create;
use laravel::time::Timestamp;
use sha2::{Digest, Sha256};

use super::setup::SetupLock;
use crate::models::{Asset, AuditRun, AuditUnit, Protocol, Report, Repository, ScopeSnapshot};

#[command("legacy:inspect")]
pub async fn inspect_legacy_workspace(
    #[arg(long, default_value = "~/.audit")] workspace: PathBuf,
    console: &mut Console,
) -> laravel::Result<()> {
    let workspace = expand_workspace(workspace);
    let protocols_dir = workspace.join("protocols");

    if !protocols_dir.is_dir() {
        console.warn(format!(
            "No protocols directory found at {}",
            protocols_dir.display()
        ));
        return Ok(());
    }
    let mut protocols = fs::read_dir(&protocols_dir)
        .map_err(laravel::Error::from)?
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .collect::<Vec<_>>();
    protocols.sort_by_key(|entry| entry.file_name());

    let mut protocol_count = 0usize;
    let mut manifest_count = 0usize;
    let mut assets_total = 0usize;
    let mut queue_rows_total = 0usize;
    let mut queue_statuses = [0usize; 5];

    for entry in protocols {
        let protocol_dir = entry.path();
        protocol_count += 1;

        let manifest = protocol_dir.join("scope/manifest.json");
        if manifest.is_file() {
            manifest_count += 1;
            assets_total += count_manifest_assets(&manifest)?;
        }

        let queue = protocol_dir.join("audit-queue.tsv");
        if queue.is_file() {
            let (rows, statuses) = count_queue(&queue)?;
            queue_rows_total += rows;
            for (total, count) in queue_statuses.iter_mut().zip(statuses) {
                *total += count;
            }
        }
    }

    console.info(format!("Workspace: {}", workspace.display()));
    console.info(format!(
        "Protocols: {protocol_count} ({manifest_count} with scope manifests)"
    ));
    console.info(format!("Manifest assets: {assets_total}"));
    console.info(format!("Audit units: {queue_rows_total}"));
    console.info(format!(
        "Queue status counts: pending={}, in_progress={}, done={}, blocked={}, skipped={}",
        queue_statuses[0],
        queue_statuses[1],
        queue_statuses[2],
        queue_statuses[3],
        queue_statuses[4]
    ));
    console.info("Inspection is read-only; no legacy files or database records were changed.");

    Ok(())
}

#[command("legacy:import")]
pub async fn import_legacy_workspace(
    #[arg(long, default_value = "~/.audit")] workspace: PathBuf,
    #[arg(long)] protocol_id: Option<String>,
    console: &mut Console,
) -> laravel::Result<()> {
    let workspace = expand_workspace(workspace)
        .canonicalize()
        .map_err(laravel::Error::from)?;
    let state_dir = ensure_regular_directory(&workspace.join("state"), &workspace, "state")?;
    let _import_lock = SetupLock::acquire(state_dir.join(".legacy-import.lock"))?;
    let configured_state_dir = std::env::var("AUDITOR_STATE_DIR")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(|value| expand_workspace(PathBuf::from(value)))
        .unwrap_or_else(|| state_dir.clone());
    if let Err(error) = fs::symlink_metadata(&configured_state_dir) {
        if error.kind() == std::io::ErrorKind::NotFound {
            fs::create_dir_all(&configured_state_dir).map_err(laravel::Error::from)?;
        } else {
            return Err(laravel::Error::from(error));
        }
    }
    let legacy_state_metadata =
        fs::symlink_metadata(&configured_state_dir).map_err(laravel::Error::from)?;
    if legacy_state_metadata.file_type().is_symlink() || !legacy_state_metadata.is_dir() {
        return Err(laravel::Error::msg(format!(
            "Legacy state path must be a regular directory: {}",
            configured_state_dir.display()
        )));
    }
    let _legacy_audit_lock = SetupLock::acquire(configured_state_dir.join(".audit.lock"))?;
    let import_marker = state_dir.join(".legacy-imported-v1");
    if protocol_id.is_none() {
        match fs::symlink_metadata(&import_marker) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                return Err(laravel::Error::msg(format!(
                    "Legacy import marker must be a regular file: {}",
                    import_marker.display()
                )));
            }
            Ok(_) => {
                console.info(format!(
                    "Legacy data was already imported for {}. No database rows or legacy files were changed. Remove {} only after backing up the database if you deliberately need to re-import the legacy snapshot.",
                    workspace.display(),
                    import_marker.display()
                ));
                return Ok(());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(laravel::Error::from(error)),
        }
    }
    let protocols_dir = workspace.join("protocols");
    let protocols_metadata = fs::symlink_metadata(&protocols_dir);
    if !matches!(protocols_metadata, Ok(ref metadata) if metadata.is_dir() && !metadata.file_type().is_symlink())
    {
        return Err(laravel::Error::msg(format!(
            "No regular protocols directory found at {}",
            protocols_dir.display()
        )));
    }
    if !protocols_dir
        .canonicalize()
        .map_err(laravel::Error::from)?
        .starts_with(&workspace)
    {
        return Err(laravel::Error::msg(
            "Protocols directory resolves outside the workspace",
        ));
    }
    if let Some(protocol_id) = protocol_id.as_deref() {
        if !safe_project_id(protocol_id) {
            return Err(laravel::Error::msg(format!(
                "Unsafe protocol ID for targeted scope import: {protocol_id}"
            )));
        }
        let protocol_dir = protocols_dir.join(protocol_id);
        let metadata = fs::symlink_metadata(&protocol_dir).map_err(laravel::Error::from)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(laravel::Error::msg(format!(
                "Target protocol directory is missing or not regular: {}",
                protocol_dir.display()
            )));
        }
        if !regular_file_under(&protocol_dir.join("scope/manifest.json"), &protocol_dir)? {
            return Err(laravel::Error::msg(format!(
                "Target protocol has no regular published scope manifest: {}",
                protocol_dir.display()
            )));
        }
    }
    let active_protocol = fs::read_to_string(workspace.join("state/active-protocol"))
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let targeted_import = protocol_id.is_some();

    let mut directories = fs::read_dir(&protocols_dir)
        .map_err(laravel::Error::from)?
        .map(|entry| entry.map_err(laravel::Error::from))
        .collect::<laravel::Result<Vec<_>>>()?;
    directories.retain(|entry| entry.file_type().is_ok_and(|file_type| file_type.is_dir()));
    if let Some(protocol_id) = protocol_id.as_deref() {
        directories.retain(|entry| entry.file_name() == protocol_id);
        if directories.len() != 1 {
            return Err(laravel::Error::msg(format!(
                "Could not find exactly one protocol directory for {protocol_id}"
            )));
        }
    }
    directories.sort_by_key(|entry| entry.file_name());

    let summary = laravel::db::transaction(async move |_tx| {
        let mut protocols_imported = 0usize;
        let mut assets_imported = 0usize;
        let mut repositories_imported = 0usize;
        let mut units_imported = 0usize;
        let mut reports_imported = 0usize;
        let mut runs_imported = 0usize;
        let mut unmatched_run_artifacts = 0usize;

        for entry in directories {
        let protocol_dir = entry.path();
        let manifest_path = protocol_dir.join("scope/manifest.json");
        if !regular_file_under(&manifest_path, &protocol_dir)? {
            continue;
        }

        let manifest_json = fs::read_to_string(&manifest_path).map_err(laravel::Error::from)?;
        let manifest: serde_json::Value =
            serde_json::from_str(&manifest_json).map_err(|error| {
                laravel::Error::msg(format!(
                    "Invalid manifest {}: {error}",
                    manifest_path.display()
                ))
            })?;
        let folder_id = entry.file_name().to_string_lossy().into_owned();
        let project_id = string_field(&manifest, &["project_id", "protocol_id", "id"])
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| folder_id.clone());
        if !safe_project_id(&project_id) || project_id != folder_id {
            return Err(laravel::Error::msg(format!(
                "Legacy protocol folder {folder_id:?} must match a safe project ID in its scope manifest; no files were changed"
            )));
        }
        let existing_protocol = Protocol::query()
            .filter(Protocol::project_id.eq(project_id.as_str()))
            .first()
            .await?;
        let protocol_status = existing_protocol
            .as_ref()
            .map(|protocol| protocol.status.clone())
            .unwrap_or_else(|| "imported".to_owned());
        let protocol_blocker = existing_protocol
            .as_ref()
            .and_then(|protocol| protocol.blocker.clone());
        let active = if targeted_import && active_protocol.is_none() {
            existing_protocol.as_ref().is_some_and(|protocol| protocol.active)
        } else {
            active_protocol.as_deref() == Some(project_id.as_str())
        };
        let protocol = Protocol::update_or_create(
            Protocol::project_id.eq(project_id.as_str()),
            create!(Protocol {
                project_id: project_id.clone(),
                name: string_field(&manifest, &["protocol_name", "name"])
                    .unwrap_or_else(|| project_id.clone()),
                program_url: string_field(&manifest, &["program_url", "official_program_url"])
                    .unwrap_or_default(),
                scope_url: optional_string_field(&manifest, &["scope_url", "official_scope_url"]),
                status: protocol_status,
                active,
                scope_checked_at: timestamp_field(&manifest, &["checked_at", "retrieved_at"]),
                blocker: protocol_blocker,
                ..
            }),
        )
        .await?;
        protocols_imported += 1;

        let assets = manifest
            .get("assets")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        let asset_count = assets.len();
        let snapshot_hash = sha256(manifest_json.as_bytes());
        let scope_path = relative_path(&protocol_dir, &protocol_dir.join("scope/scope.md"));
        let manifest_relative = relative_path(&protocol_dir, &manifest_path);
        let evidence_json =
            serde_json::to_string(manifest.get("evidence").unwrap_or(&serde_json::Value::Null))
                .map_err(laravel::Error::from)?;
        ScopeSnapshot::first_or_create(
            ScopeSnapshot::protocol_id.eq(protocol.id)
                & ScopeSnapshot::snapshot_hash.eq(snapshot_hash.as_str()),
            create!(ScopeSnapshot {
                protocol_id: protocol.id,
                snapshot_hash,
                status: "imported".to_owned(),
                official_asset_count: integer_field(&manifest, &["official_asset_count"])
                    .unwrap_or(asset_count as i32),
                reconciled_asset_count: integer_field(&manifest, &["reconciled_asset_count"])
                    .unwrap_or(asset_count as i32),
                scope_md_path: scope_path,
                manifest_path: manifest_relative,
                manifest_json: manifest_json.clone(),
                evidence_json,
                checked_at: timestamp_field(&manifest, &["checked_at", "retrieved_at"])
                    .unwrap_or_else(|| laravel::now().timestamp()),
                ..
            }),
        )
        .await?;

        let mut assets_by_official_id = HashMap::new();
        let mut asset_ids = HashSet::new();
        for asset in assets {
            let official_asset_id = string_field(&asset, &["asset_id", "official_asset_id", "id"])
                .ok_or_else(|| laravel::Error::msg("Manifest asset is missing asset_id"))?;
            if !asset_ids.insert(official_asset_id.clone()) {
                return Err(laravel::Error::msg(format!(
                    "Manifest contains duplicate official asset ID {official_asset_id}"
                )));
            }
            let eligible_impacts_json =
                json_field(&asset, &["eligible_impacts", "accepted_impacts", "impacts"])?;
            let exclusions_json = json_field(&asset, &["exclusions", "excluded_impacts"])?;
            let contract_paths_json = json_field(
                &asset,
                &["verified_source_paths", "contract_paths", "source_paths"],
            )?;
            let evidence_json = json_field(&asset, &["evidence", "evidence_urls"])?;
            let row = Asset::update_or_create(
                Asset::protocol_id.eq(protocol.id)
                    & Asset::official_asset_id.eq(official_asset_id.as_str()),
                create!(Asset {
                    protocol_id: protocol.id,
                    official_asset_id: official_asset_id.clone(),
                    name: string_field(&asset, &["name", "asset_name"])
                        .unwrap_or_else(|| official_asset_id.clone()),
                    asset_type: string_field(&asset, &["asset_type", "type", "category"])
                        .unwrap_or_else(|| "unknown".to_owned()),
                    network: optional_string_field(&asset, &["network", "chain", "chain_id"]),
                    address: optional_string_field(&asset, &["address", "contract_address"]),
                    address_role: optional_string_field(&asset, &["address_role"]),
                    implementation_address: optional_string_field(
                        &asset,
                        &["implementation_address"]
                    ),
                    revision: optional_string_field(
                        &asset,
                        &["revision", "commit", "branch", "version"]
                    ),
                    eligible_impacts_json,
                    exclusions_json,
                    repository_url: optional_string_field(&asset, &["repository_url", "repo_url"]),
                    contract_paths_json,
                    source_origin: optional_string_field(&asset, &["source_origin"]),
                    mapping_status: string_field(&asset, &["mapping_status", "status"])
                        .unwrap_or_else(|| "unresolved".to_owned()),
                    evidence_json,
                    blocker: optional_string_field(&asset, &["blocker", "blockers"]),
                    ..
                }),
            )
            .await?;
            assets_by_official_id.insert(official_asset_id, row.id);
            assets_imported += 1;
        }

        let repositories = import_repositories(&protocol_dir)?;
        let mut repositories_by_revision = HashMap::new();
        for repository in repositories {
            let existing_repository = Repository::query()
                .filter(
                    Repository::protocol_id.eq(protocol.id)
                        & Repository::slug.eq(repository.slug.as_str())
                        & Repository::revision.eq(repository.revision.as_str()),
                )
                .first()
                .await?;
            let (status, head, blocker) = if repository.status != "verified" {
                (
                    repository.status.clone(),
                    None::<String>,
                    repository.blocker.clone(),
                )
            } else if let Some(existing) = existing_repository {
                if existing.status == "blocked" {
                    (existing.status, existing.head, existing.blocker)
                } else {
                    ("verified".to_owned(), existing.head, None::<String>)
                }
            } else {
                (
                    repository.status.clone(),
                    None::<String>,
                    repository.blocker.clone(),
                )
            };
            let row = Repository::update_or_create(
                Repository::protocol_id.eq(protocol.id)
                    & Repository::slug.eq(repository.slug.as_str())
                    & Repository::revision.eq(repository.revision.as_str()),
                create!(Repository {
                    protocol_id: protocol.id,
                    slug: repository.slug.clone(),
                    url: repository.url.clone(),
                    requested_revision: repository.requested_revision.clone(),
                    revision: repository.revision.clone(),
                    sparse_paths: repository.sparse_paths.clone(),
                    status,
                    head,
                    blocker,
                    ..
                }),
            )
            .await?;
            repositories_by_revision.insert((repository.slug, repository.revision), row.id);
            repositories_imported += 1;
        }

        units_imported += import_queue(
            &protocol_dir,
            protocol.id,
            &assets_by_official_id,
            &repositories_by_revision,
            &mut reports_imported,
        )
        .await?;

        let (imported, unmatched) = import_legacy_runs(&protocol_dir, protocol.id).await?;
        runs_imported += imported;
        unmatched_run_artifacts += unmatched;
        }

        Ok(ImportSummary {
            protocols_imported,
            assets_imported,
            repositories_imported,
            units_imported,
            reports_imported,
            runs_imported,
            unmatched_run_artifacts,
        })
    })
    .await?;

    if summary.protocols_imported > 0 && protocol_id.is_none() {
        write_atomic_new(
            &import_marker,
            format!(
                "Imported {} protocol(s) into the Rust database.\n",
                summary.protocols_imported
            )
            .as_bytes(),
        )?;
    }

    console.success(format!(
        "Imported {} protocols, {} assets, {} repositories, {} audit units, {} reports, and {} legacy run records.",
        summary.protocols_imported,
        summary.assets_imported,
        summary.repositories_imported,
        summary.units_imported,
        summary.reports_imported,
        summary.runs_imported
    ));
    if summary.unmatched_run_artifacts > 0 {
        console.warn(format!(
            "Skipped {} run artifact directories whose unit could not be matched unambiguously; the files remain untouched.",
            summary.unmatched_run_artifacts
        ));
    }
    console.info("Legacy files were read only and remain unchanged.");

    Ok(())
}

struct ImportSummary {
    protocols_imported: usize,
    assets_imported: usize,
    repositories_imported: usize,
    units_imported: usize,
    reports_imported: usize,
    runs_imported: usize,
    unmatched_run_artifacts: usize,
}

fn expand_workspace(path: PathBuf) -> PathBuf {
    if path == Path::new("~") {
        return std::env::var_os("HOME").map(PathBuf::from).unwrap_or(path);
    }

    if let Some(relative) = path.to_str().and_then(|value| value.strip_prefix("~/")) {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(relative);
        }
    }

    path
}

fn count_manifest_assets(path: &Path) -> laravel::Result<usize> {
    let contents = fs::read_to_string(path).map_err(laravel::Error::from)?;
    let manifest: serde_json::Value = serde_json::from_str(&contents).map_err(|error| {
        laravel::Error::msg(format!("Invalid manifest {}: {error}", path.display()))
    })?;

    Ok(manifest
        .get("assets")
        .and_then(serde_json::Value::as_array)
        .map_or(0, Vec::len))
}

fn count_queue(path: &Path) -> laravel::Result<(usize, [usize; 5])> {
    let contents = fs::read_to_string(path).map_err(laravel::Error::from)?;
    let mut lines = contents.lines();
    let Some(header) = lines.next() else {
        return Ok((0, [0; 5]));
    };

    let headers = header.split('\t').collect::<Vec<_>>();
    let status_column = headers.iter().position(|field| *field == "status");
    let mut rows = 0usize;
    let mut statuses = [0usize; 5];

    for line in lines.filter(|line| !line.trim().is_empty()) {
        rows += 1;
        if let Some(status) = status_column.and_then(|index| line.split('\t').nth(index)) {
            let count_index = match status.trim() {
                "pending" => Some(0),
                "in_progress" => Some(1),
                "done" => Some(2),
                "blocked" => Some(3),
                "skipped" => Some(4),
                _ => None,
            };
            if let Some(index) = count_index {
                statuses[index] += 1;
            }
        }
    }

    Ok((rows, statuses))
}

#[derive(Debug)]
struct LegacyRepository {
    slug: String,
    url: String,
    requested_revision: String,
    revision: String,
    sparse_paths: String,
    status: String,
    blocker: Option<String>,
}

fn import_repositories(protocol_dir: &Path) -> laravel::Result<Vec<LegacyRepository>> {
    let path = protocol_dir.join("scope/repos.tsv");
    if !regular_file_under(&path, protocol_dir)? {
        return Ok(Vec::new());
    }

    let contents = fs::read_to_string(path).map_err(laravel::Error::from)?;
    let mut lines = contents.lines();
    let Some(header) = lines.next() else {
        return Ok(Vec::new());
    };
    let headers = header.split('\t').collect::<Vec<_>>();
    let column = |name: &str| headers.iter().position(|field| *field == name);
    let (Some(slug_column), Some(url_column), Some(revision_column)) =
        (column("slug"), column("url"), column("revision"))
    else {
        return Err(laravel::Error::msg(
            "scope/repos.tsv has an unexpected header",
        ));
    };
    let sparse_column = column("sparse_paths");
    let status_column = column("status");
    let mut pinned_commits = HashMap::new();
    let lock_path = protocol_dir.join("scope/repos.lock.tsv");
    if regular_file_under(&lock_path, protocol_dir)? {
        let lock_contents = fs::read_to_string(lock_path).map_err(laravel::Error::from)?;
        for line in lock_contents.lines().filter(|line| !line.trim().is_empty()) {
            let fields = line.split('\t').collect::<Vec<_>>();
            if fields.len() >= 3 {
                let slug = fields[0].trim().to_owned();
                if pinned_commits
                    .insert(slug.clone(), fields[2].trim().to_owned())
                    .is_some()
                {
                    return Err(laravel::Error::msg(format!(
                        "scope/repos.lock.tsv contains duplicate repository slug {slug}"
                    )));
                }
            }
        }
    }
    let mut repositories = Vec::new();
    let mut repository_keys = std::collections::HashSet::new();

    for line in lines.filter(|line| !line.trim().is_empty()) {
        let fields = line.split('\t').collect::<Vec<_>>();
        let field = |index: usize| fields.get(index).copied().unwrap_or("").trim();
        let slug = field(slug_column).to_owned();
        let url = field(url_column).to_owned();
        let requested_revision = field(revision_column).to_owned();
        let source_status = status_column.map(field).unwrap_or("verified").to_owned();
        if !["verified", "partial", "unresolved"].contains(&source_status.as_str()) {
            return Err(laravel::Error::msg(format!(
                "scope/repos.tsv contains an invalid mapping status: {source_status}"
            )));
        }
        if slug.is_empty() || url.is_empty() {
            return Err(laravel::Error::msg(
                "scope/repos.tsv contains a row missing slug or url",
            ));
        }
        if source_status == "verified" && requested_revision.is_empty() {
            return Err(laravel::Error::msg(format!(
                "Verified repository {slug} is missing its requested revision"
            )));
        }
        if !valid_repo_slug(&slug) {
            return Err(laravel::Error::msg(format!(
                "scope/repos.tsv contains an unsafe repository slug: {slug}"
            )));
        }
        let pinned = if is_commit_hash(&requested_revision) {
            Some(requested_revision.clone())
        } else {
            pinned_commits.get(&slug).cloned()
        };
        let pin_is_immutable = pinned.as_deref().is_some_and(is_commit_hash);
        let revision = pinned.unwrap_or_else(|| requested_revision.clone());
        if !repository_keys.insert((slug.clone(), revision.clone())) {
            return Err(laravel::Error::msg(format!(
                "scope/repos.tsv contains a duplicate pinned repository: {slug}@{revision}"
            )));
        }
        repositories.push(LegacyRepository {
            slug,
            url,
            requested_revision,
            revision,
            sparse_paths: sparse_column.map(field).unwrap_or("").to_owned(),
            status: if source_status == "verified" && pin_is_immutable {
                "verified".to_owned()
            } else {
                "unresolved".to_owned()
            },
            blocker: if !pin_is_immutable {
                Some("No immutable commit was found for this repository in scope/repos.lock.tsv; the unit cannot run until it is pinned.".to_owned())
            } else if source_status != "verified" {
                Some(format!("Legacy repository mapping status is {source_status}, not verified."))
            } else {
                None
            },
        });
    }

    Ok(repositories)
}

async fn import_queue(
    protocol_dir: &Path,
    protocol_id: i64,
    assets: &HashMap<String, i64>,
    repositories: &HashMap<(String, String), i64>,
    reports_imported: &mut usize,
) -> laravel::Result<usize> {
    let path = protocol_dir.join("audit-queue.tsv");
    if !regular_file_under(&path, protocol_dir)? {
        return Ok(0);
    }

    let contents = fs::read_to_string(&path).map_err(laravel::Error::from)?;
    let mut lines = contents.lines();
    let Some(header) = lines.next() else {
        return Ok(0);
    };
    let headers = header.split('\t').collect::<Vec<_>>();
    let column = |name: &str| headers.iter().position(|field| *field == name);
    let required = [
        "unit_id",
        "asset_id",
        "repo_slug",
        "commit",
        "contract_path",
    ];
    let columns = required
        .iter()
        .map(|name| {
            column(name)
                .ok_or_else(|| laravel::Error::msg(format!("audit-queue.tsv is missing {name}")))
        })
        .collect::<laravel::Result<Vec<_>>>()?;
    let optional = |name: &str| column(name);
    let (Some(priority_column), Some(status_column), Some(attempts_column)) = (
        optional("priority"),
        optional("status"),
        optional("attempts"),
    ) else {
        return Err(laravel::Error::msg(
            "audit-queue.tsv is missing priority, status, or attempts",
        ));
    };
    let queue_lines = lines.collect::<Vec<_>>();
    let mut database_unit_ids = std::collections::HashSet::new();
    let mut legacy_unit_ids = std::collections::HashSet::new();
    let mut targets = std::collections::HashSet::new();
    let mut report_paths = std::collections::HashSet::new();
    for (index, line) in queue_lines.iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let fields = line.split('\t').collect::<Vec<_>>();
        let field = |column: usize| fields.get(column).copied().unwrap_or("").trim();
        let legacy_unit_id = field(columns[0]);
        let asset_id = field(columns[1]);
        let repo_slug = field(columns[2]);
        let commit = field(columns[3]);
        let contract_path = field(columns[4]);
        let status = field(status_column);
        let row_number = index + 2;
        if [
            legacy_unit_id,
            asset_id,
            repo_slug,
            commit,
            contract_path,
            status,
        ]
        .iter()
        .any(|value| value.is_empty())
        {
            return Err(laravel::Error::msg(format!(
                "audit-queue.tsv line {row_number} is missing a required unit field"
            )));
        }
        if !["pending", "in_progress", "done", "blocked", "skipped"].contains(&status) {
            return Err(laravel::Error::msg(format!(
                "audit-queue.tsv line {row_number} has invalid status {status}"
            )));
        }
        let database_unit_id = format!("{legacy_unit_id}@{commit}");
        if !legacy_unit_ids.insert(legacy_unit_id) {
            return Err(laravel::Error::msg(format!(
                "audit-queue.tsv line {row_number} duplicates legacy unit ID {legacy_unit_id}"
            )));
        }
        if !database_unit_ids.insert(database_unit_id.clone()) {
            return Err(laravel::Error::msg(format!(
                "audit-queue.tsv line {row_number} duplicates database unit {database_unit_id}"
            )));
        }
        if !targets.insert((repo_slug, commit, contract_path)) {
            return Err(laravel::Error::msg(format!(
                "audit-queue.tsv line {row_number} duplicates an audit target"
            )));
        }
        let report_path = optional("report_path").map(field).unwrap_or("");
        if !report_path.is_empty() && !report_paths.insert(report_path) {
            return Err(laravel::Error::msg(format!(
                "audit-queue.tsv line {row_number} duplicates report path {report_path}"
            )));
        }
    }
    let mut imported = 0usize;

    for line in queue_lines
        .into_iter()
        .filter(|line| !line.trim().is_empty())
    {
        let fields = line.split('\t').collect::<Vec<_>>();
        let field = |index: usize| fields.get(index).copied().unwrap_or("").trim();
        let [
            unit_id_column,
            asset_id_column,
            repo_slug_column,
            commit_column,
            contract_path_column,
        ] = columns.as_slice()
        else {
            return Err(laravel::Error::msg("audit-queue.tsv has an invalid header"));
        };
        let legacy_unit_id = field(*unit_id_column).to_owned();
        let official_asset_id = field(*asset_id_column).to_owned();
        let repo_slug = field(*repo_slug_column).to_owned();
        let commit = field(*commit_column).to_owned();
        let contract_path = field(*contract_path_column).to_owned();
        let asset_id = assets.get(&official_asset_id).copied().ok_or_else(|| {
            laravel::Error::msg(format!(
                "Queue unit {legacy_unit_id} references unimported asset {official_asset_id}"
            ))
        })?;
        let repository_id = repositories
            .get(&(repo_slug.clone(), commit.clone()))
            .copied()
            .ok_or_else(|| laravel::Error::msg(format!(
                "Queue unit {legacy_unit_id} references unimported repository {repo_slug} at {commit}"
            )))?;
        let current_status = field(status_column);
        let mut status = match current_status {
            "pending" | "in_progress" | "done" | "blocked" | "skipped" => current_status.to_owned(),
            _ => "blocked".to_owned(),
        };
        let mut report_path = optional("report_path")
            .map(field)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let report_file = report_path.as_deref().map(|value| protocol_dir.join(value));
        let report_is_valid = report_path.as_deref().is_some_and(|value| {
            let required_prefix = format!("reports/{official_asset_id}/{commit}/");
            let report_path = Path::new(value);
            value.starts_with(&required_prefix)
                && !report_path.is_absolute()
                && report_path
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
                && report_file.as_ref().is_some_and(|file| {
                    fs::symlink_metadata(file).is_ok_and(|metadata| {
                        metadata.is_file() && !metadata.file_type().is_symlink()
                    }) && file
                        .canonicalize()
                        .ok()
                        .zip(protocol_dir.canonicalize().ok())
                        .is_some_and(|(file, root)| file.starts_with(root))
                })
        });
        let mut blocker = optional("blocker")
            .map(field)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        if status == "done" && !report_is_valid {
            status = "blocked".to_owned();
            blocker = Some("Legacy row was marked done, but its report is missing or outside the expected asset/commit path.".to_owned());
        }
        let database_unit_id = format!("{legacy_unit_id}@{commit}");
        let existing_unit = AuditUnit::query()
            .filter(AuditUnit::unit_id.eq(database_unit_id.as_str()))
            .first()
            .await?;
        let (status_source, attempts, active_workflow_id) = if let Some(existing) =
            existing_unit.as_ref()
            && existing.status_source == "laravel"
        {
            status = existing.status.clone();
            report_path = existing.report_path.clone();
            blocker = existing.blocker.clone();
            (
                existing.status_source.clone(),
                existing.attempts,
                existing.active_workflow_id.clone(),
            )
        } else {
            (
                "legacy".to_owned(),
                field(attempts_column).parse().unwrap_or(0),
                None,
            )
        };
        let unit = AuditUnit::update_or_create(
            AuditUnit::unit_id.eq(database_unit_id.as_str()),
            create!(AuditUnit {
                unit_id: database_unit_id,
                legacy_unit_id: Some(legacy_unit_id),
                protocol_id,
                asset_id,
                repository_id,
                commit: commit.clone(),
                contract_path,
                contract_name: optional("contract_name")
                    .map(field)
                    .unwrap_or("")
                    .to_owned(),
                priority: field(priority_column).parse().unwrap_or(0),
                status,
                status_source,
                attempts,
                active_workflow_id,
                report_path: report_path.clone(),
                blocker,
                ..
            }),
        )
        .await?;
        imported += 1;

        if report_is_valid {
            if let (Some(report_path), Some(report_file)) = (report_path, report_file) {
                let bytes = fs::read(&report_file).map_err(laravel::Error::from)?;
                let digest = sha256(&bytes);
                let index_file = report_file.parent().map(|parent| parent.join("index.md"));
                let relative_index = index_file
                    .as_deref()
                    .filter(|file| file.is_file())
                    .map(|file| relative_path(protocol_dir, file))
                    .unwrap_or_else(|| report_path.clone());
                Report::first_or_create(
                    Report::audit_unit_id.eq(unit.id) & Report::sha256.eq(digest.as_str()),
                    create!(Report {
                        audit_unit_id: unit.id,
                        report_path: report_path.clone(),
                        index_path: relative_index,
                        sha256: digest,
                        status: "imported".to_owned(),
                        result: None,
                        finding_count: 0,
                        lead_count: 0,
                        max_severity: None,
                        schema_version: None,
                        created_at: laravel::now(),
                        ..
                    }),
                )
                .await?;
                *reports_imported += 1;
            }
        }
    }

    Ok(imported)
}

async fn import_legacy_runs(
    protocol_dir: &Path,
    protocol_id: i64,
) -> laravel::Result<(usize, usize)> {
    let runs_dir = protocol_dir.join("runs");
    match fs::symlink_metadata(&runs_dir) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(laravel::Error::msg(format!(
                "Legacy runs directory must be a regular directory: {}",
                runs_dir.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(error) => return Err(laravel::Error::from(error)),
    }
    let units = AuditUnit::query()
        .filter(AuditUnit::protocol_id.eq(protocol_id))
        .get()
        .await?;
    let rust_workflow_ids = AuditRun::query()
        .get()
        .await?
        .into_iter()
        .filter_map(|run| run.workflow_run_id)
        .collect::<HashSet<_>>();
    let mut unit_matches: HashMap<String, Vec<(i64, i32)>> = HashMap::new();
    let mut attempts_by_unit = HashMap::new();
    for unit in units {
        attempts_by_unit.insert(unit.id, unit.attempts);
        unit_matches
            .entry(unit.unit_id.clone())
            .or_default()
            .push((unit.id, unit.attempts));
        if let Some(legacy_id) = unit.legacy_unit_id {
            unit_matches
                .entry(legacy_id)
                .or_default()
                .push((unit.id, unit.attempts));
        }
    }

    let mut run_dirs = fs::read_dir(&runs_dir)
        .map_err(laravel::Error::from)?
        .map(|entry| entry.map_err(laravel::Error::from))
        .collect::<laravel::Result<Vec<_>>>()?;
    run_dirs.retain(|entry| entry.file_type().is_ok_and(|file_type| file_type.is_dir()));
    run_dirs.sort_by_key(|entry| entry.file_name());
    let mut artifacts = Vec::new();
    let mut unmatched = 0usize;
    for run_entry in run_dirs {
        let run_name = run_entry.file_name().to_string_lossy().into_owned();
        // Targeted scope imports can run after Rust auditing has started. Do not
        // reinterpret those workflow-owned folders as legacy attempts.
        if rust_workflow_ids.contains(&run_name) {
            continue;
        }
        let run_dir = run_entry.path();
        let metadata = fs::symlink_metadata(&run_dir).map_err(laravel::Error::from)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            continue;
        }
        let mut unit_dirs = fs::read_dir(&run_dir)
            .map_err(laravel::Error::from)?
            .map(|entry| entry.map_err(laravel::Error::from))
            .collect::<laravel::Result<Vec<_>>>()?;
        unit_dirs.retain(|entry| entry.file_type().is_ok_and(|file_type| file_type.is_dir()));
        unit_dirs.sort_by_key(|entry| entry.file_name());
        for unit_entry in unit_dirs {
            let unit_dir = unit_entry.path();
            let unit_metadata = fs::symlink_metadata(&unit_dir).map_err(laravel::Error::from)?;
            if unit_metadata.file_type().is_symlink() || !unit_metadata.is_dir() {
                continue;
            }
            let dirname = unit_entry.file_name().to_string_lossy().into_owned();
            let normalized = dirname.strip_prefix("unit-").unwrap_or(&dirname);
            let Some(candidates) = unit_matches.get(normalized) else {
                unmatched += 1;
                continue;
            };
            let unique_ids = candidates
                .iter()
                .map(|(id, _)| *id)
                .collect::<std::collections::HashSet<_>>();
            if unique_ids.len() != 1 {
                unmatched += 1;
                continue;
            }
            let Some(audit_unit_id) = unique_ids.iter().next().copied() else {
                unmatched += 1;
                continue;
            };
            artifacts.push((run_name.clone(), dirname, unit_dir, audit_unit_id));
        }
    }
    artifacts.sort_by(|left, right| (&left.0, &left.1).cmp(&(&right.0, &right.1)));

    let total_by_unit = artifacts.iter().fold(HashMap::new(), |mut counts, item| {
        *counts.entry(item.3).or_insert(0usize) += 1;
        counts
    });
    let mut ordinal_by_unit = HashMap::new();
    let mut imported = 0usize;
    for (run_name, dirname, unit_dir, audit_unit_id) in artifacts {
        let ordinal = ordinal_by_unit.entry(audit_unit_id).or_insert(0i32);
        *ordinal += 1;
        let total = total_by_unit.get(&audit_unit_id).copied().unwrap_or(1) as i32;
        let prior_attempts = attempts_by_unit
            .get(&audit_unit_id)
            .copied()
            .unwrap_or(total);
        let attempt = (prior_attempts - total + *ordinal).max(1);
        let exit_code = fs::read_to_string(unit_dir.join("exit-status.txt"))
            .ok()
            .and_then(|value| value.trim().parse::<i32>().ok());
        let run_id = format!("legacy:{}:{}:{}", protocol_id, run_name, dirname);
        let now = laravel::now();
        let relative_run_path = relative_path(protocol_dir, &unit_dir);
        AuditRun::first_or_create(
            AuditRun::run_id.eq(run_id.as_str()),
            create!(AuditRun {
                run_id,
                audit_unit_id,
                workflow_run_id: None::<String>,
                attempt,
                status: "imported".to_owned(),
                phase: "legacy".to_owned(),
                run_path: relative_run_path,
                codex_exit_code: exit_code,
                error: Some("Legacy artifacts imported; the attempt ordinal is inferred from run-folder order, and exact per-attempt status and timestamps were not recorded by the legacy runner.".to_owned()),
                started_at: now.clone(),
                finished_at: exit_code.map(|_| now.clone()),
                created_at: now,
                ..
            }),
        )
        .await?;
        imported += 1;
    }

    Ok((imported, unmatched))
}

fn string_field(value: &serde_json::Value, names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        value.get(*name).and_then(|value| match value {
            serde_json::Value::String(text) => Some(text.clone()),
            serde_json::Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
    })
}

fn optional_string_field(value: &serde_json::Value, names: &[&str]) -> Option<String> {
    string_field(value, names).filter(|text| !text.is_empty())
}

fn integer_field(value: &serde_json::Value, names: &[&str]) -> Option<i32> {
    names
        .iter()
        .find_map(|name| value.get(*name).and_then(serde_json::Value::as_i64))
        .map(|number| number as i32)
}

fn timestamp_field(value: &serde_json::Value, names: &[&str]) -> Option<Timestamp> {
    names.iter().find_map(|name| {
        value
            .get(*name)
            .and_then(serde_json::Value::as_str)
            .and_then(|value| value.parse::<Timestamp>().ok())
    })
}

fn json_field(value: &serde_json::Value, names: &[&str]) -> laravel::Result<String> {
    let field = names
        .iter()
        .find_map(|name| value.get(*name))
        .unwrap_or(&serde_json::Value::Null);
    serde_json::to_string(field).map_err(laravel::Error::from)
}

fn relative_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn ensure_regular_directory(path: &Path, root: &Path, label: &str) -> laravel::Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(laravel::Error::msg(format!(
                "{} path must be a regular directory: {}",
                label,
                path.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => match fs::create_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(laravel::Error::from(error)),
        },
        Err(error) => return Err(laravel::Error::from(error)),
    }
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

fn regular_file_if_present(path: &Path) -> laravel::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            Err(laravel::Error::msg(format!(
                "Legacy input must be a regular file: {}",
                path.display()
            )))
        }
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(laravel::Error::from(error)),
    }
}

fn regular_file_under(path: &Path, root: &Path) -> laravel::Result<bool> {
    if !regular_file_if_present(path)? {
        return Ok(false);
    }
    let canonical = path.canonicalize().map_err(laravel::Error::from)?;
    let canonical_root = root.canonicalize().map_err(laravel::Error::from)?;
    if !canonical.starts_with(&canonical_root) {
        return Err(laravel::Error::msg(format!(
            "Legacy input {} resolves outside protocol directory {}",
            path.display(),
            canonical_root.display()
        )));
    }
    Ok(true)
}

fn write_atomic_new(path: &Path, contents: &[u8]) -> laravel::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| laravel::Error::msg("Import marker has no parent directory"))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| laravel::Error::msg("Import marker has an invalid filename"))?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(laravel::Error::from)?
        .as_nanos();
    let temporary = parent.join(format!(".{name}.{}.{}.tmp", std::process::id(), nonce));
    let mut file = fs::OpenOptions::new()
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
    let result = fs::hard_link(&temporary, path).map_err(|error| {
        laravel::Error::msg(format!(
            "Could not create import marker without replacing an existing entry: {error}"
        ))
    });
    let _ = fs::remove_file(&temporary);
    result
}

fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn safe_project_id(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
        && value
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_alphanumeric())
}

fn valid_repo_slug(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
        && value
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_alphanumeric())
}

fn is_commit_hash(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::import_repositories;
    use std::fs;
    use std::path::PathBuf;

    struct TempProtocol(PathBuf);

    impl TempProtocol {
        fn new(repositories_tsv: &str) -> Self {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock should be after the Unix epoch")
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "bbworkflow-repository-import-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir_all(root.join("scope")).expect("create temp protocol scope");
            fs::write(root.join("scope/repos.tsv"), repositories_tsv)
                .expect("write temp repository table");
            Self(root)
        }
    }

    impl Drop for TempProtocol {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn imports_partial_repository_without_revision_as_unresolved() {
        let protocol = TempProtocol::new(
            "slug\turl\trevision\tsparse_paths\tstatus\nexample\thttps://github.com/example/contracts\t\t\tpartial\n",
        );

        let repositories = import_repositories(&protocol.0).expect("import partial repository");

        assert_eq!(repositories.len(), 1);
        assert_eq!(repositories[0].slug, "example");
        assert_eq!(repositories[0].requested_revision, "");
        assert_eq!(repositories[0].revision, "");
        assert_eq!(repositories[0].status, "unresolved");
        assert!(repositories[0].blocker.is_some());
    }

    #[test]
    fn rejects_verified_repository_without_revision() {
        let protocol = TempProtocol::new(
            "slug\turl\trevision\tsparse_paths\tstatus\nexample\thttps://github.com/example/contracts\t\t\tverified\n",
        );

        let result = import_repositories(&protocol.0);

        assert!(result.is_err());
    }
}
