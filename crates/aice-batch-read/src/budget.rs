use std::io::IsTerminal;

use aice_governance::OutputSurface;
use aice_telemetry::{count_cl100k, count_lines};

pub const DEFAULT_MCP_MULTI_BYTE_BUDGET: usize = 8_800;
pub const DEFAULT_CLI_AGENT_BYTE_BUDGET: usize = 8_800;
pub(crate) const DEFAULT_CLI_MULTI_BYTE_BUDGET: usize = 8_800;
pub(crate) const DEFAULT_CLI_SMALL_BATCH_BYTE_BUDGET: usize = 8_800;
pub(crate) const DEFAULT_CLI_TOKEN_BUDGET: usize = 5_000;
pub(crate) const DEFAULT_EXPLICIT_SLICE_TOKEN_BUDGET: usize = 24_000;

fn is_truthy_env_val(val: &str) -> bool {
    let t = val.trim();
    !t.is_empty() && !t.eq_ignore_ascii_case("0") && !t.eq_ignore_ascii_case("false")
}

pub(crate) fn is_coding_agent_env() -> bool {
    std::env::vars().any(|(k, v)| {
        is_truthy_env_val(&v)
            && (k.starts_with("ANTIGRAVITY_")
                || k.starts_with("CLAUDE")
                || k.starts_with("CODEX")
                || matches!(k.as_str(), "AICE_CALLER_AGENT" | "AICE_HOOK_ROUTED"))
    })
}

pub(crate) fn is_interactive_tty() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

pub(crate) fn is_cli_agent_or_non_tty() -> bool {
    is_coding_agent_env() || !is_interactive_tty()
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_cli_agent_cap_for_test(
    surface: OutputSurface,
    full: bool,
    raw: bool,
    json: bool,
    has_max_tokens: bool,
    cand_count: usize,
    has_explicit_selectors: bool,
    agent_env: bool,
    stdout_is_tty: bool,
) -> Option<usize> {
    if raw || json || has_max_tokens {
        return None;
    }
    if surface == OutputSurface::Mcp {
        return Some(DEFAULT_MCP_MULTI_BYTE_BUDGET);
    }
    if !full && (agent_env || !stdout_is_tty) {
        return Some(DEFAULT_CLI_AGENT_BYTE_BUDGET);
    }
    if !has_explicit_selectors && cand_count > 3 {
        return Some(DEFAULT_CLI_MULTI_BYTE_BUDGET);
    }
    if !has_explicit_selectors && (2..=3).contains(&cand_count) {
        return Some(DEFAULT_CLI_SMALL_BATCH_BYTE_BUDGET);
    }
    None
}

pub(crate) fn resolve_discovery_byte_cap(
    surface: OutputSurface,
    full: bool,
    json: bool,
    max_tokens: Option<usize>,
    err_reserve: usize,
) -> Option<usize> {
    if json {
        return None;
    }
    if surface == OutputSurface::Mcp {
        return Some(DEFAULT_MCP_MULTI_BYTE_BUDGET.saturating_sub(err_reserve));
    }
    if !full && max_tokens.is_none() && is_cli_agent_or_non_tty() {
        return Some(DEFAULT_CLI_AGENT_BYTE_BUDGET.saturating_sub(err_reserve));
    }
    None
}

pub(crate) fn effective_token_budget(_surface: OutputSurface, explicit_tokens: Option<usize>) -> usize {
    explicit_tokens.unwrap_or(DEFAULT_CLI_TOKEN_BUDGET)
}

pub(crate) fn effective_read_token_budget(
    surface: OutputSurface,
    explicit_tokens: Option<usize>,
    is_full: bool,
    has_explicit_selectors: bool,
) -> usize {
    if let Some(tokens) = explicit_tokens {
        return tokens;
    }
    if is_full {
        return usize::MAX;
    }
    if has_explicit_selectors {
        return DEFAULT_EXPLICIT_SLICE_TOKEN_BUDGET;
    }
    effective_token_budget(surface, None)
}

pub fn count_cl100k_exact(text: &str) -> usize {
    count_cl100k(text)
}

pub(crate) fn count_lines_exact(text: &str) -> usize {
    count_lines(text)
}

pub fn truncate_to_token_budget(
    text: &str,
    max_tokens: usize,
    overflow_hint: Option<&str>,
) -> (String, bool) {
    if text.is_empty() {
        return (text.to_string(), false);
    }
    if max_tokens == 0 {
        return (String::new(), true);
    }
    if count_cl100k(text) <= max_tokens {
        return (text.to_string(), false);
    }

    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return (String::new(), true);
    }
    let primary_footer = overflow_hint
        .map(|h| format!("{h}\n"))
        .unwrap_or_else(|| "// ... [truncated to token budget]\n".to_string());
    let footer = pick_fitting_footer(&primary_footer, max_tokens);
    let footer_tokens = count_cl100k(&footer);
    let avail = max_tokens.saturating_sub(footer_tokens);

    let mut lo = 0usize;
    let mut hi = lines.len();
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        let candidate = join_lines(&lines[..mid]);
        if count_cl100k(&candidate) <= avail {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }

    let mut out = build_truncated_out(&lines[..lo], &footer);
    while lo > 0 && count_cl100k(&out) > max_tokens {
        lo -= 1;
        out = build_truncated_out(&lines[..lo], &footer);
    }
    (out, true)
}

fn pick_fitting_footer(primary: &str, max_tokens: usize) -> String {
    for cand in [primary, "// ... [truncated]\n", "// ...\n"] {
        if count_cl100k(cand) <= max_tokens {
            return cand.to_string();
        }
    }
    String::new()
}

fn build_truncated_out(kept: &[&str], footer: &str) -> String {
    let mut out = join_lines(kept);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(footer);
    out
}

fn join_lines(lines: &[&str]) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let mut s = lines.join("\n");
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::{count_cl100k_exact, truncate_to_token_budget};

    #[test]
    fn bpe_truncation_stays_within_budget() {
        let mut big = String::new();
        for i in 0..80 {
            big.push_str(&format!("pub fn item_{i}(val: usize) -> usize {{ val + {i} }}\n"));
        }
        let (out, truncated) = truncate_to_token_budget(&big, 60, Some("// +more"));
        assert!(truncated);
        assert!(out.contains("// +more"));
        assert!(count_cl100k_exact(&out) <= 60);
    }
}
