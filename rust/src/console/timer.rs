use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use laravel::console::{Console, command};

use super::setup::load_shell_environment;

#[command("timer:enable")]
pub async fn enable_timer(
    #[arg(long)] workspace: PathBuf,
    #[arg(long)] node: PathBuf,
    #[arg(long)] cli: PathBuf,
    console: &mut Console,
) -> laravel::Result<()> {
    let workspace = absolute(&workspace)?;
    let auditor = workspace.join(".auditor");
    let config = auditor.join("config.env");
    if !config.is_file() {
        return Err(laravel::Error::msg(format!(
            "Runtime configuration is missing; run setup:runtime first: {}",
            config.display()
        )));
    }
    let env = load_shell_environment(&config)?;
    let default_path = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
    let service_path = match env.get("PATH").filter(|value| !value.trim().is_empty()) {
        Some(path) => {
            let absolute_entries = std::env::split_paths(path)
                .filter(|entry| entry.is_absolute())
                .collect::<Vec<_>>();
            if absolute_entries.is_empty() {
                default_path.to_owned()
            } else {
                std::env::join_paths(absolute_entries)
                    .map_err(|error| laravel::Error::msg(format!("Invalid PATH: {error}")))?
                    .into_string()
                    .map_err(|_| laravel::Error::msg("PATH is not valid UTF-8"))?
            }
        }
        None => default_path.to_owned(),
    };
    if service_path.contains('\n') || service_path.contains('\r') {
        return Err(laravel::Error::msg(
            "PATH contains a newline and cannot be written safely to the systemd unit",
        ));
    }
    let audit_home = env
        .get("AUDIT_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or(workspace);
    if !is_executable(&node) || !cli.is_file() {
        return Err(laravel::Error::msg(
            "Could not locate the bbWorkflow CLI runtime; install the package and run `bbWorkflow start`.",
        ));
    }
    let systemctl = resolve_executable("systemctl", &env)
        .ok_or_else(|| laravel::Error::msg("systemctl is required to enable the user timer"))?;

    let legacy_timer = "immunefi-background-audit.timer";
    let legacy_service = "immunefi-background-audit.service";
    if systemctl_user(&systemctl, &["is-enabled", "--quiet", legacy_timer], &env)
        || systemctl_user(&systemctl, &["is-active", "--quiet", legacy_timer], &env)
        || systemctl_user(&systemctl, &["is-active", "--quiet", legacy_service], &env)
    {
        return Err(laravel::Error::msg(format!(
            "Legacy audit unit is still enabled or active ({legacy_timer} / {legacy_service}). Disable and stop it before enabling the workspace timer."
        )));
    }

    let xdg = env
        .get("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env.get("HOME")
                .map(|home| PathBuf::from(home).join(".config"))
        })
        .ok_or_else(|| {
            laravel::Error::msg("HOME or XDG_CONFIG_HOME must be set for the systemd user timer")
        })?;
    let unit_dir = xdg.join("systemd/user");
    fs::create_dir_all(&unit_dir).map_err(laravel::Error::from)?;
    let service = unit_dir.join("immunefy-audit.service");
    let timer = unit_dir.join("immunefy-audit.timer");
    let service_text = service_unit_text(
        &audit_home,
        &service_path,
        &config,
        &node,
        &cli,
    );
    let timer_text = "[Unit]\nDescription=Run the next Immunefy audit after the previous run finishes\n\n[Timer]\nOnBootSec=5min\nOnUnitInactiveSec=5min\nUnit=immunefy-audit.service\n\n[Install]\nWantedBy=timers.target\n";
    let existing_service = read_optional(&service)?;
    let existing_timer = read_optional(&timer)?;
    let service_matches = existing_service.as_deref() == Some(service_text.as_bytes());
    let service_is_managed = existing_service.as_deref().is_some_and(|actual| {
        std::str::from_utf8(actual)
            .ok()
            .is_some_and(|contents| {
                is_managed_service_unit(
                    contents,
                    &audit_home.to_string_lossy(),
                    &config.to_string_lossy(),
                    &node.to_string_lossy(),
                    &cli.to_string_lossy(),
                )
            })
    });
    if existing_service.is_some() && !service_matches && !service_is_managed {
        return Err(laravel::Error::msg(format!(
            "Existing user unit differs from this workspace configuration: {}",
            service.display()
        )));
    }
    if existing_timer
        .as_deref()
        .is_some_and(|actual| actual != timer_text.as_bytes())
    {
        return Err(laravel::Error::msg(format!(
            "Existing user unit differs from this workspace configuration: {}",
            timer.display()
        )));
    }

    if service_is_managed && !service_matches {
        if systemctl_user(&systemctl, &["is-active", "--quiet", "immunefy-audit.service"], &env) {
            return Err(laravel::Error::msg(
                "The current audit service is still running; retry `bbWorkflow start` after it finishes so its unit can be upgraded safely.",
            ));
        }
        if systemctl_user(&systemctl, &["is-active", "--quiet", "immunefy-audit.timer"], &env)
            || systemctl_user(&systemctl, &["is-enabled", "--quiet", "immunefy-audit.timer"], &env)
        {
            run_systemctl(
                &systemctl,
                &["disable", "--now", "immunefy-audit.timer"],
                &env,
            )?;
        }
        replace_existing_unit(&service, service_text.as_bytes())?;
    } else if existing_service.is_none() {
        create_new_unit(&service, service_text.as_bytes())?;
    }
    if existing_timer.is_none() {
        create_new_unit(&timer, timer_text.as_bytes())?;
    }

    run_systemctl(&systemctl, &["daemon-reload"], &env)?;
    run_systemctl(
        &systemctl,
        &["enable", "--now", "immunefy-audit.timer"],
        &env,
    )?;
    if !systemctl_user(
        &systemctl,
        &["is-active", "--quiet", "immunefy-audit.timer"],
        &env,
    ) {
        return Err(laravel::Error::msg(
            "Timer did not become active; inspect immunefy-audit.timer with systemctl --user status.",
        ));
    }
    console.success(format!(
        "Enabled workspace timer for {}",
        audit_home.display()
    ));
    Ok(())
}

