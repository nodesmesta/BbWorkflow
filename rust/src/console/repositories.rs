use laravel::console::{Console, command};
use laravel::workflow::Started;

use crate::models::Protocol;
use crate::workflows::repositories::PrepareRepositoriesWorkflow;

#[command("repositories:prepare")]
pub async fn prepare_repositories(
    protocol_id: i64,
    #[arg(long, default_value = "~/.audit")] workspace: String,
    console: &mut Console,
) -> laravel::Result<()> {
    let protocol = Protocol::find_or_fail(protocol_id).await?;
    let started = PrepareRepositoriesWorkflow {
        protocol_id: protocol.id,
        workspace: expand_workspace(workspace).to_string_lossy().into_owned(),
    }
    .start()
    .attribute("protocol_id", protocol.id.to_string())
    .unique(format!("prepare-repositories:{}", protocol.id))
    .await?;

    match started {
        Started::Existing(run_id) => console.info(format!(
            "Repository preparation for {} is already running as workflow {}.",
            protocol.project_id, run_id
        )),
        Started::New(run_id) => console.success(format!(
            "Started repository preparation for {} as workflow {}.",
            protocol.project_id, run_id
        )),
        Started::Pending(run_id) => console.info(format!(
            "Repository preparation {} will start after the current transaction commits.",
            run_id
        )),
        _ => console.info(format!(
            "Repository preparation for {} was submitted.",
            protocol.project_id
        )),
    }
    Ok(())
}

fn expand_workspace(value: String) -> std::path::PathBuf {
    if value == "~" {
        return std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| value.into());
    }
    if let Some(relative) = value.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return std::path::PathBuf::from(home).join(relative);
        }
    }
    value.into()
}
