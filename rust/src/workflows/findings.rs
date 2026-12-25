use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

const SCHEMA_VERSION: &str = "1.0";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FindingsDocument {
    pub(crate) schema_version: String,
    #[serde(default)]
    pub(crate) generated_at: Option<String>,
    #[serde(default)]
    pub(crate) audited_at: Option<String>,
    pub(crate) unit_id: String,
    pub(crate) asset_id: serde_json::Value,
    pub(crate) contract_path: String,
    pub(crate) pashov_full_report_path: String,
    pub(crate) result: String,
    #[serde(default)]
    pub(crate) summary: Option<String>,
    #[serde(default)]
    pub(crate) program_rules_checked_at: Option<String>,
    #[serde(default)]
    pub(crate) scope_evidence: Option<ScopeEvidence>,
    pub(crate) findings: Vec<FindingJson>,
    pub(crate) leads: Vec<LeadJson>,
    pub(crate) out_of_scope: Vec<OutOfScopeJson>,
    pub(crate) coverage: CoverageJson,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScopeEvidence {
    #[serde(default)]
    pub(crate) chain_address: Option<String>,
    #[serde(default)]
    pub(crate) source_origin: Option<String>,
    #[serde(default)]
    pub(crate) explorer_evidence: Option<String>,
    #[serde(default)]
    pub(crate) mapping_status: Option<String>,
    #[serde(default)]
    pub(crate) knowledge_queries: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FindingJson {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) severity: String,
    pub(crate) impact_category: String,
    pub(crate) eligibility: String,
    pub(crate) program_rule_reference: String,
    pub(crate) confidence: i64,
    pub(crate) location: LocationJson,
    pub(crate) summary: String,
    pub(crate) root_cause: String,
    #[serde(default)]
    pub(crate) code_evidence: Vec<String>,
    pub(crate) attack_path: AttackPathJson,
    pub(crate) impact: String,
    pub(crate) recommendation: String,
    pub(crate) poc: PocJson,
    pub(crate) evidence: Vec<String>,
    pub(crate) pashov_ref: String,
    #[serde(default)]
    pub(crate) dedup_key: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LeadJson {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) confidence: i64,
    pub(crate) location: LocationJson,
    pub(crate) summary: String,
    pub(crate) open_questions: Vec<String>,
    pub(crate) pashov_ref: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OutOfScopeJson {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) location: LocationJson,
    pub(crate) reason: String,
    pub(crate) program_rule_reference: String,
    pub(crate) pashov_ref: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LocationJson {
    pub(crate) contract_path: String,
    #[serde(default)]
    pub(crate) function: Option<String>,
    #[serde(default)]
    pub(crate) start_line: Option<i64>,
    #[serde(default)]
    pub(crate) end_line: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PocJson {
    pub(crate) status: String,
    #[serde(default)]
    pub(crate) commands: Vec<String>,
    #[serde(default)]
    pub(crate) result: Option<String>,
    #[serde(default)]
    pub(crate) artifact_paths: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AttackPathJson {
    pub(crate) preconditions: Vec<String>,
    pub(crate) steps: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CoverageJson {
    pub(crate) limitations: Vec<String>,
    #[serde(default)]
    pub(crate) unresolved_assumptions: Vec<String>,
    #[serde(default)]
    pub(crate) pashov_roles_completed: Option<i64>,
}

pub(crate) struct ExpectedFindings<'a> {
    pub(crate) unit_id: &'a str,
    pub(crate) asset_id: &'a str,
    pub(crate) contract_path: &'a str,
}

pub(crate) struct ReportMeta<'a> {
    pub(crate) asset_id: &'a str,
    pub(crate) contract_name: &'a str,
    pub(crate) contract_path: &'a str,
    pub(crate) repository_url: &'a str,
    pub(crate) commit: &'a str,
}

pub(crate) struct ReportSummary {
    pub(crate) result: String,
    pub(crate) finding_count: i32,
    pub(crate) lead_count: i32,
    pub(crate) max_severity: Option<String>,
    pub(crate) schema_version: String,
}

pub(crate) fn relative_path(path: &Path, root: &Path, label: &str) -> laravel::Result<String> {
    path.strip_prefix(root)
        .map(|relative| relative.to_string_lossy().replace('\\', "/"))
        .map_err(|_| {
            laravel::Error::msg(format!(
                "{label} {} is outside {}",
                path.display(),
                root.display()
            ))
        })
}

pub(crate) fn load_and_validate(
    unit_dir: &Path,
    worktree: &Path,
    expected: &ExpectedFindings<'_>,
) -> laravel::Result<FindingsDocument> {
    let path = unit_dir.join("findings.json");
    let metadata = fs::symlink_metadata(&path).map_err(|error| {
        laravel::Error::msg(format!(
            "findings.json is missing or unreadable at {}: {error}",
            path.display()
        ))
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(laravel::Error::msg(format!(
            "findings.json must be a regular file: {}",
            path.display()
        )));
    }
    if metadata.len() > 4 * 1024 * 1024 {
        return Err(laravel::Error::msg("findings.json exceeds the 4 MiB limit"));
    }
    let contents = fs::read_to_string(&path).map_err(laravel::Error::from)?;
    let document: FindingsDocument = serde_json::from_str(&contents).map_err(|error| {
        laravel::Error::msg(format!("findings.json does not match the schema: {error}"))
    })?;
    validate_document(&document, worktree, expected)?;
    Ok(document)
}

pub(crate) fn validate_document(
    document: &FindingsDocument,
    worktree: &Path,
    expected: &ExpectedFindings<'_>,
) -> laravel::Result<()> {
    if document.schema_version != SCHEMA_VERSION {
        return Err(invalid(format!(
            "unsupported schema_version {} (expected {SCHEMA_VERSION})",
            document.schema_version
        )));
    }
    if document.unit_id != expected.unit_id {
        return Err(invalid(format!(
            "unit_id {} does not match the assigned unit {}",
            document.unit_id, expected.unit_id
        )));
    }
    let asset_id = match &document.asset_id {
        serde_json::Value::String(value) => value.clone(),
        serde_json::Value::Number(value) => value.to_string(),
        _ => return Err(invalid("asset_id must be a string or integer")),
    };
    if asset_id != expected.asset_id {
        return Err(invalid(format!(
            "asset_id {asset_id} does not match the assigned asset {}",
            expected.asset_id
        )));
    }
    if document.contract_path != expected.contract_path {
        return Err(invalid(format!(
            "contract_path {} does not match the assigned contract {}",
            document.contract_path, expected.contract_path
        )));
    }
    let derived_result = if !document.findings.is_empty() {
        "findings"
    } else if !document.leads.is_empty() {
        "leads_only"
    } else {
        "no_findings"
    };
    if document.result != derived_result {
        return Err(invalid(format!(
            "result {} is inconsistent with findings/leads (expected {derived_result})",
            document.result
        )));
    }
    if let Some(value) = &document.program_rules_checked_at {
        require_text("program_rules_checked_at", value)?;
    }
    for field in [
        document.generated_at.as_deref(),
        document.audited_at.as_deref(),
        document.summary.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        require_text("top-level text field", field)?;
    }
    validate_pashov_report(worktree, &document.pashov_full_report_path)?;
    if let Some(scope) = &document.scope_evidence {
        for field in [
            scope.chain_address.as_deref(),
            scope.source_origin.as_deref(),
            scope.explorer_evidence.as_deref(),
            scope.mapping_status.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            require_text("scope_evidence field", field)?;
        }
        for query in &scope.knowledge_queries {
            require_text("knowledge_queries entry", query)?;
        }
    }

    let mut ids = HashSet::new();
    for finding in &document.findings {
        validate_id(&finding.id, "F-", "finding")?;
        if !ids.insert(finding.id.clone()) {
            return Err(invalid(format!("duplicate finding id {}", finding.id)));
        }
        require_text("finding title", &finding.title)?;
        if !["critical", "high", "medium", "low"].contains(&finding.severity.as_str()) {
            return Err(invalid(format!(
                "finding {} has invalid severity {}",
                finding.id, finding.severity
            )));
        }
        if finding.eligibility != "eligible" {
            return Err(invalid(format!(
                "confirmed finding {} must have eligibility eligible",
                finding.id
            )));
        }
        require_text("finding impact_category", &finding.impact_category)?;
        require_text("finding program_rule_reference", &finding.program_rule_reference)?;
        validate_confidence("finding confidence", finding.confidence)?;
        validate_location(worktree, &format!("finding {}", finding.id), &finding.location)?;
        require_text("finding summary", &finding.summary)?;
        require_text("finding root_cause", &finding.root_cause)?;
        for excerpt in &finding.code_evidence {
            require_text("finding code_evidence entry", excerpt)?;
        }
        validate_list(
            &format!("finding {} attack_path.preconditions", finding.id),
            &finding.attack_path.preconditions,
        )?;
        validate_list(
            &format!("finding {} attack_path.steps", finding.id),
            &finding.attack_path.steps,
        )?;
        require_text("finding impact", &finding.impact)?;
        require_text("finding recommendation", &finding.recommendation)?;
        validate_poc(&finding.id, &finding.poc)?;
        validate_list(&format!("finding {} evidence", finding.id), &finding.evidence)?;
        require_text("finding pashov_ref", &finding.pashov_ref)?;
        if let Some(key) = &finding.dedup_key {
            require_text("finding dedup_key", key)?;
        }
    }
    for lead in &document.leads {
        validate_id(&lead.id, "L-", "lead")?;
        if !ids.insert(lead.id.clone()) {
            return Err(invalid(format!("duplicate finding/lead id {}", lead.id)));
        }
        require_text("lead title", &lead.title)?;
        validate_confidence("lead confidence", lead.confidence)?;
        validate_location(worktree, &format!("lead {}", lead.id), &lead.location)?;
        require_text("lead summary", &lead.summary)?;
        validate_list(&format!("lead {} open_questions", lead.id), &lead.open_questions)?;
        require_text("lead pashov_ref", &lead.pashov_ref)?;
    }
    for item in &document.out_of_scope {
        validate_id(&item.id, "O-", "out_of_scope")?;
        if !ids.insert(item.id.clone()) {
            return Err(invalid(format!(
                "duplicate finding/lead/out_of_scope id {}",
                item.id
            )));
        }
        require_text("out_of_scope title", &item.title)?;
        validate_location(worktree, &format!("out_of_scope {}", item.id), &item.location)?;
        require_text("out_of_scope reason", &item.reason)?;
        require_text(
            "out_of_scope program_rule_reference",
            &item.program_rule_reference,
        )?;
        require_text("out_of_scope pashov_ref", &item.pashov_ref)?;
    }
    for limitation in &document.coverage.limitations {
        require_text("coverage limitation", limitation)?;
    }
    for assumption in &document.coverage.unresolved_assumptions {
        require_text("coverage assumption", assumption)?;
    }
    if let Some(roles) = document.coverage.pashov_roles_completed {
        if !(0..=12).contains(&roles) {
            return Err(invalid("coverage.pashov_roles_completed must be between 0 and 12"));
        }
    }
    Ok(())
}

pub(crate) fn summarize(document: &FindingsDocument) -> ReportSummary {
    let rank = |severity: &str| match severity {
        "critical" => 4,
        "high" => 3,
        "medium" => 2,
        "low" => 1,
        _ => 0,
    };
    let max_severity = document
        .findings
        .iter()
        .max_by_key(|finding| rank(&finding.severity))
        .map(|finding| finding.severity.clone());
    ReportSummary {
        result: document.result.clone(),
        finding_count: document.findings.len() as i32,
        lead_count: document.leads.len() as i32,
        max_severity,
        schema_version: document.schema_version.clone(),
    }
}

pub(crate) fn render_report(meta: &ReportMeta<'_>, document: &FindingsDocument) -> String {
    let mut out = String::new();
    let title = if document.findings.len() == 1 {
        document.findings[0].title.clone()
    } else if document.findings.len() > 1 {
        format!(
            "Immunefi audit report — {} confirmed findings",
            document.findings.len()
        )
    } else if !document.leads.is_empty() {
        format!(
            "Immunefi audit report — {} unconfirmed lead(s)",
            document.leads.len()
        )
    } else {
        format!("Immunefi audit report — {}", meta.contract_name)
    };
    out.push_str(&format!("# {title}\n\n"));
    out.push_str(&format!("- **Asset:** {}\n", meta.asset_id));
    out.push_str(&format!("- **Unit:** {}\n", document.unit_id));
    out.push_str(&format!(
        "- **Contract / Source:** {} — `{}`\n",
        meta.contract_name, meta.contract_path
    ));
    out.push_str(&format!(
        "- **Repository / Revision:** {} @ `{}`\n",
        meta.repository_url, meta.commit
    ));
    if let Some(audited_at) = &document.audited_at {
        out.push_str(&format!("- **Audited at:** {audited_at}\n"));
    }
    out.push_str(&format!(
        "- **Result:** `{}` — {} confirmed finding(s), {} lead(s)\n",
        document.result,
        document.findings.len(),
        document.leads.len()
    ));
    if let Some(checked) = &document.program_rules_checked_at {
        out.push_str(&format!("- **Program rules checked at:** {checked}\n"));
    }
    out.push_str("- **Machine-readable findings:** [findings.json](findings.json)\n");
    out.push_str(&format!(
        "- **Pashov artifact:** `{}`\n\n",
        document.pashov_full_report_path
    ));

    out.push_str("## Executive Summary\n\n");
    let summary = document.summary.as_deref().map(str::trim).unwrap_or("");
    if !summary.is_empty() {
        out.push_str(summary);
    } else if document.findings.is_empty() {
        if document.leads.is_empty() {
            out.push_str(
                "No supported vulnerability or unresolved lead was found in the reviewed contract.",
            );
        } else {
            out.push_str(&format!(
                "No confirmed findings; {} unconfirmed lead(s) require manual review.",
                document.leads.len()
            ));
        }
    } else {
        let counts = severity_counts(document);
        out.push_str(&format!(
            "{} confirmed finding(s) reported ({}) under the official program rules.",
            document.findings.len(),
            counts.join(", ")
        ));
    }
    out.push_str("\n\n## Scope and Provenance\n\n");
    let scope = document.scope_evidence.as_ref();
    let scope_field = |value: Option<&String>| {
        value
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "Not recorded in findings.json".to_owned())
    };
    out.push_str(&format!(
        "- Chain / address / role / implementation: {}\n",
        scope_field(scope.and_then(|value| value.chain_address.as_ref()))
    ));
    out.push_str(&format!(
        "- Source origin and exact revision: {}\n",
        scope_field(scope.and_then(|value| value.source_origin.as_ref()))
    ));
    out.push_str(&format!(
        "- Explorer / source evidence: {}\n",
        scope_field(scope.and_then(|value| value.explorer_evidence.as_ref()))
    ));
    out.push_str(&format!(
        "- Mapping status: {}\n",
        scope_field(scope.and_then(|value| value.mapping_status.as_ref()))
    ));
    let queries = scope
        .map(|value| value.knowledge_queries.as_slice())
        .unwrap_or(&[]);
    if queries.is_empty() {
        out.push_str("- Knowledge queries and citations: Not recorded in findings.json\n");
    } else {
        out.push_str("- Knowledge queries and citations:\n");
        for query in queries {
            out.push_str(&format!("  - {query}\n"));
        }
    }

    out.push_str("\n## Confirmed Findings\n\n");
    if document.findings.is_empty() {
        out.push_str("None.\n");
    } else {
        for finding in &document.findings {
            render_finding(&mut out, meta, finding);
        }
    }

    out.push_str("\n## Unconfirmed Leads\n\n");
    if document.leads.is_empty() {
        out.push_str("None.\n");
    } else {
        for lead in &document.leads {
            out.push_str(&format!("### {} — {}\n\n", lead.id, lead.title));
            out.push_str(&format!("- **Confidence:** {}/100\n", lead.confidence));
            out.push_str(&format!(
                "- **Location:** {}\n",
                location_text(meta, &lead.location)
            ));
            out.push_str(&format!("- **Summary:** {}\n", lead.summary));
            out.push_str(&format!(
                "- **Open questions:** {}\n",
                lead.open_questions.join("; ")
            ));
            out.push_str(&format!("- **Pashov reference:** {}\n\n", lead.pashov_ref));
        }
    }

    out.push_str("\n## Out-of-Scope / Known Issues\n\n");
    if document.out_of_scope.is_empty() {
        out.push_str("None.\n");
    } else {
        for item in &document.out_of_scope {
            out.push_str(&format!("### {} — {}\n\n", item.id, item.title));
            out.push_str(&format!(
                "- **Location:** {}\n",
                location_text(meta, &item.location)
            ));
            out.push_str(&format!("- **Reason:** {}\n", item.reason));
            out.push_str(&format!(
                "- **Program rule reference:** {}\n",
                item.program_rule_reference
            ));
            out.push_str(&format!("- **Pashov reference:** {}\n\n", item.pashov_ref));
        }
    }

    out.push_str("\n## Coverage and Limitations\n\n");
    if document.coverage.limitations.is_empty() {
        out.push_str("- Limitations: None recorded\n");
    } else {
        for limitation in &document.coverage.limitations {
            out.push_str(&format!("- Limitation: {limitation}\n"));
        }
    }
    for assumption in &document.coverage.unresolved_assumptions {
        out.push_str(&format!("- Unresolved assumption: {assumption}\n"));
    }
    if let Some(roles) = document.coverage.pashov_roles_completed {
        out.push_str(&format!("- Pashov roles completed: {roles}/12\n"));
    }
    out.push_str(&format!(
        "- Pashov artifact: `{}`\n",
        document.pashov_full_report_path
    ));
    out.push_str("- Artifacts: findings.json, execution-notes.md, and PoC files under this unit directory.\n");
    out
}

fn render_finding(out: &mut String, meta: &ReportMeta<'_>, finding: &FindingJson) {
    let severity = capitalize(&finding.severity);
    out.push_str(&format!(
        "### [{severity}] {} — {}\n\n",
        finding.id, finding.title
    ));
    out.push_str(&format!(
        "- **Severity:** {} — see program rule reference\n",
        finding.severity
    ));
    out.push_str(&format!(
        "- **Impact category:** {}\n",
        finding.impact_category
    ));
    out.push_str(&format!(
        "- **Eligibility:** eligible — {}\n",
        finding.program_rule_reference
    ));
    out.push_str(&format!("- **Confidence:** {}/100\n", finding.confidence));
    out.push_str(&format!(
        "- **Location:** {}\n",
        location_text(meta, &finding.location)
    ));
    let poc_detail = if finding.poc.artifact_paths.is_empty() {
        finding.poc.status.clone()
    } else {
        format!(
            "{} — {}",
            finding.poc.status,
            finding.poc.artifact_paths.join(", ")
        )
    };
    out.push_str(&format!("- **PoC status:** {poc_detail}\n\n"));

    out.push_str("#### Summary\n\n");
    out.push_str(&format!("{}\n\n", finding.summary));

    out.push_str("#### Root cause\n\n");
    out.push_str(&format!("{}\n\n", finding.root_cause));
    out.push_str(&format!(
        "**Codebase location:** {}\n\n",
        location_text(meta, &finding.location)
    ));
    if !finding.code_evidence.is_empty() {
        let fence = if finding.location.contract_path.ends_with(".sol") {
            "solidity"
        } else {
            "text"
        };
        for excerpt in &finding.code_evidence {
            out.push_str(&format!("```{fence}\n{}\n```\n\n", excerpt.trim_end()));
        }
    }

    out.push_str("#### Attack path\n\n**Preconditions:**\n");
    for item in &finding.attack_path.preconditions {
        out.push_str(&format!("- {item}\n"));
    }
    out.push_str("\n**Steps:**\n");
    for (index, step) in finding.attack_path.steps.iter().enumerate() {
        out.push_str(&format!("{}. {step}\n", index + 1));
    }

    out.push_str("\n#### Impact\n\n");
    out.push_str(&format!("{}\n\n", finding.impact));

    out.push_str("#### Recommendation\n\n");
    out.push_str(&format!("{}\n\n", finding.recommendation));

    out.push_str("#### Proof of Concept\n\n");
    out.push_str(&format!("Status: `{}`\n\n", finding.poc.status));
    if !finding.poc.commands.is_empty() {
        out.push_str("```bash\n");
        for command in &finding.poc.commands {
            out.push_str(&format!("{command}\n"));
        }
        out.push_str("```\n\n");
    }
    if let Some(result) = finding.poc.result.as_deref().filter(|value| !value.trim().is_empty()) {
        out.push_str(&format!("Result: {result}\n\n"));
    }
    if !finding.poc.artifact_paths.is_empty() {
        out.push_str("Artifacts:\n");
        for artifact in &finding.poc.artifact_paths {
            out.push_str(&format!("- `{artifact}`\n"));
        }
        out.push('\n');
    }

    out.push_str("#### Evidence\n\n");
    for item in &finding.evidence {
        out.push_str(&format!("- {item}\n"));
    }
    out.push_str(&format!("- Pashov reference: {}\n\n---\n\n", finding.pashov_ref));
}

fn severity_counts(document: &FindingsDocument) -> Vec<String> {
    ["critical", "high", "medium", "low"]
        .into_iter()
        .filter_map(|severity| {
            let count = document
                .findings
                .iter()
                .filter(|finding| finding.severity == severity)
                .count();
            (count > 0).then(|| format!("{count} {severity}"))
        })
        .collect()
}

fn location_text(meta: &ReportMeta<'_>, location: &LocationJson) -> String {
    let line_suffix = match (location.start_line, location.end_line) {
        (Some(start), Some(end)) => format!("#L{start}-L{end}"),
        (Some(start), None) => format!("#L{start}"),
        _ => String::new(),
    };
    let range = match (location.start_line, location.end_line) {
        (Some(start), Some(end)) => format!("{}:{start}-{end}", location.contract_path),
        (Some(start), None) => format!("{}:{start}", location.contract_path),
        _ => location.contract_path.clone(),
    };
    let name = location
        .function
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| location.contract_path.clone());
    let url = format!(
        "{}/blob/{}/{}{line_suffix}",
        meta.repository_url.trim_end_matches('/'),
        meta.commit,
        location.contract_path
    );
    if meta.repository_url.starts_with("http") {
        format!("[{name}]({url}) (`{range}`)")
    } else {
        format!("{name} (`{range}`)")
    }
}

fn validate_id(value: &str, prefix: &str, label: &str) -> laravel::Result<()> {
    let suffix = value.strip_prefix(prefix).unwrap_or("");
    if suffix.len() < 2 || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid(format!(
            "{label} id {value} must match {prefix}NN"
        )));
    }
    Ok(())
}

