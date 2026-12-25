use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use laravel::console::{Console, command};
use laravel::model::{create, update};
use sha2::{Digest, Sha256};

use crate::models::{AuditUnit, Finding, Protocol, Report};

const TRIAGE_STATUSES: [&str; 5] = ["new", "reviewed", "accepted", "rejected", "submitted"];
const SEVERITIES: [&str; 4] = ["critical", "high", "medium", "low"];

#[command("findings:list")]
pub async fn list_findings(
    #[arg(long)] protocol_id: Option<i64>,
    #[arg(long)] kind: Option<String>,
    #[arg(long)] severity: Option<String>,
    #[arg(long)] triage_status: Option<String>,
    console: &mut Console,
) -> laravel::Result<()> {
    if let Some(protocol_id) = protocol_id {
        Protocol::find_or_fail(protocol_id).await?;
    }
    if let Some(kind) = kind.as_deref()
        && !["finding", "lead", "out_of_scope"].contains(&kind)
    {
        return Err(laravel::Error::msg(format!("Unknown finding kind: {kind}")));
    }
    if let Some(severity) = severity.as_deref()
        && !SEVERITIES.contains(&severity)
    {
        return Err(laravel::Error::msg(format!(
            "Unknown severity: {severity}"
        )));
    }
    if let Some(status) = triage_status.as_deref()
        && !TRIAGE_STATUSES.contains(&status)
    {
        return Err(laravel::Error::msg(format!(
            "Unknown triage status: {status}"
        )));
    }
    let mut query = Finding::query();
    if let Some(protocol_id) = protocol_id {
        query = query.filter(Finding::protocol_id.eq(protocol_id));
    }
    if let Some(kind) = kind {
        query = query.filter(Finding::kind.eq(kind));
    }
    if let Some(severity) = severity {
        query = query.filter(Finding::severity.eq(severity));
    }
    if let Some(status) = triage_status {
        query = query.filter(Finding::triage_status.eq(status));
    }
    let findings = query
        .order_by(Finding::protocol_id.asc())
        .order_by(Finding::severity.asc())
        .order_by(Finding::id.asc())
        .get()
        .await?;
    let units = AuditUnit::query().get().await?;
    let unit_names = units
        .into_iter()
        .map(|unit| (unit.id, unit.unit_id))
        .collect::<HashMap<_, _>>();

    console.line("DB_ID\tUNIT_ID\tKIND\tSEVERITY\tTRIAGE\tCONF\tKEY\tTITLE\tCONTRACT");
    for finding in findings {
        let unit = unit_names
            .get(&finding.audit_unit_id)
            .map(String::as_str)
            .unwrap_or("-");
        console.line(format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            finding.id,
            unit,
            finding.kind,
            finding.severity.as_deref().unwrap_or("-"),
            finding.triage_status,
            finding
                .confidence
                .map(|value| value.to_string())
                .unwrap_or_else(|| "-".to_owned()),
            finding.finding_key,
            finding.title.replace(['\t', '\n'], " "),
            finding.contract_path,
        ));
    }
    Ok(())
}

