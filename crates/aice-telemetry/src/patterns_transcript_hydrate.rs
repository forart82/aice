use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use aice_governance::{JsonValue, parse_json};

use crate::analyze_transcript::normalize_path_str;
use crate::analyze_transcript_scan::read_bounded_line;
use crate::patterns_transcript_extract::{TranscriptRecordLite, extract_turn_record};
use crate::patterns_transcript_reads::SeenReadEntry;
use crate::patterns_transcript_util::targets_match;

const MAX_RETAINED_BUF_CAP: usize = 256 * 1024;
const MEGA_FILE_STREAM_BYTES: u64 = 32 * 1024 * 1024;

/// Lazily hydrates compact Antigravity `transcript.jsonl` lines carrying `"truncated_fields"`
/// from sibling `transcript_full.jsonl` using a forward-only O(1)-RAM cursor.
pub(crate) struct LazyFullLineHydrator {
    full_path: Option<PathBuf>,
    reader: Option<BufReader<File>>,
    next_line_idx: usize,
    buf: Vec<u8>,
}

impl LazyFullLineHydrator {
    pub(crate) fn new(compact_path: &Path) -> Self {
        let full_path = if compact_path.file_name().and_then(|n| n.to_str()) == Some("transcript.jsonl") {
            compact_path
                .parent()
                .map(|d| d.join("transcript_full.jsonl"))
                .filter(|p| p.is_file())
        } else {
            None
        };
        Self { full_path, reader: None, next_line_idx: 0, buf: Vec::new() }
    }

    pub(crate) fn has_sibling(&self) -> bool {
        self.full_path.is_some()
    }

    pub(crate) fn hydrate_line(
        &mut self,
        target_idx: usize,
        compact_step: Option<u64>,
    ) -> Option<BTreeMap<String, JsonValue>> {
        if target_idx < self.next_line_idx {
            return None;
        }
        if self.reader.is_none() {
            let p = self.full_path.as_ref()?;
            let f = File::open(p).ok()?;
            self.reader = Some(BufReader::with_capacity(64 * 1024, f));
        }
        let reader = self.reader.as_mut()?;
        while self.next_line_idx < target_idx {
            if !skip_one_line(reader).ok()? {
                return None;
            }
            self.next_line_idx += 1;
        }
        if !read_bounded_line(reader, &mut self.buf).ok()? {
            return None;
        }
        self.next_line_idx += 1;
        let parsed = std::str::from_utf8(&self.buf)
            .ok()
            .map(str::trim)
            .filter(|s| s.starts_with('{'))
            .and_then(|s| parse_json(s).ok())
            .and_then(|v| v.as_object().cloned());
        if self.buf.capacity() > MAX_RETAINED_BUF_CAP {
            self.buf = Vec::new();
        }
        let full_obj = parsed?;
        if let (Some(cs), Some(fs)) = (
            compact_step,
            full_obj.get("step_index").and_then(JsonValue::as_u64),
        ) && cs != fs
        {
            return None;
        }
        Some(full_obj)
    }
}

/// Zero-copy line skip: discards skipped lines directly in the 64 KiB `BufReader` buffer (O(1) RAM).
fn skip_one_line(reader: &mut BufReader<File>) -> std::io::Result<bool> {
    let mut saw_any = false;
    loop {
        let avail = reader.fill_buf()?;
        if avail.is_empty() {
            return Ok(saw_any);
        }
        saw_any = true;
        if let Some(nl) = avail.iter().position(|&b| b == b'\n') {
            reader.consume(nl + 1);
            return Ok(true);
        }
        let len = avail.len();
        reader.consume(len);
    }
}

/// Returns true only for compact lines whose truncated fields affect telemetry precision:
/// `PLANNER_RESPONSE` with truncated `tool_calls` (e.g. >2KB heredocs) or `GENERIC` with
/// truncated `content` (e.g. wiped middle `next:` cursors or splice error banners).
pub(crate) fn should_hydrate_compact_obj(obj: &BTreeMap<String, JsonValue>) -> bool {
    let Some(tf) = obj.get("truncated_fields").and_then(JsonValue::as_array) else {
        return false;
    };
    if tf.is_empty() {
        return false;
    }
    let rtype = obj.get("type").and_then(JsonValue::as_str).unwrap_or("");
    let has_field = |name: &str| tf.iter().any(|v| v.as_str() == Some(name));
    (rtype == "GENERIC" && has_field("content"))
        || (rtype == "PLANNER_RESPONSE" && has_field("tool_calls"))
}