fn validate_confidence(label: &str, value: i64) -> laravel::Result<()> {
    if !(0..=100).contains(&value) {
        return Err(invalid(format!("{label} must be between 0 and 100")));
    }
    Ok(())
}

fn validate_poc(id: &str, poc: &PocJson) -> laravel::Result<()> {
    match poc.status.as_str() {
        "created" => {
            for command in &poc.commands {
                require_text("poc command", command)?;
            }
            if let Some(result) = &poc.result {
                require_text("poc result", result)?;
            }
            for artifact in &poc.artifact_paths {
                require_text("poc artifact path", artifact)?;
            }
            if poc.commands.is_empty()
                && poc.artifact_paths.is_empty()
                && poc.result.as_deref().is_none_or(|value| value.trim().is_empty())
            {
                return Err(invalid(format!(
                    "finding {id} has poc.status created but no command, result, or artifact"
                )));
            }
        }
        "not_required" => {
            for command in &poc.commands {
                require_text("poc command", command)?;
            }
            for artifact in &poc.artifact_paths {
                require_text("poc artifact path", artifact)?;
            }
        }
        "not_created" | "failed" => {
            return Err(invalid(format!(
                "confirmed finding {id} requires a PoC or an explicit not_required rule; poc.status is {}",
                poc.status
            )));
        }
        other => {
            return Err(invalid(format!(
                "finding {id} has invalid poc.status {other}"
            )));
        }
    }
    Ok(())
}

