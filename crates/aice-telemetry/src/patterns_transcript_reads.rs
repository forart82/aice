use std::collections::BTreeSet;

use crate::patterns::RawProblemEvent;
use crate::patterns_transcript_args::strip_selector_suffix;
use crate::patterns_transcript_extract::TranscriptRecordLite;
use crate::patterns_transcript_hydrate::is_splice_failure_output;
use crate::patterns_transcript_rules::{
    is_client_mcp_error_text, is_cmd_failure_record, is_error_record,
};

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileOutputFingerprint {
    pub span: Option<(usize, usize)>,
    pub body_hash: u64,
    pub is_capped: bool,
    pub body_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileOutputSection {
    pub path: String,
    pub span: Option<(usize, usize)>,
    pub body_hash: u64,
    pub is_outlined: bool,
    pub is_capped: bool,
    pub body_truncated: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct SeenReadEntry {
    pub turn: usize,
    pub inv_idx: usize,
    pub is_outline: bool,
    pub is_aice: bool,
    pub req_range: Option<(usize, usize)>,
    pub eff_range: Option<(usize, usize)>,
    pub symbol: Option<String>,
    pub fp: Option<FileOutputFingerprint>,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingDupEvent {
    pub event_idx: usize,
    pub turn: usize,
    pub inv_idx: usize,
    pub target_key: String,
    pub req_range: Option<(usize, usize)>,
    pub symbol: Option<String>,
}

#[derive(Default)]
pub(crate) struct TranscriptEventLog {
    events: Vec<RawProblemEvent>,
    turns: Vec<usize>,
    can_claim: Vec<bool>,
    retracted: Vec<bool>,
    pub pending_dups: Vec<PendingDupEvent>,
}

impl TranscriptEventLog {
    pub(crate) fn push(&mut self, turn: usize, can_claim: bool, ev: RawProblemEvent) -> usize {
        let idx = self.events.len();
        self.events.push(ev);
        self.turns.push(turn);
        self.can_claim.push(can_claim);
        self.retracted.push(false);
        idx
    }

    pub(crate) fn push_dup(
        &mut self,
        turn: usize,
        inv_idx: usize,
        target_key: String,
        req_range: Option<(usize, usize)>,
        symbol: Option<String>,
        ev: RawProblemEvent,
    ) {
        let event_idx = self.push(turn, true, ev);
        self.pending_dups.push(PendingDupEvent {
            event_idx,
            turn,
            inv_idx,
            target_key,
            req_range,
            symbol,
        });
    }

    pub(crate) fn retract(
        &mut self,
        ev_idx: usize,
        turn: usize,
        claimed_turns: &mut BTreeSet<usize>,
    ) {
        if ev_idx >= self.retracted.len() || self.retracted[ev_idx] {
            return;
        }
        self.retracted[ev_idx] = true;
        let extra = self.events[ev_idx].occurrence.extra_turns;
        if extra > 0 {
            self.events[ev_idx].occurrence.extra_turns = 0;
            if let Some(other) = (0..self.events.len())
                .find(|&j| j != ev_idx && !self.retracted[j] && self.can_claim[j] && self.turns[j] == turn)
            {
                self.events[other].occurrence.extra_turns += extra;
            } else {
                claimed_turns.remove(&turn);
            }
        }
    }

    pub(crate) fn into_events(self) -> Vec<RawProblemEvent> {
        self.events
            .into_iter()
            .zip(self.retracted)
            .filter_map(|(ev, r)| (!r).then_some(ev))
            .collect()
    }
}

pub(crate) fn is_outline_banner_line(raw_line: &str) -> bool {
    if raw_line.starts_with([' ', '\t']) {
        return false;
    }
    let tl = raw_line.trim().to_ascii_lowercase();
    tl.starts_with("// [compacted to :outline")
        || tl.starts_with("[compacted to :outline")
        || tl.starts_with("// auto-outlined")
        || tl.starts_with("auto-outlined ")
}

fn parse_banner_line_span(after_file_prefix: &str) -> Option<(usize, usize)> {
    let start_idx = after_file_prefix.find(" [L")?;
    let inside = &after_file_prefix[start_idx + 3..];
    let end_idx = inside.find(']')?;
    let span_str = &inside[..end_idx];
    if let Some((a, b)) = span_str.split_once('-') {
        let s = a.parse::<usize>().ok()?;
        let e = b.strip_prefix('L').unwrap_or(b).parse::<usize>().ok()?;
        (s >= 1 && e >= s).then_some((s, e))
    } else {
        let s = span_str.parse::<usize>().ok()?;
        (s >= 1).then_some((s, s))
    }
}

fn fnv1a_line(hash: &mut u64, line: &str) {
    for &b in line.as_bytes() {
        *hash ^= u64::from(b);
        *hash = hash.wrapping_mul(FNV_PRIME);
    }
    *hash ^= u64::from(b'\n');
    *hash = hash.wrapping_mul(FNV_PRIME);
}

fn is_volatile_file_meta(trimmed: &str, in_git_block: &mut bool) -> bool {
    if trimmed.starts_with("// git (") {
        *in_git_block = true;
        return true;
    }
    if *in_git_block && trimmed.starts_with("//   ") {
        return true;
    }
    *in_git_block = false;
    trimmed.starts_with("// git:")
        || trimmed.starts_with("// [fuzzy-resolved")
        || trimmed.starts_with("// uses:")
        || trimmed.starts_with("// used-by:")
        || trimmed.starts_with("// also-in:")
        || trimmed.starts_with("// idioms:")
}

/// Extracts per-file delivered `[Lstart-Lend]` spans and content hashes from full unclipped tool output.
pub(crate) fn extract_output_file_sections(output: &str) -> Vec<FileOutputSection> {
    if !output.contains("// file:") {
        return Vec::new();
    }
    let mut sections = Vec::new();
    let mut cur: Option<FileOutputSection> = None;
    let (mut in_meta, mut in_git_block) = (false, false);

    for raw_line in output.lines() {
        let clean = raw_line.trim_end_matches('\r');
        let trimmed = clean.trim();
        if let Some(rest) = trimmed.strip_prefix("// file:") {
            if let Some(sec) = cur.take() {
                sections.push(sec);
            }
            let tok = rest.split_whitespace().next().unwrap_or("").trim_end_matches(':');
            let path = strip_selector_suffix(tok);
            cur = (!path.is_empty()).then(|| FileOutputSection {
                path,
                span: parse_banner_line_span(rest),
                body_hash: FNV_OFFSET,
                is_outlined: false,
                is_capped: false,
                body_truncated: false,
            });
            in_meta = cur.is_some();
            in_git_block = false;
            continue;
        }
        let Some(ref mut sec) = cur else { continue };
        if is_outline_banner_line(clean) {
            sec.is_outlined = true;
            continue;
        }
        let tl = trimmed.to_ascii_lowercase();
        if tl.contains("[capped at inline limit") {
            sec.is_capped = true;
            continue;
        }
        if trimmed.starts_with("<truncated ") && tl.contains(" bytes") {
            sec.body_truncated = true;
            continue;
        }
        if in_meta && is_volatile_file_meta(trimmed, &mut in_git_block) {
            continue;
        }
        in_meta = false;
        in_git_block = false;
        fnv1a_line(&mut sec.body_hash, clean);
    }
    if let Some(sec) = cur {
        sections.push(sec);
    }
    sections
}

/// Gates `is_client_mcp_error_text` strictly on `is_error_record(rec)` so successful `DONE` reads
/// containing `"schema_version"` never falsely evict `seen_reads`, while real MCP errors and real
/// CLI `ERR `/`❌ Error splicing` failures are still detected.
pub(crate) fn is_failed_tool_result(rec: &TranscriptRecordLite, inv_mcp: bool) -> bool {
    let is_err = is_error_record(rec);
    let err_l = if !rec.error_text.is_empty() {
        rec.error_text.to_ascii_lowercase()
    } else if is_err {
        rec.output_text.to_ascii_lowercase()
    } else {
        String::new()
    };
    if (is_err && is_client_mcp_error_text(&err_l, inv_mcp)) || is_cmd_failure_record(rec) {
        return true;
    }
    if rec.output_text.contains("// file:") {
        return false;
    }
    let lower = rec.output_text.to_ascii_lowercase();
    is_splice_failure_output(&rec.output_text)
        || lower.contains("outside allowed project roots")
        || lower.contains("aice is disabled for this project")
}





