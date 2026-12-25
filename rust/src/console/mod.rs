mod audit;
mod findings;
mod inspire;
mod knowledge;
mod legacy;
pub(crate) mod mcp_probe;
mod orchestrator;
mod package;
mod prepare_protocol;
mod protocols;
mod register;
mod repositories;
pub(crate) mod setup;
mod timer;

use laravel::schedule::{self, Schedule};

#[schedule::tasks]
fn schedule(schedule: &mut Schedule) {
    schedule.command("inspire").hourly();
    schedule.command("immunefy:run-next").every_five_minutes();
    schedule.command("workflow:recover").every_five_minutes();
}
