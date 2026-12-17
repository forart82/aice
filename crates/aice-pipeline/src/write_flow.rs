use aice_batch_write::{
    SpliceJsonWire, TOKENS_SAVED_PLACEHOLDER, execute_batch_write, format_splice_json_with_wire,
};
use aice_governance::{Governed, OperationTargets, WriteOp};
use aice_lang_registry::detect_language;
use aice_telemetry::{TelemetryOpKind, count_cl100k};

use crate::lang_meta::{rel_path_label, telemetry_lang_name};
use crate::state::{Executed, PipelineError, PipelineResult, SealRichMeta};
use crate::write_diff::{
    compute_splice_diff, inject_diff_field, refine_hunk_json_info, snapshot_authorized_text,
    strip_false_dry_run_prefix,
};

pub(crate) fn run(
    governed: &Governed,
    op: &WriteOp,
) -> Result<PipelineResult<Executed>, PipelineError> {
    crate::write_guard::validate_write_op_selectors(governed.cwd(), op)
        .map_err(PipelineError::Execution)?;
    let mut effective_op = op.clone();
    if effective_op.code.is_none()
        && effective_op.body.is_none()
        && effective_op.template.is_none()
        && let Some(from) = &effective_op.from_file
    {
        let abs = if from.is_absolute() {
            from.clone()
        } else {
            governed.cwd().join(from)
        };
        if let Some(auth) = governed
            .authorized_paths()
            .iter()
            .find(|ap| ap.requested == abs || ap.canonical == abs)
        {
            let content = std::fs::read_to_string(&auth.canonical).map_err(|e| {
                PipelineError::Execution(format!("failed to read --from {}: {e}", from.display()))
            })?;
            effective_op.code = Some(content);
        }
    }

    let pre_disk = if effective_op.json {
        snapshot_authorized_text(governed)
    } else {
        Default::default()
    };
    let report = execute_batch_write(governed, &effective_op).map_err(PipelineError::Execution)?;
    if report.exit_code != 0 && effective_op.path.is_none() && effective_op.target_paths().is_empty()
    {
        return Err(PipelineError::Execution(report.emitted_output));
    }
    let kind = if op.create {
        TelemetryOpKind::Create
    } else {
        TelemetryOpKind::Splice
    };

    let root = governed.project_root();
    let file_label = if report.multi_files.len() > 1 {
        "<batch-splice>".to_string()
    } else if let Some(first) = report.multi_files.first() {
        first.clone()
    } else {
        op.path
            .as_ref()
            .map(|p| {
                let abs = if p.is_absolute() { p.clone() } else { governed.cwd().join(p) };
                rel_path_label(root, &abs)
            })
            .unwrap_or_else(|| report.file_label.clone())
    };

    let language = if report.multi_files.len() > 1 {
        Some("Multi".to_string())
    } else if let Some(lang) = report.primary_lang {
        Some(telemetry_lang_name(lang).to_string())
    } else {
        op.path
            .as_ref()
            .map(|p| {
                let sample = effective_op
                    .code
                    .as_deref()
                    .or(effective_op.body.as_deref())
                    .or(effective_op.template.as_deref())
                    .unwrap_or(&report.raw_baseline);
                telemetry_lang_name(detect_language(p, sample)).to_string()
            })
            .or_else(|| Some("Multi".to_string()))
    };

    let trivia_tokens = if report.preserved_trivia_text.is_empty() {
        0
    } else {
        count_cl100k(&report.preserved_trivia_text)
    };
    let base_tok = count_cl100k(&report.raw_baseline) as isize;
    let realistic_base_tok = report
        .realistic_native_payload
        .as_deref()
        .map(|p| (count_cl100k(p) as isize).min(base_tok))
        .unwrap_or(base_tok);
    let has_written = report.exit_code == 0 || !report.written_files.is_empty();
    let (native_wire_tok, aice_wire_tok) = if has_written {
        (
            count_cl100k(&report.native_write_input),
            count_cl100k(&report.aice_write_input),
        )
    } else {
        (0, 0)
    };
    let wire_out_delta = native_wire_tok as isize - aice_wire_tok as isize;
    let write_wire_payloads = has_written.then(|| {
        (
            report.native_write_input.clone(),
            report.aice_write_input.clone(),
        )
    });
    let mut meta = SealRichMeta {
        language,
        multi_files: report.multi_files,
        realistic_native_payload: report.realistic_native_payload,
        preserved_trivia_tokens: trivia_tokens,
        write_wire_payloads,
        ..SealRichMeta::default()
    };

    let stdout_payload = if report.exit_code == 2 || (!has_written && report.exit_code != 0) {
        let payloads = effective_op.inline_payloads();
        if !payloads.is_empty() {
            meta.wasted_input_tokens = Some(count_cl100k(&payloads.join("\n")));
        }
        if let Some(info) = report.json_info {
            format_splice_json_with_wire(&info, 0, 0, 0, None)
        } else {
            let diag = if report.emitted_output.ends_with('\n') {
                report.emitted_output
            } else {
                format!("{}\n", report.emitted_output)
            };
            meta.stderr_payload = if diag.starts_with("ERR ") {
                format!("❌ Error splicing {file_label}:\n{diag}")
            } else {
                format!("❌ Error splicing {file_label}: {diag}")
            };
            String::new()
        }
    } else if let Some(mut info) = report.json_info {
        refine_hunk_json_info(&mut info, &pre_disk);
        let diff_str = op.diff.then(|| compute_splice_diff(&info, &pre_disk, op.dry_run));
        let info_trivia = if info.preserved_trivia_text.is_empty() {
            0
        } else {
            count_cl100k(&info.preserved_trivia_text)
        };
        let mut saved = 0isize;
        let mut realistic_saved = realistic_base_tok - base_tok;
        let mut net_wire = wire_out_delta;
        let render_json = |s: isize, rs: isize, nw: isize| -> String {
            let base = format_splice_json_with_wire(
                &info,
                s,
                info_trivia,
                rs,
                Some(SpliceJsonWire {
                    native_write_input_tokens: native_wire_tok,
                    aice_write_input_tokens: aice_wire_tok,
                    net_wire_tokens_saved: nw,
                }),
            );
            match &diff_str {
                Some(d) => inject_diff_field(base, d),
                None => base,
            }
        };
        let mut rendered = render_json(saved, realistic_saved, net_wire);
        for _ in 0..6 {
            let out_tok = count_cl100k(&rendered) as isize;
            let next_saved = base_tok - out_tok;
            let next_realistic = realistic_base_tok - out_tok;
            let next_wire = wire_out_delta - out_tok;
            if next_saved == saved
                && next_realistic == realistic_saved
                && next_wire == net_wire
            {
                break;
            }
            saved = next_saved;
            realistic_saved = next_realistic;
            net_wire = next_wire;
            rendered = render_json(saved, realistic_saved, net_wire);
        }
        rendered
    } else if report.banner_needs_tokens {
        let mut saved = 0isize;
        let mut rendered = report.emitted_output.replace(TOKENS_SAVED_PLACEHOLDER, "0");
        for _ in 0..6 {
            let out_tok = count_cl100k(&rendered) as isize;
            let next_saved = wire_out_delta - out_tok;
            if next_saved == saved {
                break;
            }
            saved = next_saved;
            rendered = report
                .emitted_output
                .replace(TOKENS_SAVED_PLACEHOLDER, &saved.to_string());
        }
        if op.diff && !op.dry_run {
            strip_false_dry_run_prefix(&rendered)
        } else {
            rendered
        }
    } else if op.diff && !op.dry_run {
        strip_false_dry_run_prefix(&report.emitted_output)
    } else {
        report.emitted_output
    };

    let record_ledger = if report.exit_code == 2 && report.is_batch_rollback {
        false
    } else {
        !op.dry_run
    };

    Ok(PipelineResult::seal_rich(
        governed,
        kind,
        file_label,
        report.raw_baseline,
        stdout_payload,
        report.exit_code,
        record_ledger,
        true,
        meta,
    ))
}