pub(crate) fn is_splice_failure_output(output: &str) -> bool {
    output.contains("❌ Error splicing")
        || output.starts_with("ERR ")
        || output.contains("\nERR ")
        || output.contains("\r\nERR ")
}

/// Returns true when a follow-up read range continues near a prior cap cursor `next_start`.
pub(crate) fn range_continues_cursor(
    tgt_range: Option<(usize, usize)>,
    next_start: Option<usize>,
) -> bool {
    let Some(ns) = next_start else { return true };
    let Some((s, e)) = tgt_range else { return false };
    let back_ov = ns.saturating_sub(s);
    s <= ns.saturating_add(10) && e >= ns && back_ov <= 30 && (back_ov == 0 || back_ov < e.saturating_sub(ns) + 1)
}

fn range_contains_cursor(range: Option<(usize, usize)>, next_start: usize) -> bool {
    match range {
        Some((s, e)) => next_start >= s && next_start <= e.saturating_add(1),
        None => true,
    }
}

/// Clamps recorded `seen_reads` entries for AICE inline-cap `next:` cursors using invocation
/// and range matching (never blindly clamping `list.last_mut()` on parallel sibling calls!).
pub(crate) fn clamp_seen_reads_for_cursors(
    seen_reads: &mut BTreeMap<String, Vec<SeenReadEntry>>,
    cursors: &[(String, usize)],
    inv_turn: Option<usize>,
    inv_idx: Option<usize>,
) {
    for &(ref cfile, next_start) in cursors {
        let delivered_end = next_start.saturating_sub(1);
        for (k, list) in seen_reads.iter_mut() {
            if !targets_match(k, cfile) {
                continue;
            }
            let pos = if let (Some(t), Some(ii)) = (inv_turn, inv_idx) {
                list.iter()
                    .rposition(|e| e.turn == t && e.inv_idx == ii && !e.is_outline && range_contains_cursor(e.eff_range, next_start))
                    .or_else(|| {
                        list.iter()
                            .rposition(|e| e.turn == t && !e.is_outline && range_contains_cursor(e.eff_range, next_start))
                    })
            } else if let Some(t) = inv_turn {
                list.iter()
                    .rposition(|e| e.turn == t && !e.is_outline && range_contains_cursor(e.eff_range, next_start))
            } else {
                list.iter()
                    .rposition(|e| !e.is_outline && range_contains_cursor(e.eff_range, next_start))
            };
            let Some(idx) = pos else { continue };
            let (matched_turn, matched_inv) = (list[idx].turn, list[idx].inv_idx);
            let drop_matched = match list[idx].eff_range {
                Some((s, _)) => delivered_end < s,
                None => delivered_end == 0,
            };
            if !drop_matched {
                list[idx].eff_range = Some(match list[idx].eff_range {
                    Some((s, e)) => (s, e.min(delivered_end)),
                    None => (1, delivered_end),
                });
            }
            // Drop any later/undelivered slices from this SAME capped invocation (including
            // non-monotonic second slices like `[L2838-L3385, L2220-L2441]` that were never
            // printed because slice 0 capped); parallel sibling calls keep distinct `inv_idx`.
            if inv_idx.is_some() {
                let mut i = 0usize;
                list.retain(|e| {
                    let cur = i;
                    i += 1;
                    if cur == idx { return !drop_matched; }
                    !(e.turn == matched_turn && e.inv_idx == matched_inv && !e.is_outline && cur > idx)
                });
            } else if drop_matched {
                list.remove(idx);
            }
        }
    }
}
pub(crate) fn mega_line_has_signal(raw: &str) -> bool {
    raw.contains("\"tool_calls\"") || raw.contains("\"tool_use\"")
        || raw.contains("\"tool_result\"") || raw.contains("\"function_call\"")
        || raw.contains("\"PLANNER_RESPONSE\"") || raw.contains("\"GENERIC\"")
        || raw.contains("\"USER_INPUT\"") || raw.contains("\"SYSTEM_MESSAGE\"")
        || raw.contains("\"CHECKPOINT\"") || raw.contains("\"CONTEXT_COMPACTION\"")
        || raw.contains("\"session_meta\"") || raw.contains("\"event_msg\"")
        || raw.contains("\"usage\"") || raw.contains("\"error\"")
        || raw.contains("aice") || raw.contains("AICE")
}

