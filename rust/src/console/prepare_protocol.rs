use laravel::console::{Console, command};
use laravel::workflow::Started;

use crate::models::Protocol;
use crate::workflows::protocol_preparation::PrepareProtocolWorkflow;

#[command("protocol:prepare")]
pub async fn prepare_protocol(
    protocol_id: i64,
    #[arg(long, default_value = "~/.audit")] workspace: String,
    console: &mut Console,
) -> laravel::Result<()> {
    let protocol = Protocol::find_or_fail(protocol_id).await?;
    if !protocol.active {
        return Err(laravel::Error::msg(format!(
            "Protocol {} must be active before preparation",
            protocol.project_id
        )));
    }
    let started = PrepareProtocolWorkflow {
        protocol_id: protocol.id,
        workspace: expand_workspace(workspace).to_string_lossy().into_owned(),
    }
    .start()
    .attribute("protocol_id", protocol.id.to_string())
    .unique(format!("prepare-protocol:{}", protocol.id))
    .await?;

    match started {
        Started::Existing(run_id) => console.info(format!(
            "Protocol {} is already being prepared as workflow {}.",
            protocol.project_id, run_id
        )),
        Started::New(run_id) => console.success(format!(
            "Started scope preparation for {} as workflow {}.",
            protocol.project_id, run_id
        )),
        Started::Pending(run_id) => console.info(format!(
            "Protocol preparation {} will start after the current transaction commits.",
            run_id
        )),
        _ => console.info(format!(
            "Protocol {} was submitted for preparation.",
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