#[command("timer:disable")]
pub async fn disable_timer(
    #[arg(long)] workspace: PathBuf,
    #[arg(long)] node: PathBuf,
    #[arg(long)] cli: PathBuf,
    console: &mut Console,
) -> laravel::Result<()> {
    let workspace = absolute(&workspace)?;
    let config = workspace.join(".auditor/config.env");
    let env = load_shell_environment(&config)?;
    let systemctl = resolve_executable("systemctl", &env)
        .ok_or_else(|| laravel::Error::msg("systemctl is required to stop the user timer"))?;

    let timer_active = systemctl_user(
        &systemctl,
        &["is-active", "--quiet", "immunefy-audit.timer"],
        &env,
    );
    let timer_enabled = systemctl_user(
        &systemctl,
        &["is-enabled", "--quiet", "immunefy-audit.timer"],
        &env,
    );
    if timer_active || timer_enabled {
        run_systemctl(
            &systemctl,
            &["disable", "--now", "immunefy-audit.timer"],
            &env,
        )?;
    }
    run_systemctl(&systemctl, &["daemon-reload"], &env)?;
    console.success(format!(
        "Stopped workspace timer for {}; any active audit run will finish without scheduling another",
        workspace.display()
    ));
    let _ = (node, cli);
    Ok(())
}

const SERVICE_TIMEOUT: &str = "8h";

fn service_unit_text(
    audit_home: &Path,
    service_path: &str,
    config: &Path,
    node: &Path,
    cli: &Path,
) -> String {
    format!(
        "[Unit]\nDescription=Run the next scoped Immunefy audit\n\n[Service]\nType=oneshot\nEnvironment=\"AUDIT_HOME={}\"\nEnvironment=\"PATH={}\"\nEnvironmentFile={}\nExecStart=\"{}\" \"{}\" run --workspace \"{}\"\nTimeoutStartSec={SERVICE_TIMEOUT}\n",
        systemd_escape(&audit_home.to_string_lossy()),
        systemd_escape(service_path),
        systemd_path_escape(&config.to_string_lossy()),
        systemd_escape(&node.to_string_lossy()),
        systemd_escape(&cli.to_string_lossy()),
        systemd_escape(&audit_home.to_string_lossy()),
    )
}

