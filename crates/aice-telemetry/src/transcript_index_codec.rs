use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use aice_governance::{JsonValue, escape_json_str, parse_json};

use crate::patterns::RawProblemEvent;
use crate::patterns_transcript::CachedTranscriptPatterns;
use crate::problems_types::{ProblemKind, ProblemOccurrence, SessionAnomaly, TurnReplayStep};

pub(crate) const TRANSCRIPT_INDEX_SCHEMA_VER: u64 = 5;

pub(crate) fn encode_index_line(
    path: &Path,
    entry: &CachedTranscriptPatterns,
    out: &mut String,
) {
    let _ = write!(out, "{{\"v\":{TRANSCRIPT_INDEX_SCHEMA_VER},\"p\":");
    escape_json_str(&path.to_string_lossy(), out);
    let _ = write!(
        out,
        ",\"mt\":\"{}\",\"sz\":{},\"ts\":{},\"pr\":",
        entry.mtime_ns, entry.byte_len, entry.min_ts_ms
    );
    escape_json_str(&entry.project_root, out);
    out.push_str(",\"ev\":[");
    for (i, ev) in entry.events.iter().enumerate() {
        if i > 0 { out.push(','); }
        encode_raw_event(ev, out);
    }
    out.push_str("],\"cs\":[");
    for (i, (cts, cf)) in entry.cleared_splices.iter().enumerate() {
        if i > 0 { out.push(','); }
        let _ = write!(out, "[{cts},");
        escape_json_str(cf, out);
        out.push(']');
    }
    out.push_str("],\"an\":");
    match &entry.anomaly_candidate {
        Some((an, ants)) => {
            encode_anomaly(an, out);
            let _ = write!(out, ",\"ants\":{ants}}}");
        }
        None => out.push_str("null,\"ants\":0}"),
    }
}

fn encode_raw_event(ev: &RawProblemEvent, out: &mut String) {
    let o = &ev.occurrence;
    out.push_str("{\"fp\":"); escape_json_str(&ev.fingerprint, out);
    out.push_str(",\"ti\":"); escape_json_str(&ev.title, out);
    out.push_str(",\"c\":"); escape_json_str(&ev.category, out);
    out.push_str(",\"k\":"); escape_json_str(ev.kind.as_str(), out);
    let _ = write!(out, ",\"ts\":{},\"pr\":", o.timestamp_ms);
    escape_json_str(&o.project_root, out);
    out.push_str(",\"pn\":"); escape_json_str(&o.project_name, out);
    out.push_str(",\"f\":"); escape_json_str(&o.file_path, out);
    out.push_str(",\"o\":"); escape_json_str(&o.operation, out);
    out.push_str(",\"s\":"); escape_json_str(&o.surface, out);
    out.push_str(",\"a\":"); escape_json_str(&o.agent, out);
    out.push_str(",\"v\":");
    match o.aice_version.as_deref() {
        Some(v) => escape_json_str(v, out),
        None => out.push_str("null"),
    }
    let _ = write!(out, ",\"wt\":{},\"et\":{},\"m\":", o.wasted_tokens, o.extra_turns);
    escape_json_str(&o.message, out);
    out.push_str(",\"tr\":[");
    for (i, st) in o.turn_replay.iter().enumerate() {
        if i > 0 { out.push(','); }
        let _ = write!(out, "{{\"t\":{},\"r\":", st.turn);
        escape_json_str(&st.role, out);
        out.push_str(",\"tl\":"); escape_json_str(&st.tool, out);
        out.push_str(",\"s\":"); escape_json_str(&st.summary, out);
        let _ = write!(
            out,
            ",\"b\":{},\"in\":{},\"ca\":{},\"ou\":{}}}",
            st.bytes, st.input_tokens, st.cache_read_tokens, st.output_tokens
        );
    }
    out.push_str("]}");
}

fn encode_anomaly(a: &SessionAnomaly, out: &mut String) {
    out.push_str("{\"sid\":"); escape_json_str(&a.session_id, out);
    out.push_str(",\"pr\":"); escape_json_str(&a.project_root, out);
    let _ = write!(
        out,
        ",\"t\":{},\"ft\":{},\"rc\":{},\"tpf\":{:.4},\"rpf\":{:.4},\"ms\":{},\"et\":{},\"ts\":{}}}",
        a.turns, a.files_touched, a.read_calls, a.turns_per_file, a.reads_per_file,
        a.max_consecutive_read_streak, a.extra_read_turns, a.timestamp_ms
    );
}

fn j_str(m: &BTreeMap<String, JsonValue>, k: &str) -> String {
    m.get(k).and_then(JsonValue::as_str).unwrap_or("").to_string()
}

fn j_u64(m: &BTreeMap<String, JsonValue>, k: &str) -> u64 {
    m.get(k).and_then(JsonValue::as_u64).unwrap_or(0)
}