/// Streams a transcript JSONL file line-by-line, lazily hydrating `"truncated_fields"`
/// records from sibling `transcript_full.jsonl` with O(1) RAM.
pub(crate) fn stream_transcript_records(
    path: &Path,
    byte_len: u64,
    agy_uuid: Option<&str>,
    stem: &str,
    session_id: &mut String,
    project_root: &mut String,
) -> Option<(Vec<TranscriptRecordLite>, u64)> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut buf = Vec::with_capacity(8192);
    let is_mega = byte_len > MEGA_FILE_STREAM_BYTES;
    let mut hydrator = LazyFullLineHydrator::new(path);
    let (mut line_idx, mut min_ts_ms) = (0usize, u64::MAX);
    let mut records = Vec::new();
    while let Ok(true) = read_bounded_line(&mut reader, &mut buf) {
        let cur_idx = line_idx;
        line_idx += 1;
        let Ok(line) = std::str::from_utf8(&buf) else { continue };
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') { continue; }
        if is_mega && !mega_line_has_signal(trimmed) { continue; }
        let Ok(val) = parse_json(trimmed) else { continue };
        let Some(obj) = val.as_object() else { continue };
        let hydrated = if trimmed.contains("\"truncated_fields\"")
            && hydrator.has_sibling()
            && should_hydrate_compact_obj(obj)
        {
            hydrator.hydrate_line(cur_idx, obj.get("step_index").and_then(JsonValue::as_u64))
        } else {
            None
        };
        let rec = extract_turn_record(hydrated.as_ref().unwrap_or(obj));
        if rec.timestamp_ms > 0 { min_ts_ms = min_ts_ms.min(rec.timestamp_ms); }
        if agy_uuid.is_none() && let Some(ref sid) = rec.session_id && *session_id == stem {
            *session_id = sid.clone();
        }
        if project_root.is_empty() && let Some(ws) = rec.explicit_workspaces.first() {
            *project_root = normalize_path_str(ws);
        }
        records.push(rec);
    }
    Some((records, min_ts_ms))
}

pub(crate) fn is_test_command_impl(cmd: &str) -> bool {
    for seg in crate::analyze_transcript_shell_lex::split_segments(cmd) {
        let lower = seg.text.to_ascii_lowercase();
        let mut toks = lower.split_whitespace().skip_while(|t| {
            (t.contains('=') && !t.starts_with('-'))
                || matches!(*t, "env" | "command" | "time" | "nohup" | "exec")
        });
        let Some(first) = toks.next() else { continue };
        let base = first
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(first)
            .trim_matches(|c| matches!(c, '"' | '\'' | '(' | '{'));
        let rest: Vec<&str> = toks.collect();
        let sub = rest.iter().copied().find(|t| !t.starts_with('-')).unwrap_or("");
        let matched = matches!(
            base,
            "vitest" | "jest" | "pytest" | "tsc" | "node" | "gradlew" | "gradlew.bat"
                | "playwright" | "mypy" | "ruff" | "eslint" | "verify"
        ) || (base == "cargo" && matches!(sub, "test" | "check" | "clippy" | "build" | "nextest"))
            || (base == "go" && matches!(sub, "test" | "vet" | "build"))
            || (base == "aice" && sub == "verify")
            || (matches!(base, "npm" | "pnpm" | "yarn" | "bun")
                && (matches!(sub, "test" | "t" | "check" | "lint" | "typecheck" | "build")
                    || (sub == "run"
                        && rest.iter().any(|t| {
                            matches!(*t, "test" | "typecheck" | "check" | "lint" | "build")
                                || t.starts_with("test:")
                        }))))
            || (matches!(base, "npx" | "bunx")
                && matches!(sub, "vitest" | "jest" | "tsc" | "playwright" | "eslint"))
            || (matches!(base, "python" | "python3")
                && rest.windows(2).any(|w| w[0] == "-m" && matches!(w[1], "pytest" | "unittest" | "mypy" | "ruff")));
        if matched {
            return true;
        }
    }
    false
}