#[command("findings:summary")]
pub async fn summarize_findings(
    #[arg(long)] protocol_id: Option<i64>,
    console: &mut Console,
) -> laravel::Result<()> {
    if let Some(protocol_id) = protocol_id {
        Protocol::find_or_fail(protocol_id).await?;
    }
    let mut query = Finding::query();
    if let Some(protocol_id) = protocol_id {
        query = query.filter(Finding::protocol_id.eq(protocol_id));
    }
    let findings = query.get().await?;

    let mut kinds: HashMap<String, usize> = HashMap::new();
    let mut severities: HashMap<String, usize> = HashMap::new();
    let mut triage: HashMap<String, usize> = HashMap::new();
    let mut dedup_groups: HashMap<String, Vec<&Finding>> = HashMap::new();
    for finding in &findings {
        *kinds.entry(finding.kind.clone()).or_default() += 1;
        if let Some(severity) = &finding.severity {
            *severities.entry(severity.clone()).or_default() += 1;
        }
        *triage.entry(finding.triage_status.clone()).or_default() += 1;
        if let Some(key) = &finding.dedup_key {
            dedup_groups.entry(key.clone()).or_default().push(finding);
        }
    }
    console.line(format!("Findings: {}", findings.len()));
    console.line("By kind:");
    for kind in ["finding", "lead", "out_of_scope"] {
        console.line(format!("  {kind}: {}", kinds.get(kind).copied().unwrap_or(0)));
    }
    console.line("By severity:");
    for severity in SEVERITIES {
        console.line(format!(
            "  {severity}: {}",
            severities.get(severity).copied().unwrap_or(0)
        ));
    }
    console.line("By triage status:");
    for status in TRIAGE_STATUSES {
        console.line(format!(
            "  {status}: {}",
            triage.get(status).copied().unwrap_or(0)
        ));
    }
    let mut duplicates = dedup_groups
        .into_iter()
        .filter(|(_, items)| items.len() > 1)
        .collect::<Vec<_>>();
    duplicates.sort_by(|left, right| left.0.cmp(&right.0));
    console.line(format!("Duplicate dedup_key groups: {}", duplicates.len()));
    for (key, items) in duplicates {
        console.line(format!("  {key} ({} occurrences):", items.len()));
        for item in items {
            console.line(format!(
                "    - DB_ID={} unit_db={} {} {}",
                item.id,
                item.audit_unit_id,
                item.kind,
                item.title.replace(['\t', '\n'], " ")
            ));
        }
    }
    Ok(())
}

#[command("findings:triage")]
pub async fn triage_finding(
    finding_id: i64,
    #[arg(long)] status: String,
    #[arg(long)] note: Option<String>,
    console: &mut Console,
) -> laravel::Result<()> {
    if !TRIAGE_STATUSES.contains(&status.as_str()) {
        return Err(laravel::Error::msg(format!(
            "Unknown triage status: {status} (expected one of {})",
            TRIAGE_STATUSES.join(", ")
        )));
    }
    if let Some(note) = note.as_deref()
        && note.len() > 4000
    {
        return Err(laravel::Error::msg(
            "The triage note must be 4000 bytes or fewer",
        ));
    }
    let finding = Finding::find_or_fail(finding_id).await?;
    let title = finding.title.clone();
    let note = note.map(|value| value.trim().to_owned());
    let status_value = status.clone();
    laravel::db::transaction(async move |_tx| {
        let mut finding = Finding::find_or_fail(finding_id).await?;
        update!(finding {
            triage_status: status,
            triage_note: note,
            triaged_at: Some(laravel::now())
        })
        .await?;
        Ok(())
    })
    .await?;
    console.success(format!(
        "Finding {finding_id} ({title}) marked as {status_value}."
    ));
    Ok(())
}

#[derive(Clone, Debug)]
struct BackfillCandidate {
    title: String,
    confidence: i64,
    summary: String,
}

