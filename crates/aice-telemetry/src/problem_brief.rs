use std::fmt::Write as _;

use crate::problems_types::{ProblemDetail, ProblemStatus};

pub fn render_problem_brief_md(detail: &ProblemDetail) -> String {
    let s = &detail.summary;
    let mut out = String::new();
    let state_label = if s.regressed {
        format!("OPEN (REGRESSED x{})", s.regression_count)
    } else if s.status == ProblemStatus::Solved {
        "SOLVED".to_string()
    } else {
        "OPEN".to_string()
    };

    let _ = writeln!(out, "# AI Repair Brief: {}", s.title);
    let _ = writeln!(out);
    let _ = writeln!(out, "- **ID:** `{}`", s.id);
    let _ = writeln!(out, "- **Fingerprint:** `{}`", s.fingerprint);
    let _ = writeln!(out, "- **Kind:** `{}`", s.kind.as_str());
    let _ = writeln!(out, "- **Category:** {}", s.category);
    let _ = writeln!(out, "- **Status:** {state_label}");
    let _ = writeln!(
        out,
        "- **Impact:** {} occurrence(s), ~+{} extra turn(s), ~{} wasted token(s)",
        s.occurrences, s.extra_turns_est, s.wasted_tokens
    );
    if !s.projects.is_empty() {
        let _ = writeln!(out, "- **Projects:** {}", s.projects.join(", "));
    }
    if !s.surfaces.is_empty() || !s.operations.is_empty() {
        let _ = writeln!(
            out,
            "- **Surfaces / Ops:** {} / {}",
            s.surfaces.join(", "),
            s.operations.join(", ")
        );
    }
    if !s.versions_seen.is_empty() {
        let _ = writeln!(out, "- **Versions Seen:** {}", s.versions_seen.join(", "));
    }
    if let Some(ref note) = s.resolution_note {
        let _ = writeln!(out, "- **Prior Resolution Note:** {note}");
    }

    if !detail.affected_files.is_empty() {
        let shown_f = detail.affected_files.len().min(15);
        let _ = writeln!(out, "\n## Affected Files (showing {shown_f} of {})\n", detail.total_affected_files);
        for f in detail.affected_files.iter().take(15) {
            let _ = writeln!(out, "- `{}` ({}x)", f.file, f.count);
        }
    }

    if let Some(replay_occ) = detail.recent_occurrences.iter().find(|o| !o.turn_replay.is_empty()) {
        let _ = writeln!(out, "\n## Mini Turn Replay\n");
        for step in &replay_occ.turn_replay {
            let _ = writeln!(
                out,
                "{}. **Turn {} ({}, `{}`):** {} *(bytes={}, in={}t, cache={}t, out={}t)*",
                step.turn,
                step.turn,
                step.role,
                step.tool,
                step.summary,
                step.bytes,
                step.input_tokens,
                step.cache_read_tokens,
                step.output_tokens
            );
        }
    }

    let _ = writeln!(
        out,
        "\n## Recent Occurrences (showing up to 5 of {}; use /api/logs?problem_id={} for 100%)\n",
        detail.total_occurrences, s.id
    );
    for (i, occ) in detail.recent_occurrences.iter().take(5).enumerate() {
        let _ = writeln!(
            out,
            "### Sample {} — `{}` ({} / {}, wasted={}t)\n",
            i + 1,
            occ.file_path,
            occ.surface,
            occ.operation,
            occ.wasted_tokens
        );
        let fence = safe_fence(&occ.message);
        let _ = writeln!(out, "{fence}text\n{}\n{fence}\n", occ.message);
    }

    let _ = writeln!(out, "## Recommended Verification Loop\n");
    let _ = writeln!(out, "1. Reproduce the exact failure or silent turn-tax pattern with a failing TDD test.");
    let _ = writeln!(out, "2. Fix the root cause cleanly without relaxing validation guards or caps.");
    let _ = writeln!(out, "3. Mark problem `{}` as `solved` with `fixedInVersion`, `fixedCommit`, and a short `resolutionNote`.", s.id);
    out
}

fn safe_fence(body: &str) -> &'static str {
    if body.contains("````") {
        "`````"
    } else if body.contains("```") {
        "````"
    } else {
        "```"
    }
}
