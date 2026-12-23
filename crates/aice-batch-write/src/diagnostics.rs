use std::path::Path;

use aice_governance::OutputSurface;
use aice_lang_registry::{FirewallDiagnostic, LanguageId};

const MAX_CONTEXT_LINES: usize = 25;
const MAX_DIAG_WINDOWS: usize = 3;
const MAX_CONTEXT_LINE_CHARS: usize = 300;

fn push_ctx_line(out: &mut String, ln: usize, raw: &str) {
    if raw.chars().count() > MAX_CONTEXT_LINE_CHARS {
        let prefix: String = raw.chars().take(MAX_CONTEXT_LINE_CHARS).collect();
        out.push_str(&format!("{ln}│ {prefix}...\n"));
    } else {
        out.push_str(&format!("{ln}│ {raw}\n"));
    }
}

pub fn format_context_window(src: &str, start_line: usize, end_line: usize) -> String {
    let lines: Vec<&str> = src.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let total = lines.len();
    if total == 0 {
        return String::new();
    }
    let s = start_line.clamp(1, total);
    let e = end_line.clamp(s, total);
    let ctx_s = s.saturating_sub(5).max(1);
    let ctx_e = (e + 5).min(total);
    let mut out = format!("Context around L{s}-L{e} (±5 lines):\n");
    if ctx_e - ctx_s < MAX_CONTEXT_LINES {
        for ln in ctx_s..=ctx_e {
            push_ctx_line(&mut out, ln, lines[ln - 1]);
        }
    } else {
        let head_count = (MAX_CONTEXT_LINES - 1) / 2;
        let tail_count = MAX_CONTEXT_LINES - 1 - head_count;
        let head_end = (ctx_s + head_count - 1).min(total);
        let tail_start = ctx_e.saturating_sub(tail_count - 1).max(head_end + 1);
        for ln in ctx_s..=head_end {
            push_ctx_line(&mut out, ln, lines[ln - 1]);
        }
        let omitted = tail_start.saturating_sub(head_end + 1);
        if omitted > 0 {
            out.push_str(&format!("... ({omitted} lines omitted) ...\n"));
        }
        for ln in tail_start..=ctx_e {
            push_ctx_line(&mut out, ln, lines[ln - 1]);
        }
    }
    out
}

pub(crate) fn format_diagnostics_context(src: &str, diagnostics: &[FirewallDiagnostic]) -> String {
    let lines: Vec<&str> = src.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let total = lines.len();
    if total == 0 {
        return String::new();
    }
    let mut windows: Vec<(usize, usize)> = Vec::new();
    for d in diagnostics {
        let ln = d.line.clamp(1, total);
        if let Some(w) = windows.iter_mut().find(|(ws, we)| {
            let ns = (*ws).min(ln);
            let ne = (*we).max(ln);
            ln <= *we + 10 && ln + 10 >= *ws && ne - ns <= 14
        }) {
            w.0 = w.0.min(ln);
            w.1 = w.1.max(ln);
        } else if windows.len() < MAX_DIAG_WINDOWS {
            windows.push((ln, ln));
        }
    }
    if windows.is_empty() {
        windows.push((1, 1));
    }
    let radius = if windows.len() >= 3 { 3 } else { 5 };
    let mut emitted = 0usize;
    let mut out = String::new();
    for (ws, we) in windows {
        if emitted >= MAX_CONTEXT_LINES {
            break;
        }
        let ctx_s = ws.saturating_sub(radius).max(1);
        let max_ctx_e = (we + radius).min(total);
        let budget = MAX_CONTEXT_LINES - emitted;
        let ctx_e = max_ctx_e.min(ctx_s + budget - 1);
        out.push_str(&format!("Context around L{ws}-L{we} (±{radius} lines):\n"));
        for ln in ctx_s..=ctx_e {
            push_ctx_line(&mut out, ln, lines[ln - 1]);
            emitted += 1;
        }
    }
    out
}

fn firewall_lang_label(path: Option<&Path>, lang: LanguageId) -> &'static str {
    if lang == LanguageId::PlainText
        && let Some(p) = path
        && let Some(sfc) = aice_ast_engine::sfc_lang_label(p)
    {
        return sfc;
    }
    lang.canonical_name()
}

pub(crate) fn summarize_firewall_diagnostics(
    lang: LanguageId,
    diagnostics: &[FirewallDiagnostic],
) -> (usize, usize, String) {
    summarize_firewall_diagnostics_for_path(None, lang, diagnostics)
}