#[command("findings:backfill")]
pub async fn backfill_legacy_reports(
    #[arg(long, default_value = "~/.audit")] workspace: PathBuf,
    #[arg(long)] protocol_id: Option<i64>,
    #[arg(long)] dry_run: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let workspace = expand_workspace(workspace)?;
    if let Some(protocol_id) = protocol_id {
        Protocol::find_or_fail(protocol_id).await?;
    }
    let reports = Report::query().get().await?;
    let units = AuditUnit::query().get().await?;
    let protocols = Protocol::query().get().await?;
    let unit_map = units
        .into_iter()
        .map(|unit| (unit.id, unit))
        .collect::<HashMap<_, _>>();
    let protocol_map = protocols
        .into_iter()
        .map(|protocol| (protocol.id, protocol))
        .collect::<HashMap<_, _>>();

    let mut scanned = 0usize;
    let mut updated = 0usize;
    let mut legacy_without_unit = 0usize;
    let mut legacy_without_pashov = 0usize;
    let mut legacy_unparsed_pashov = 0usize;
    let mut candidate_total = 0usize;
    for report in reports {
        if report.schema_version.is_some() {
            continue;
        }
        let Some(unit) = unit_map.get(&report.audit_unit_id) else {
            console.warn(format!(
                "Skipping report {}: audit unit {} not found",
                report.id, report.audit_unit_id
            ));
            continue;
        };
        if let Some(protocol_id) = protocol_id
            && unit.protocol_id != protocol_id
        {
            continue;
        }
        let Some(protocol) = protocol_map.get(&unit.protocol_id) else {
            console.warn(format!(
                "Skipping report {}: protocol {} not found",
                report.id, unit.protocol_id
            ));
            continue;
        };
        scanned += 1;
        let protocol_dir = workspace.join("protocols").join(&protocol.project_id);
        let unit_dir = find_unit_dir(&protocol_dir, unit.id, &report.sha256)?;
        let pashov = match unit_dir.as_deref() {
            Some(dir) => find_pashov_full_report(&dir.join("worktree"))?,
            None => {
                legacy_without_unit += 1;
                None
            }
        };
        let (result, lead_count, candidates, pashov_ref) = match pashov {
            Some(full_report_path) => {
                let contents = fs::read_to_string(&full_report_path).map_err(|error| {
                    laravel::Error::msg(format!(
                        "Unable to read Pashov full report {}: {error}",
                        full_report_path.display()
                    ))
                })?;
                let relative = crate::workflows::findings::relative_path(
                    &full_report_path,
                    &protocol_dir,
                    "Pashov full report",
                )?;
                let (items, unparseable) = parse_pashov_candidates(&contents);
                if unparseable > 0 {
                    legacy_unparsed_pashov += 1;
                    console.warn(format!(
                        "Pashov report {} contains {unparseable} unrecognized finding/lead entry(ies); marking report {} as legacy without importing a partial set",
                        full_report_path.display(),
                        report.id
                    ));
                    ("legacy".to_owned(), 0, Vec::new(), None)
                } else if !items.is_empty() {
                    candidate_total += items.len();
                    (
                        "leads_only".to_owned(),
                        items.len() as i32,
                        items,
                        Some(relative),
                    )
                } else if pashov_reports_no_findings(&contents) {
                    ("no_findings".to_owned(), 0, Vec::new(), None)
                } else {
                    legacy_unparsed_pashov += 1;
                    console.warn(format!(
                        "Pashov report {} has no recognized findings/leads format; marking report {} as legacy without asserting no_findings",
                        full_report_path.display(),
                        report.id
                    ));
                    ("legacy".to_owned(), 0, Vec::new(), None)
                }
            }
            None => {
                if unit_dir.is_some() {
                    legacy_without_pashov += 1;
                }
                ("legacy".to_owned(), 0, Vec::new(), None)
            }
        };
        if dry_run {
            console.line(format!(
                "DRY_RUN report={} unit={} result={} leads={} candidates={}",
                report.id,
                unit.unit_id,
                result,
                lead_count,
                candidates.len()
            ));
            updated += 1;
            continue;
        }
        let report_id = report.id;
        let contract_path = unit.contract_path.clone();
        let schema_version = "legacy".to_owned();
        let result_value = result.clone();
        let pashov_ref = pashov_ref.clone();
        let candidates_for_db = candidates.clone();
        laravel::db::transaction(async move |_tx| {
            let mut report = Report::find_or_fail(report_id).await?;
            update!(report {
                schema_version: Some(schema_version.clone()),
                result: Some(result_value.clone()),
                finding_count: 0,
                lead_count,
                max_severity: None::<String>
            })
            .await?;
            for (index, candidate) in candidates_for_db.iter().enumerate() {
                let key = format!("L-{:02}", index + 1);
                Finding::first_or_create(
                    Finding::report_id.eq(report_id) & Finding::finding_key.eq(key.as_str()),
                    create!(Finding {
                        report_id,
                        audit_unit_id: unit.id,
                        protocol_id: unit.protocol_id,
                        asset_id: unit.asset_id,
                        kind: "lead".to_owned(),
                        finding_key: key,
                        title: candidate.title.clone(),
                        severity: None,
                        impact_category: None,
                        eligibility: Some("unconfirmed".to_owned()),
                        program_rule_reference: None,
                        confidence: Some(candidate.confidence as i32),
                        contract_path: contract_path.clone(),
                        function_name: None,
                        start_line: None,
                        end_line: None,
                        summary: candidate.summary.clone(),
                        root_cause: None,
                        attack_path_json: None,
                        impact: None,
                        recommendation: None,
                        poc_status: None,
                        poc_commands_json: None,
                        poc_result: None,
                        poc_artifact_paths_json: None,
                        evidence_json: "[]".to_owned(),
                        pashov_ref: pashov_ref.clone(),
                        dedup_key: None,
                        schema_version: "legacy".to_owned(),
                        triage_status: "new".to_owned(),
                        triage_note: None,
                        triaged_at: None,
                        created_at: laravel::now(),
                        ..
                    }),
                )
                .await?;
            }
            Ok(())
        })
        .await?;
        updated += 1;
    }
    console.success(format!(
        "Backfill complete: scanned={scanned}, updated={updated}, legacy_without_unit={legacy_without_unit}, legacy_without_pashov={legacy_without_pashov}, legacy_unparsed_pashov={legacy_unparsed_pashov}, legacy_leads={candidate_total}, dry_run={dry_run}"
    ));
    Ok(())
}