fn validate_location(worktree: &Path, label: &str, location: &LocationJson) -> laravel::Result<()> {
    let path = Path::new(&location.contract_path);
    let safe = !path.is_absolute()
        && !location.contract_path.contains(['*', '?', '[', ']', '!'])
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)));
    if !safe || path.file_name().is_none() {
        return Err(invalid(format!(
            "{label} location path is unsafe: {}",
            location.contract_path
        )));
    }
    if let Some(function) = &location.function {
        require_text("location function", function)?;
    }
    let worktree_root = worktree.canonicalize().map_err(laravel::Error::from)?;
    let file = worktree.join(path);
    let metadata = fs::symlink_metadata(&file).map_err(|error| {
        invalid(format!(
            "{label} location {} is not a regular file in the audit worktree: {error}",
            location.contract_path
        ))
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(invalid(format!(
            "{label} location {} is not a regular file in the audit worktree",
            location.contract_path
        )));
    }
    let canonical = file.canonicalize().map_err(laravel::Error::from)?;
    if !canonical.starts_with(&worktree_root) {
        return Err(invalid(format!(
            "{label} location {} resolves outside the audit worktree",
            location.contract_path
        )));
    }
    match (location.start_line, location.end_line) {
        (Some(start), Some(end)) => {
            if start < 1 || end < start {
                return Err(invalid(format!(
                    "{label} location has an invalid line range {start}-{end}"
                )));
            }
            let content = fs::read_to_string(&file).map_err(laravel::Error::from)?;
            let lines = content.lines().count() as i64;
            if end > lines {
                return Err(invalid(format!(
                    "{label} location {}:{start}-{end} exceeds file line count {lines}",
                    location.contract_path
                )));
            }
        }
        (Some(start), None) => {
            if start < 1 {
                return Err(invalid(format!("{label} location start_line must be positive")));
            }
            let content = fs::read_to_string(&file).map_err(laravel::Error::from)?;
            if start > content.lines().count() as i64 {
                return Err(invalid(format!(
                    "{label} location {}:{start} exceeds file line count",
                    location.contract_path
                )));
            }
        }
        (None, Some(_)) => {
            return Err(invalid(format!(
                "{label} location has end_line without start_line"
            )));
        }
        (None, None) => {}
    }
    Ok(())
}