fn is_managed_service_unit(
    contents: &str,
    audit_home: &str,
    config: &str,
    node: &str,
    cli: &str,
) -> bool {
    let escaped_home = systemd_escape(audit_home);
    let expected_audit_home = format!("Environment=\"AUDIT_HOME={escaped_home}\"");
    let expected_exec_start = format!(
        "ExecStart=\"{}\" \"{}\" run --workspace \"{}\"",
        systemd_escape(node),
        systemd_escape(cli),
        escaped_home
    );
    let escaped_config = systemd_path_escape(config);
    let expected_config = format!("EnvironmentFile={escaped_config}");
    let expected_quoted_config = format!("EnvironmentFile=\"{escaped_config}\"");
    let expected_working_directory = format!("WorkingDirectory=\"{escaped_home}\"");
    let mut saw_description = false;
    let mut saw_type = false;
    let mut saw_audit_home = false;
    let mut saw_exec_start = false;
    let mut saw_config = false;
    let mut saw_timeout = false;
    for raw in contents.lines() {
        let line = raw.trim_end_matches('\r');
        if line.is_empty() || line == "[Unit]" || line == "[Service]" {
            continue;
        }
        if line == "Description=Run the next scoped Immunefy audit" {
            saw_description = true;
            continue;
        }
        if line == "Type=oneshot" {
            saw_type = true;
            continue;
        }
        if line == expected_working_directory {
            continue;
        }
        if line == expected_audit_home {
            saw_audit_home = true;
            continue;
        }
        if line.starts_with("Environment=\"PATH=") && line.ends_with('"') {
            continue;
        }
        if line == expected_exec_start {
            saw_exec_start = true;
            continue;
        }
        if line == expected_config || line == expected_quoted_config {
            saw_config = true;
            continue;
        }
        if let Some(value) = line.strip_prefix("TimeoutStartSec=") {
            if value == "4h" || value == SERVICE_TIMEOUT {
                saw_timeout = true;
                continue;
            }
            return false;
        }
        return false;
    }
    saw_description
        && saw_type
        && saw_audit_home
        && saw_exec_start
        && saw_config
        && saw_timeout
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

fn systemctl_user(systemctl: &Path, args: &[&str], env: &BTreeMap<String, String>) -> bool {
    Command::new(systemctl)
        .arg("--user")
        .args(args)
        .envs(env)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn run_systemctl(
    systemctl: &Path,
    args: &[&str],
    env: &BTreeMap<String, String>,
) -> laravel::Result<()> {
    let status = Command::new(systemctl)
        .arg("--user")
        .args(args)
        .envs(env)
        .status()
        .map_err(|error| laravel::Error::msg(format!("Could not start systemctl: {error}")))?;
    if !status.success() {
        return Err(laravel::Error::msg(format!(
            "systemctl --user {} failed with status {}",
            args.join(" "),
            status.code().unwrap_or(1)
        )));
    }
    Ok(())
}

fn systemd_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
}

fn systemd_path_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace(' ', "\\ ")
        .replace('%', "%%")
}

fn create_new_unit(destination: &Path, contents: &[u8]) -> laravel::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| laravel::Error::msg("Systemd unit path has no parent"))?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| laravel::Error::msg(error.to_string()))?
        .as_nanos();
    let name = destination
        .file_name()
        .ok_or_else(|| laravel::Error::msg("Systemd unit path has no file name"))?
        .to_string_lossy();
    let temporary = parent.join(format!(".{name}.{}.{}", std::process::id(), nonce));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(laravel::Error::from)?;
        file.write_all(contents).map_err(laravel::Error::from)?;
        file.sync_all().map_err(laravel::Error::from)?;
        fs::hard_link(&temporary, destination).map_err(|error| {
            laravel::Error::msg(format!(
                "Refusing to overwrite user unit {}: {error}",
                destination.display()
            ))
        })?;
        Ok(())
    })();
    let _ = fs::remove_file(&temporary);
    result
}