fn expand_workspace(value: PathBuf) -> laravel::Result<PathBuf> {
    let value = value.to_string_lossy().into_owned();
    if value == "~" || value.starts_with("~/") {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| laravel::Error::msg("HOME is not set; pass an explicit --workspace path"))?;
        if value == "~" {
            return Ok(home);
        }
        return Ok(home.join(&value[2..]));
    }
    Ok(value.into())
}

fn find_unit_dir(
    protocol_dir: &Path,
    audit_unit_id: i64,
    report_sha256: &str,
) -> laravel::Result<Option<PathBuf>> {
    let runs_dir = protocol_dir.join("runs");
    let entries = match fs::read_dir(&runs_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(laravel::Error::msg(format!(
                "Unable to read runs directory {}: {error}",
                runs_dir.display()
            )));
        }
    };
    let mut matches = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            laravel::Error::msg(format!(
                "Unable to read entry in {}: {error}",
                runs_dir.display()
            ))
        })?;
        if !entry.path().is_dir() {
            continue;
        }
        let unit_dir = entry.path().join(format!("unit-{audit_unit_id}"));
        let report = unit_dir.join("report.md");
        if !report.is_file() {
            continue;
        }
        let bytes = fs::read(&report).map_err(|error| {
            laravel::Error::msg(format!("Unable to read {}: {error}", report.display()))
        })?;
        let hash = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        if hash == report_sha256 {
            matches.push(unit_dir);
        }
    }
    matches.sort();
    Ok(matches.into_iter().next())
}

fn find_pashov_full_report(worktree: &Path) -> laravel::Result<Option<PathBuf>> {
    let runs = worktree.join(".solidity-auditor").join("runs");
    let entries = match fs::read_dir(&runs) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(laravel::Error::msg(format!(
                "Unable to read Pashov runs directory {}: {error}",
                runs.display()
            )));
        }
    };
    let mut reports = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            laravel::Error::msg(format!(
                "Unable to read entry in {}: {error}",
                runs.display()
            ))
        })?;
        let path = entry.path().join("full-report.md");
        if !path.is_file() {
            continue;
        }
        let modified = fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .map_err(|error| {
                laravel::Error::msg(format!(
                    "Unable to read timestamp for {}: {error}",
                    path.display()
                ))
            })?;
        reports.push((modified, path));
    }
    reports.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
    Ok(reports.pop().map(|(_, path)| path))
}

