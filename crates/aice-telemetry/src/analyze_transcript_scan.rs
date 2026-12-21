use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::analyze_transcript::{normalize_path_str, workspace_matches_root};
use crate::analyze_transcript_db::{
    agy_db_roots, claude_encoded_dir_matches, extract_agy_uuid_from_path, load_agy_db_workspaces,
};
use crate::env::std_env;

const MAX_TRANSCRIPT_FILES: usize = 512;
const MAX_PER_SOURCE_FILES: usize = 512;
const MAX_PER_DIR_SCAN_FILES: usize = 2048;
const MAX_DIR_DEPTH: usize = 12;
const MAX_TRANSCRIPT_LINE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TranscriptSource {
    AntigravityCli,
    AntigravityIde,
    ClaudeCode,
    Codex,
    Explicit,
}

pub(crate) fn default_transcript_sources() -> Vec<(TranscriptSource, PathBuf)> {
    let mut sources = Vec::new();
    let push_uniq = |list: &mut Vec<(TranscriptSource, PathBuf)>, src: TranscriptSource, p: PathBuf| {
        if !list.iter().any(|(_, existing)| existing == &p) {
            list.push((src, p));
        }
    };
    if let Some(claude_cfg) = std_env("CLAUDE_CONFIG_DIR") {
        push_uniq(&mut sources, TranscriptSource::ClaudeCode, PathBuf::from(claude_cfg).join("projects"));
    }
    if let Some(agy_dir) = std_env("ANTIGRAVITY_APP_DATA_DIR") {
        let a = PathBuf::from(agy_dir);
        let src = if a.to_string_lossy().contains("antigravity-cli") {
            TranscriptSource::AntigravityCli
        } else {
            TranscriptSource::AntigravityIde
        };
        push_uniq(&mut sources, src, a.join("brain"));
    }
    if let Some(home) = std_env("HOME") {
        let h = PathBuf::from(home);
        push_uniq(&mut sources, TranscriptSource::AntigravityCli, h.join(".gemini/antigravity-cli/brain"));
        push_uniq(&mut sources, TranscriptSource::AntigravityIde, h.join(".gemini/antigravity/brain"));
        push_uniq(&mut sources, TranscriptSource::ClaudeCode, h.join(".claude/projects"));
        push_uniq(&mut sources, TranscriptSource::Codex, h.join(".codex/sessions"));
    }
    sources
}

fn default_transcript_dirs() -> Vec<PathBuf> {
    default_transcript_sources().into_iter().map(|(_, p)| p).collect()
}

pub(crate) fn is_agy_brain_dir(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| n == "brain")
}

pub(crate) fn collect_dir_transcripts(dir: &Path, out: &mut Vec<(Option<SystemTime>, PathBuf)>) {
    if !dir.is_dir() {
        return;
    }
    if is_agy_brain_dir(dir) {
        collect_agy_brain_direct(dir, out);
    } else {
        let mut visited = BTreeSet::new();
        collect_jsonl(dir, 0, &mut visited, out);
    }
}

fn collect_agy_brain_direct(brain_dir: &Path, out: &mut Vec<(Option<SystemTime>, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(brain_dir) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        let is_dir = entry
            .file_type()
            .map(|ft| ft.is_dir() || (!ft.is_file() && p.is_dir()))
            .unwrap_or_else(|_| p.is_dir());
        if is_dir {
            let logs = p.join(".system_generated").join("logs");
            let primary = logs.join("transcript.jsonl");
            if let Ok(meta) = std::fs::metadata(&primary)
                && meta.is_file()
            {
                out.push((meta.modified().ok(), primary));
                continue;
            }
            let fallback = logs.join("transcript_full.jsonl");
            if let Ok(meta) = std::fs::metadata(&fallback)
                && meta.is_file()
            {
                out.push((meta.modified().ok(), fallback));
            }
        } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl")
            && let Ok(meta) = std::fs::metadata(&p)
            && meta.is_file()
        {
            out.push((meta.modified().ok(), p));
        }
    }
}

pub fn discover_transcript_files(explicit_dir: Option<&Path>) -> Vec<PathBuf> {
    if let Some(d) = explicit_dir {
        return collect_single_dir(d, MAX_TRANSCRIPT_FILES);
    }
    if let Some(env_d) = std_env("AICE_TRANSCRIPTS_DIR") {
        return collect_single_dir(Path::new(&env_d), MAX_TRANSCRIPT_FILES);
    }
    discover_transcript_files_in_dirs(&default_transcript_dirs(), &agy_db_roots(), None)
}

pub fn discover_transcript_files_for_project(
    explicit_dir: Option<&Path>,
    project_root: &Path,
) -> Vec<PathBuf> {
    if explicit_dir.is_some() || std_env("AICE_TRANSCRIPTS_DIR").is_some() {
        return discover_transcript_files(explicit_dir);
    }
    discover_transcript_files_in_dirs(&default_transcript_dirs(), &agy_db_roots(), Some(project_root))
}