fn validate_pashov_report(worktree: &Path, value: &str) -> laravel::Result<()> {
    if !value.starts_with(".solidity-auditor/runs/") {
        return Err(invalid(
            "pashov_full_report_path must point under .solidity-auditor/runs/",
        ));
    }
    let path = Path::new(value);
    let safe = !path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)));
    if !safe || path.file_name().and_then(|name| name.to_str()) != Some("full-report.md") {
        return Err(invalid(
            "pashov_full_report_path must be a safe path to full-report.md",
        ));
    }
    let worktree_root = worktree.canonicalize().map_err(laravel::Error::from)?;
    let file = worktree.join(path);
    let metadata = fs::symlink_metadata(&file).map_err(|error| {
        invalid(format!(
            "pashov_full_report_path {value} is missing: {error}"
        ))
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() == 0 {
        return Err(invalid(format!(
            "pashov_full_report_path {value} must be a non-empty regular file"
        )));
    }
    let canonical = file.canonicalize().map_err(laravel::Error::from)?;
    if !canonical.starts_with(&worktree_root) {
        return Err(invalid(format!(
            "pashov_full_report_path {value} resolves outside the audit worktree"
        )));
    }
    Ok(())
}

fn validate_list(label: &str, items: &[String]) -> laravel::Result<()> {
    if items.is_empty() {
        return Err(invalid(format!("{label} must not be empty")));
    }
    for item in items {
        require_text(&format!("{label} entry"), item)?;
    }
    Ok(())
}

fn require_text(label: &str, value: &str) -> laravel::Result<()> {
    if value.trim().is_empty() {
        return Err(invalid(format!("{label} must not be empty")));
    }
    Ok(())
}

fn invalid(message: impl Into<String>) -> laravel::Error {
    let message = message.into();
    laravel::Error::msg(format!("Invalid findings.json: {message}"))
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NONCE: AtomicU64 = AtomicU64::new(0);

    fn setup() -> (PathBuf, PathBuf) {
        let nonce = NONCE.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!(
            "bbworkflow-findings-{}-{nonce}",
            std::process::id()
        ));
        let worktree = root.join("worktree");
        let unit_dir = root.join("unit");
        fs::create_dir_all(worktree.join("contracts")).expect("worktree");
        fs::create_dir_all(worktree.join(".solidity-auditor/runs/20260101-000000"))
            .expect("pashov");
        fs::create_dir_all(&unit_dir).expect("unit");
        fs::write(
            worktree.join("contracts/Vault.sol"),
            "contract Vault {\n    function withdraw() external {}\n}\n",
        )
        .expect("contract");
        fs::write(
            worktree.join(".solidity-auditor/runs/20260101-000000/full-report.md"),
            "# Security Review\n\n## Findings\n\n_None — this scan raised no findings._\n",
        )
        .expect("pashov report");
        (worktree, unit_dir)
    }

    fn document_json(result: &str, findings: &str, leads: &str) -> String {
        format!(
            r#"{{
  "schema_version": "1.0",
  "generated_at": "2026-01-01T00:00:00Z",
  "audited_at": "2026-01-01",
  "unit_id": "unit-1",
  "asset_id": 42,
  "contract_path": "contracts/Vault.sol",
  "pashov_full_report_path": ".solidity-auditor/runs/20260101-000000/full-report.md",
  "result": "{result}",
  "summary": "Summary text.",
  "program_rules_checked_at": "2026-01-01",
  "scope_evidence": {{"chain_address": "ethereum 0xabc", "source_origin": "repo @ abc", "explorer_evidence": "ev", "mapping_status": "verified", "knowledge_queries": ["query"]}},
  "findings": [{findings}],
  "leads": [{leads}],
  "out_of_scope": [],
  "coverage": {{"limitations": ["none"], "unresolved_assumptions": ["assumption"], "pashov_roles_completed": 12}}
}}"#
        )
    }

    fn sample_finding() -> &'static str {
        r#"{
      "id": "F-01",
      "title": "Withdraw ignores rejected transfers",
      "severity": "high",
      "impact_category": "Direct theft of user funds",
      "eligibility": "eligible",
      "program_rule_reference": "Critical: direct loss of funds",
      "confidence": 91,
      "location": {"contract_path": "contracts/Vault.sol", "function": "Vault.withdraw", "start_line": 2, "end_line": 2},
      "summary": "Withdraw does not check the transfer result.",
      "root_cause": "The transfer return value is ignored.",
      "code_evidence": ["function withdraw() external {}"],
      "attack_path": {"preconditions": ["attacker is a user"], "steps": ["call withdraw"]},
      "impact": "Funds can be lost.",
      "recommendation": "Check the transfer return value.",
      "poc": {"status": "created", "commands": ["forge test"], "result": "test passes", "artifact_paths": ["test/Vault.t.sol"]},
      "evidence": ["contracts/Vault.sol:2"],
      "pashov_ref": "full-report.md finding 1",
      "dedup_key": "vault-withdraw-transfer"
    }"#
    }

    #[test]
    fn accepts_valid_findings_and_renders_finding_grade_report() {
        let (worktree, _unit_dir) = setup();
        let json = document_json("findings", sample_finding(), "");
        let document: FindingsDocument = serde_json::from_str(&json).expect("parse");
        validate_document(
            &document,
            &worktree,
            &ExpectedFindings {
                unit_id: "unit-1",
                asset_id: "42",
                contract_path: "contracts/Vault.sol",
            },
        )
        .expect("valid document");
        let summary = summarize(&document);
        assert_eq!(summary.finding_count, 1);
        assert_eq!(summary.max_severity.as_deref(), Some("high"));
        let meta = ReportMeta {
            asset_id: "42",
            contract_name: "Vault",
            contract_path: "contracts/Vault.sol",
            repository_url: "https://example.com/repo",
            commit: "abc123",
        };
        let report = render_report(&meta, &document);
        assert!(report.contains("### [High] F-01 — Withdraw ignores rejected transfers"));
        assert!(report.contains("#### Root cause"));
        assert!(report.contains("#### Attack path"));
        assert!(report.contains("#### Proof of Concept"));
        assert!(report.contains("forge test"));
    }

    #[test]
    fn rejects_confirmed_finding_without_created_or_not_required_poc() {
        let (worktree, _unit_dir) = setup();
        let finding = sample_finding().replace(
            "\"status\": \"created\", \"commands\": [\"forge test\"], \"result\": \"test passes\", \"artifact_paths\": [\"test/Vault.t.sol\"]",
            "\"status\": \"not_created\"",
        );
        let json = document_json("findings", &finding, "");
        let document: FindingsDocument = serde_json::from_str(&json).expect("parse");
        let error = validate_document(
            &document,
            &worktree,
            &ExpectedFindings {
                unit_id: "unit-1",
                asset_id: "42",
                contract_path: "contracts/Vault.sol",
            },
        )
        .expect_err("missing PoC must fail");
        assert!(error.to_string().contains("requires a PoC"), "{error}");
    }

    #[test]
    fn rejects_inconsistent_result_and_missing_locations() {
        let (worktree, _unit_dir) = setup();
        let json = document_json("leads_only", sample_finding(), "");
        let document: FindingsDocument = serde_json::from_str(&json).expect("parse");
        let error = validate_document(
            &document,
            &worktree,
            &ExpectedFindings {
                unit_id: "unit-1",
                asset_id: "42",
                contract_path: "contracts/Vault.sol",
            },
        )
        .expect_err("inconsistent result must fail");
        assert!(error.to_string().contains("inconsistent"), "{error}");

        let missing = sample_finding().replace("contracts/Vault.sol", "contracts/Missing.sol");
        let json = document_json("findings", &missing, "");
        let document: FindingsDocument = serde_json::from_str(&json).expect("parse");
        let error = validate_document(
            &document,
            &worktree,
            &ExpectedFindings {
                unit_id: "unit-1",
                asset_id: "42",
                contract_path: "contracts/Vault.sol",
            },
        )
        .expect_err("missing location must fail");
        assert!(error.to_string().contains("not a regular file"), "{error}");
    }

    #[test]
    fn accepts_leads_only_without_findings() {
        let (worktree, _unit_dir) = setup();
        let lead = r#"{
      "id": "L-01",
      "title": "Possible rounding issue",
      "confidence": 60,
      "location": {"contract_path": "contracts/Vault.sol", "function": "Vault.withdraw", "start_line": 2},
      "summary": "The trail is incomplete.",
      "open_questions": ["Can an attacker trigger the boundary?"],
      "pashov_ref": "full-report.md lead 1"
    }"#;
        let json = document_json("leads_only", "", lead);
        let document: FindingsDocument = serde_json::from_str(&json).expect("parse");
        validate_document(
            &document,
            &worktree,
            &ExpectedFindings {
                unit_id: "unit-1",
                asset_id: "42",
                contract_path: "contracts/Vault.sol",
            },
        )
        .expect("valid leads_only");
        let summary = summarize(&document);
        assert_eq!(summary.lead_count, 1);
        assert_eq!(summary.result, "leads_only");
    }
}