fn j_f64(m: &BTreeMap<String, JsonValue>, k: &str) -> f64 {
    match m.get(k) {
        Some(JsonValue::Number(n)) if n.is_finite() => *n,
        _ => 0.0,
    }
}

pub(crate) fn decode_index_line(line: &str) -> Option<(PathBuf, CachedTranscriptPatterns)> {
    let val = parse_json(line).ok()?;
    let m = val.as_object()?;
    if j_u64(m, "v") != TRANSCRIPT_INDEX_SCHEMA_VER {
        return None;
    }
    let path_str = m.get("p").and_then(JsonValue::as_str)?;
    if path_str.is_empty() {
        return None;
    }
    let mtime_ns = match m.get("mt") {
        Some(JsonValue::String(s)) => s.parse::<u128>().ok()?,
        Some(JsonValue::Number(n)) if n.is_finite() && *n >= 0.0 => *n as u128,
        _ => return None,
    };
    let byte_len = j_u64(m, "sz");
    let min_ts_ms = j_u64(m, "ts");
    let project_root = j_str(m, "pr");
    let mut events = Vec::new();
    if let Some(arr) = m.get("ev").and_then(JsonValue::as_array) {
        for item in arr {
            if let Some(ev) = decode_raw_event(item.as_object()?) {
                events.push(ev);
            }
        }
    }
    let anomaly_candidate = match m.get("an").and_then(JsonValue::as_object) {
        Some(am) => {
            let an = SessionAnomaly {
                session_id: j_str(am, "sid"),
                project_root: j_str(am, "pr"),
                turns: j_u64(am, "t") as usize,
                files_touched: j_u64(am, "ft") as usize,
                read_calls: j_u64(am, "rc") as usize,
                turns_per_file: j_f64(am, "tpf"),
                reads_per_file: j_f64(am, "rpf"),
                max_consecutive_read_streak: j_u64(am, "ms") as usize,
                extra_read_turns: j_u64(am, "et") as usize,
                timestamp_ms: j_u64(am, "ts"),
                aice_version: None,
            };
            let ants = j_u64(m, "ants");
            let eff_ts = if ants > 0 { ants } else { an.timestamp_ms };
            Some((an, eff_ts))
        }
        None => None,
    };
    let mut cleared_splices = Vec::new();
    if let Some(arr) = m.get("cs").and_then(JsonValue::as_array) {
        for item in arr {
            if let Some(pair) = item.as_array()
                && pair.len() == 2
                && let Some(cts) = pair[0].as_u64()
                && let Some(cf) = pair[1].as_str()
            {
                cleared_splices.push((cts, cf.to_string()));
            }
        }
    }
    Some((
        PathBuf::from(path_str),
        CachedTranscriptPatterns {
            mtime_ns,
            byte_len,
            min_ts_ms,
            project_root,
            events,
            anomaly_candidate,
            cleared_splices,
        },
    ))
}

fn decode_raw_event(m: &BTreeMap<String, JsonValue>) -> Option<RawProblemEvent> {
    let fp = m.get("fp").and_then(JsonValue::as_str)?.to_string();
    let kind = ProblemKind::from_str(m.get("k").and_then(JsonValue::as_str).unwrap_or("silent_pattern"))
        .unwrap_or(ProblemKind::SilentPattern);
    let mut replay = Vec::new();
    if let Some(arr) = m.get("tr").and_then(JsonValue::as_array) {
        for st in arr {
            let Some(sm) = st.as_object() else { continue };
            replay.push(TurnReplayStep {
                turn: j_u64(sm, "t") as usize,
                role: j_str(sm, "r"),
                tool: j_str(sm, "tl"),
                summary: j_str(sm, "s"),
                bytes: j_u64(sm, "b") as usize,
                input_tokens: j_u64(sm, "in") as usize,
                cache_read_tokens: j_u64(sm, "ca") as usize,
                output_tokens: j_u64(sm, "ou") as usize,
            });
        }
    }
    Some(RawProblemEvent {
        fingerprint: fp,
        title: j_str(m, "ti"),
        category: j_str(m, "c"),
        kind,
        occurrence: ProblemOccurrence {
            timestamp_ms: j_u64(m, "ts"),
            project_root: j_str(m, "pr"),
            project_name: j_str(m, "pn"),
            file_path: j_str(m, "f"),
            operation: j_str(m, "o"),
            surface: j_str(m, "s"),
            agent: j_str(m, "a"),
            aice_version: m.get("v").and_then(JsonValue::as_str).filter(|s| !s.is_empty()).map(str::to_string),
            wasted_tokens: j_u64(m, "wt") as usize,
            extra_turns: j_u64(m, "et") as usize,
            message: j_str(m, "m"),
            turn_replay: replay,
        },
    })
}