pub fn discover_transcript_files_in_dirs(
    dirs: &[PathBuf],
    db_roots: &[PathBuf],
    project_root: Option<&Path>,
) -> Vec<PathBuf> {
    let norm_root = project_root.map(|r| normalize_path_str(&r.display().to_string()));
    let db_ws = if project_root.is_some() {
        load_agy_db_workspaces(db_roots)
    } else {
        Default::default()
    };
    let mut out: Vec<(Option<SystemTime>, PathBuf)> = Vec::new();
    let mut seen = BTreeSet::new();
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        let mut per_dir = Vec::new();
        collect_dir_transcripts(dir, &mut per_dir);
        per_dir.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut kept_unmatched = 0usize;
        for (mtime, p) in per_dir {
            let matches_hint = match (project_root, norm_root.as_deref()) {
                (Some(pr), Some(nr)) => {
                    claude_encoded_dir_matches(&p, nr)
                        || extract_agy_uuid_from_path(&p).is_some_and(|uuid| {
                            db_ws.get(&uuid).is_some_and(|uris| {
                                uris.iter().any(|u| workspace_matches_root(u, nr, pr))
                            })
                        })
                }
                _ => false,
            };
            if matches_hint {
                if seen.insert(p.clone()) {
                    out.push((mtime, p));
                }
            } else if kept_unmatched < MAX_PER_SOURCE_FILES && seen.insert(p.clone()) {
                kept_unmatched += 1;
                out.push((mtime, p));
            }
        }
    }
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    out.into_iter().map(|(_, p)| p).collect()
}

fn collect_single_dir(dir: &Path, limit: usize) -> Vec<PathBuf> {
    if !dir.is_dir() {
        return Vec::new();
    }
    let mut per_dir = Vec::new();
    collect_dir_transcripts(dir, &mut per_dir);
    sort_and_truncate_by_mtime(&mut per_dir, MAX_PER_DIR_SCAN_FILES.min(limit));
    per_dir.into_iter().map(|(_, p)| p).collect()
}

#[derive(Eq, PartialEq, Ord, PartialOrd)]
enum DirIdentity {
    #[cfg(unix)]
    DevIno(u64, u64),
    Canon(PathBuf),
}

fn dir_identity(p: &Path) -> Option<DirIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::metadata(p) {
            return Some(DirIdentity::DevIno(m.dev(), m.ino()));
        }
    }
    std::fs::canonicalize(p).ok().map(DirIdentity::Canon)
}

fn collect_jsonl(
    dir: &Path,
    depth: usize,
    visited: &mut BTreeSet<DirIdentity>,
    out: &mut Vec<(Option<SystemTime>, PathBuf)>,
) {
    if depth > MAX_DIR_DEPTH {
        return;
    }
    if let Some(id) = dir_identity(dir)
        && !visited.insert(id)
    {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut has_primary_transcript = false;
    let mut local_files = Vec::new();
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name();
        let name_s = name.to_string_lossy();
        let Ok(meta) = std::fs::metadata(&p) else { continue };
        if meta.is_dir() {
            if name_s == "chunks" && dir.file_name().is_some_and(|n| n == "logs") {
                continue;
            }
            subdirs.push(p);
        } else if meta.is_file() && p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            if name_s == "transcript.jsonl" {
                has_primary_transcript = true;
            }
            local_files.push((meta.modified().ok(), name_s.into_owned(), p));
        }
    }
    for (mtime, name_s, p) in local_files {
        if has_primary_transcript && name_s == "transcript_full.jsonl" {
            continue;
        }
        out.push((mtime, p));
    }
    for sub in subdirs {
        collect_jsonl(&sub, depth + 1, visited, out);
    }
}

fn sort_and_truncate_by_mtime(items: &mut Vec<(Option<SystemTime>, PathBuf)>, limit: usize) {
    items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    items.truncate(limit);
}

pub(crate) fn read_bounded_line(
    reader: &mut BufReader<std::fs::File>,
    buf: &mut Vec<u8>,
) -> std::io::Result<bool> {
    buf.clear();
    loop {
        let avail = reader.fill_buf()?;
        if avail.is_empty() {
            return Ok(!buf.is_empty());
        }
        if let Some(nl) = avail.iter().position(|&b| b == b'\n') {
            if buf.len() + nl <= MAX_TRANSCRIPT_LINE_BYTES {
                buf.extend_from_slice(&avail[..nl]);
            } else {
                buf.clear();
            }
            reader.consume(nl + 1);
            return Ok(true);
        }
        let len = avail.len();
        if buf.len() + len <= MAX_TRANSCRIPT_LINE_BYTES {
            buf.extend_from_slice(avail);
        }
        reader.consume(len);
    }
}