fn pashov_reports_no_findings(contents: &str) -> bool {
    let mut section = "";
    let mut findings_none = false;
    let mut leads_none = false;
    for raw in contents.lines() {
        let line = raw.trim();
        if line.starts_with("## ") {
            section = match line {
                "## Findings" => "findings",
                "## Leads" => "leads",
                _ => "",
            };
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if section == "findings"
            && (lower.contains("this scan raised no findings") || lower == "_none._")
        {
            findings_none = true;
        }
        if section == "leads" && (lower == "_none._" || lower == "none.") {
            leads_none = true;
        }
    }
    findings_none && leads_none
}

fn parse_pashov_candidates(contents: &str) -> (Vec<BackfillCandidate>, usize) {
    let mut candidates = Vec::new();
    let mut unparseable = 0usize;
    let mut section = "";
    let lines = contents.lines().collect::<Vec<_>>();
    let mut index = 0usize;
    while index < lines.len() {
        let line = lines[index].trim();
        if line.starts_with("## ") {
            section = match line {
                "## Findings" => "findings",
                "## Leads" => "leads",
                _ => "",
            };
            index += 1;
            continue;
        }
        if section == "findings" && line.starts_with('[') {
            if let Some((confidence, title)) = parse_pashov_finding_heading(line) {
                candidates.push(BackfillCandidate {
                    title: title.clone(),
                    confidence,
                    summary: title,
                });
            } else {
                unparseable += 1;
            }
        } else if section == "findings" && line == "**Description**" {
            if let Some(candidate) = candidates.last_mut() {
                let mut summary = String::new();
                let mut cursor = index + 1;
                while cursor < lines.len() {
                    let next = lines[cursor].trim();
                    if next.is_empty() || next.starts_with("**") || next.starts_with("---") {
                        break;
                    }
                    if !summary.is_empty() {
                        summary.push(' ');
                    }
                    summary.push_str(next);
                    cursor += 1;
                }
                if !summary.is_empty() {
                    candidate.summary = summary;
                }
                index = cursor;
                continue;
            }
        } else if section == "leads" && line.starts_with("- **") {
            if let Some((title, summary)) = parse_pashov_lead_line(line) {
                candidates.push(BackfillCandidate {
                    title,
                    confidence: 0,
                    summary,
                });
            } else {
                unparseable += 1;
            }
        } else if section == "leads" && line.starts_with("- ") && line != "- " {
            unparseable += 1;
        }
        index += 1;
    }
    (candidates, unparseable)
}

fn parse_pashov_finding_heading(line: &str) -> Option<(i64, String)> {
    let close = line.find(']')?;
    let confidence = line.get(1..close)?.trim().parse::<i64>().ok()?;
    let rest = line.get(close + 1..)?.trim();
    let rest = rest.strip_prefix("**")?.trim();
    let rest = rest.strip_suffix("**").unwrap_or(rest).trim();
    let title = rest
        .split_once(". ")
        .map(|(prefix, title)| {
            if prefix.chars().all(|character| character.is_ascii_digit()) {
                title.trim()
            } else {
                rest
            }
        })
        .unwrap_or(rest)
        .trim();
    if title.is_empty() {
        return None;
    }
    Some((confidence.clamp(0, 100), title.to_owned()))
}

fn parse_pashov_lead_line(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("- **")?;
    let (title, remainder) = rest.split_once("**")?;
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    let summary = remainder
        .trim()
        .trim_start_matches(['—', '-'])
        .trim()
        .to_owned();
    Some((title.to_owned(), summary))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pashov_findings_and_leads_for_legacy_backfill() {
        let report = r#"# Security Review — demo

## Scope

|  |  |
| --- | --- |

## Findings

[91] **1. Withdraw ignores transfer failure**

`Vault.withdraw` · Confidence: 91

**Description**
The return value of transfer is ignored, so a failed transfer is treated as success.

**Fix**

```diff
- transfer(to, amount);
+ require(transfer(to, amount));
```

[60] **2. Possible rounding drift**

`Vault.deposit` · Confidence: 60

**Description**
Division happens before multiplication.

## Leads

- **Unchecked callback** — `Vault.deposit` · NEW — Code smells: external call — Callback may re-enter before state update.

_None._
"#;
        let (candidates, unparseable) = parse_pashov_candidates(report);
        assert_eq!(unparseable, 0);
        assert_eq!(candidates.len(), 3);
        assert_eq!(candidates[0].title, "Withdraw ignores transfer failure");
        assert_eq!(candidates[0].confidence, 91);
        assert!(candidates[0].summary.contains("return value of transfer is ignored"));
        assert_eq!(candidates[1].confidence, 60);
        assert_eq!(candidates[2].title, "Unchecked callback");
        assert_eq!(candidates[2].confidence, 0);
        assert!(candidates[2].summary.contains("Callback may re-enter"));
    }

    #[test]
    fn empty_pashov_report_yields_no_candidates() {
        let report = "# Security Review — demo\n\n## Findings\n\n_None — this scan raised no findings._\n\n## Leads\n\n_None._\n";
        assert!(parse_pashov_candidates(report).0.is_empty());
        assert!(pashov_reports_no_findings(report));
    }

    #[test]
    fn unrecognized_pashov_report_is_not_treated_as_no_findings() {
        let report = "# Security Review — demo\n\n## Findings\n\n1. Unrecognized format finding\n\n## Leads\n\n- some lead without expected markdown\n";
        let (candidates, unparseable) = parse_pashov_candidates(report);
        assert!(candidates.is_empty());
        assert_eq!(unparseable, 1);
        assert!(!pashov_reports_no_findings(report));
    }
}
