use laravel::console::{Console, command};
use laravel::workflow::Started;

use crate::workflows::discovery::DiscoverProtocolWorkflow;

#[command("protocol:discover")]
pub async fn discover_protocol(console: &mut Console) -> laravel::Result<()> {
    let workspace = std::env::var("AUDIT_HOME").unwrap_or_else(|_| "~/.audit".to_owned());
    let workspace = expand_workspace(workspace).to_string_lossy().into_owned();
    let started = DiscoverProtocolWorkflow { workspace }
        .start()
        .unique("immunefy:protocol-discovery")
        .await?;

    match started {
        Started::Existing(run_id) => console.info(format!(
            "Protocol discovery is already running as workflow {run_id}."
        )),
        Started::New(run_id) => {
            console.success(format!("Started protocol discovery as workflow {run_id}."))
        }
        Started::Pending(run_id) => console.info(format!(
            "Protocol discovery {run_id} will start after the current transaction commits."
        )),
        _ => console.info("Protocol discovery was submitted."),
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