fn replace_existing_unit(destination: &Path, contents: &[u8]) -> laravel::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| laravel::Error::msg("Systemd unit path has no parent"))?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| laravel::Error::msg(error.to_string()))?
        .as_nanos();
    let name = destination
        .file_name()
        .ok_or_else(|| laravel::Error::msg("Systemd unit path has no file name"))?
        .to_string_lossy();
    let temporary = parent.join(format!(".{name}.{}.{}", std::process::id(), nonce));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(laravel::Error::from)?;
        file.write_all(contents).map_err(laravel::Error::from)?;
        file.sync_all().map_err(laravel::Error::from)?;
        fs::rename(&temporary, destination).map_err(laravel::Error::from)
    })();
    let _ = fs::remove_file(&temporary);
    result
}

fn read_optional(path: &Path) -> laravel::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(laravel::Error::from(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::{is_managed_service_unit, service_unit_text, SERVICE_TIMEOUT};
    use std::path::Path;

    const AUDIT_HOME: &str = "/home/tester/.audit";
    const CONFIG: &str = "/home/tester/.audit/.auditor/config.env";
    const NODE: &str = "/usr/bin/node";
    const CLI: &str = "/usr/lib/node_modules/bbworkflow/bin/cli.js";

    fn managed(contents: &str) -> bool {
        is_managed_service_unit(contents, AUDIT_HOME, CONFIG, NODE, CLI)
    }

    #[test]
    fn generated_unit_uses_the_audit_timeout_and_is_managed() {
        let text = service_unit_text(
            Path::new(AUDIT_HOME),
            "/usr/local/bin:/usr/bin",
            Path::new(CONFIG),
            Path::new(NODE),
            Path::new(CLI),
        );
        assert!(text.contains(&format!("TimeoutStartSec={SERVICE_TIMEOUT}")));
        assert!(managed(&text));
    }

    #[test]
    fn legacy_managed_units_with_old_timeout_and_path_are_upgradeable() {
        for working_directory in ["", "WorkingDirectory=\"/home/tester/.audit\"\n"] {
            let unit = format!(
                "[Unit]\nDescription=Run the next scoped Immunefy audit\n\n[Service]\nType=oneshot\n{working_directory}Environment=\"AUDIT_HOME={AUDIT_HOME}\"\nEnvironment=\"PATH=/old/path:/usr/bin\"\nEnvironmentFile={CONFIG}\nExecStart=\"{NODE}\" \"{CLI}\" run --workspace \"{AUDIT_HOME}\"\nTimeoutStartSec=4h\n"
            );
            assert!(managed(&unit), "{unit}");
        }
        let quoted = format!(
            "[Unit]\nDescription=Run the next scoped Immunefy audit\n\n[Service]\nType=oneshot\nWorkingDirectory=\"{AUDIT_HOME}\"\nEnvironment=\"AUDIT_HOME={AUDIT_HOME}\"\nEnvironment=\"PATH=/usr/bin\"\nEnvironmentFile=\"{CONFIG}\"\nExecStart=\"{NODE}\" \"{CLI}\" run --workspace \"{AUDIT_HOME}\"\nTimeoutStartSec=4h\n"
        );
        assert!(managed(&quoted));
    }

    #[test]
    fn user_customized_units_are_not_overwritten() {
        let base = format!(
            "[Unit]\nDescription=Run the next scoped Immunefy audit\n\n[Service]\nType=oneshot\nEnvironment=\"AUDIT_HOME={AUDIT_HOME}\"\nEnvironment=\"PATH=/usr/bin\"\nEnvironmentFile={CONFIG}\nExecStart=\"{NODE}\" \"{CLI}\" run --workspace \"{AUDIT_HOME}\"\nTimeoutStartSec=4h\n"
        );
        assert!(!managed(&format!("{base}Nice=10\n")));
        assert!(!managed(&base.replace(NODE, "/opt/custom/node")));
        assert!(!managed(&base.replace("TimeoutStartSec=4h", "TimeoutStartSec=30min")));
    }
}
