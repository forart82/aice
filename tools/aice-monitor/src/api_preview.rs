use aice_governance::escape_json_str;
use aice_telemetry::{
    BulkSolvePreview, BulkSolveScope, CentralTelemetrySnapshot, ProblemFilter, ProblemQueryOptions,
    preview_bulk_solve_scoped,
};

/// Computes the exact scoped preview for `/api/problems` using the single-source-of-truth
/// global active-issue & cross-project exclusivity evaluator in `aice-telemetry`.
pub fn preview_for_list_query(
    snap: &CentralTelemetrySnapshot,
    target_ver: &str,
    filter: &ProblemFilter,
    opts: &ProblemQueryOptions,
) -> BulkSolvePreview {
    let scope = BulkSolveScope {
        hide_ephemeral: filter.hide_ephemeral,
        project: filter.project.clone(),
        window_ms: filter.window_ms,
        since_ms: opts.since_ms,
    };
    compute_bulk_solve_preview(snap, target_ver, &scope)
}

/// Computes the exact scoped preview matching `bulk_solve_problems_before_version_scoped` 1:1.
pub fn compute_bulk_solve_preview(
    snap: &CentralTelemetrySnapshot,
    target_ver: &str,
    scope: &BulkSolveScope,
) -> BulkSolvePreview {
    preview_bulk_solve_scoped(snap, target_ver, scope, None)
}

pub fn inject_bulk_solve_preview_json(raw: &str, preview: &BulkSolvePreview) -> String {
    let trimmed = raw.trim_end();
    let Some(prefix) = trimmed.strip_suffix('}') else {
        return raw.to_string();
    };
    let mut out = String::with_capacity(trimmed.len() + 160);
    out.push_str(prefix);
    out.push_str(",\"bulkSolvePreview\":{\"targetVersion\":");
    escape_json_str(&preview.target_version, &mut out);
    out.push_str(&format!(
        ",\"eligibleCount\":{},\"skippedActiveCount\":{},\"skippedSharedCrossProjectCount\":{},\"targetRolloutMs\":",
        preview.eligible_count,
        preview.skipped_active_count,
        preview.skipped_shared_cross_project_count
    ));
    match preview.target_rollout_ms {
        Some(ts) => out.push_str(&ts.to_string()),
        None => out.push_str("null"),
    }
    out.push_str("}}");
    out
}
