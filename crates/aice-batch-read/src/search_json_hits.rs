use aice_ast_engine::git_meta::GitMetaReport;
use aice_governance::escape_json_str;

use crate::context_frame::format_relation_item;
use crate::search_enrich::EnrichedSearchHit;

pub(crate) fn push_hits_json(hits: &[EnrichedSearchHit], out: &mut String) {
    out.push('[');
    for (i, h) in hits.iter().enumerate() {
        if i > 0 {
            out.push_str(",\n    ");
        } else {
            out.push_str("\n    ");
        }
        push_single_hit_json(h, out);
    }
    if !hits.is_empty() {
        out.push_str("\n  ");
    }
    out.push(']');
}

fn push_single_hit_json(h: &EnrichedSearchHit, out: &mut String) {
    let f = &h.frame;
    out.push_str(&format!("{{\"rank\": {}, \"score\": {}, \"path\": ", h.rank, h.score));
    escape_json_str(&f.path, out);

    out.push_str(", \"lines\": ");
    match f.line_range {
        Some((s, e)) => out.push_str(&format!("[{s}, {e}]")),
        None => out.push_str("null"),
    }

    out.push_str(", \"lang\": ");
    push_opt_str(f.lang.as_deref(), out);

    out.push_str(", \"symbol\": ");
    push_opt_str(f.symbol.as_deref(), out);

    out.push_str(", \"git\": ");
    match &f.git {
        Some(g) => push_git_json(g, out),
        None => out.push_str("null"),
    }

    out.push_str(", \"relations\": {\"uses\": ");
    let uses_s: Vec<String> = f.uses.iter().map(format_relation_item).collect();
    push_str_vec(&uses_s, out);
    out.push_str(", \"usedBy\": ");
    let used_by_s: Vec<String> = f.used_by.iter().map(format_relation_item).collect();
    push_str_vec(&used_by_s, out);
    out.push('}');

    out.push_str(", \"alsoIn\": [");
    for (idx, sib) in f.also_in.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        out.push_str("{\"path\": ");
        escape_json_str(&sib.path, out);
        out.push_str(&format!(", \"line\": {}, \"symbol\": ", sib.line.max(1)));
        escape_json_str(&sib.symbol, out);
        out.push_str(", \"tag\": ");
        escape_json_str(&sib.format_tag(), out);
        out.push('}');
    }
    out.push(']');

    out.push_str(", \"idioms\": ");
    let clean_idioms = f
        .idioms_legend
        .as_deref()
        .map(|s| s.strip_prefix("// idioms:").map(str::trim).unwrap_or(s.trim()))
        .filter(|s| !s.is_empty());
    push_opt_str(clean_idioms, out);

    out.push_str(", \"code\": ");
    escape_json_str(h.code.trim_end_matches('\n'), out);
    out.push('}');
}

fn push_git_json(g: &GitMetaReport, out: &mut String) {
    out.push_str("{\"hash\": ");
    escape_json_str(&g.latest.hash, out);
    out.push_str(", \"age\": ");
    escape_json_str(&g.latest.age, out);
    out.push_str(", \"author\": ");
    escape_json_str(&g.latest.author, out);
    out.push_str(", \"subject\": ");
    escape_json_str(&g.latest.subject, out);
    out.push_str(", \"line\": ");
    match g.latest.line {
        Some(ln) => out.push_str(&ln.to_string()),
        None => out.push_str("null"),
    }
    out.push_str(&format!(", \"dirty\": {}, \"churn30d\": {}}}", g.latest.dirty, g.file_churn_30d));
}

fn push_opt_str(v: Option<&str>, out: &mut String) {
    match v {
        Some(s) => escape_json_str(s, out),
        None => out.push_str("null"),
    }
}

fn push_str_vec(items: &[String], out: &mut String) {
    out.push('[');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        escape_json_str(item, out);
    }
    out.push(']');
}