pub(crate) fn summarize_firewall_diagnostics_for_path(
    path: Option<&Path>,
    lang: LanguageId,
    diagnostics: &[FirewallDiagnostic],
) -> (usize, usize, String) {
    let first_line = diagnostics.first().map(|d| d.line.max(1)).unwrap_or(1);
    let first_col = diagnostics.first().map(|d| d.column.max(1)).unwrap_or(1);
    let items: Vec<String> = diagnostics
        .iter()
        .take(5)
        .map(|d| format!("Line {}:{} - {}", d.line, d.column, d.message))
        .collect();
    let summary = if items.is_empty() {
        "Syntax error".to_string()
    } else {
        items.join("; ")
    };
    (
        first_line,
        first_col,
        format!("SyntaxFirewall rejected ({}): {summary}", firewall_lang_label(path, lang)),
    )
}

pub fn format_firewall_diagnostics(
    display_path: &Path,
    lang: LanguageId,
    src: &str,
    diagnostics: &[FirewallDiagnostic],
) -> String {
    let items: Vec<String> = diagnostics
        .iter()
        .take(5)
        .map(|d| format!("Line {}:{} - {}", d.line, d.column, d.message))
        .collect();
    let summary = if items.is_empty() {
        "Syntax error".to_string()
    } else {
        items.join("; ")
    };
    let ctx = format_diagnostics_context(src, diagnostics);
    let tail = crate::hunk_mismatch::leaked_mcp_tail_hint(src)
        .map(|h| format!("\nHint: {h}"))
        .unwrap_or_default();
    format!(
        "SyntaxFirewall rejected {} ({}): {}{tail}\n{}",
        display_path.display(),
        firewall_lang_label(Some(display_path), lang),
        summary,
        ctx
    )
}

pub fn format_range_rejected(
    display_path: &Path,
    start: usize,
    end: usize,
    msg: &str,
    src: &str,
) -> String {
    let ctx = format_context_window(src, start, end);
    format!(
        "Line-range splice (L{start}-L{end}) rejected in {}: {msg}\n{ctx}",
        display_path.display()
    )
}

pub fn format_delete_target_required(display_path: &Path) -> String {
    format_delete_target_required_for_surface(display_path, OutputSurface::Cli)
}

pub fn format_delete_target_required_for_surface(
    display_path: &Path,
    surface: OutputSurface,
) -> String {
    let p = display_path.display();
    if surface == OutputSurface::Mcp {
        format!(
            "Cannot delete without a target symbol or line range on '{p}'. Use === {p}:<symbol>:delete === (or === {p}:L1-L10:delete ===) to remove symbols/lines; to remove a whole file from disk, delete it via shell `rm` (aice_splice edits file contents only)."
        )
    } else {
        format!(
            "Cannot delete without a target symbol or line range on '{p}'. Use --delete <symbol|Lstart-Lend> or === {p}:<symbol>:delete === to remove symbols/lines; to remove a whole file from disk, use shell `rm` (or pass === {p}:delete --force === to empty the file)."
        )
    }
}

pub fn format_empty_wipe_rejected(display_path: &Path) -> String {
    let p = display_path.display();
    format!(
        "Refusing to wipe non-empty file '{p}' with empty content without :overwrite --force. Use --delete <symbol|Lstart-Lend> or === {p}:<symbol>:delete === to remove symbols/lines, or pass :overwrite --force to truncate."
    )
}

pub fn format_existing_overwrite_rejected(display_path: &Path, line_count: usize) -> String {
    let p = display_path.display();
    if line_count > 25 {
        format!(
            "Target file '{p}' already exists ({line_count} lines, >25L guard); splice surgically with <<<\\n<old>\\n===\\n<new>\\n>>> hunk or === {p}:<symbol> ===, use --delete / :delete to remove symbols/lines, or pass === {p}:overwrite --force === (CLI: --overwrite --force) for a full rewrite."
        )
    } else {
        format!(
            "Target file '{p}' already exists ({line_count} lines); splice surgically with <<<\\n<old>\\n===\\n<new>\\n>>> hunk or === {p}:<symbol> ===, use --delete / :delete to remove symbols/lines, or pass === {p}:overwrite === (CLI: --overwrite) for a full rewrite."
        )
    }
}
