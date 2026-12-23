use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use crate::env::{canonicalize_or_normalize, std_env};
use crate::patterns::is_sentinel_path;
use crate::patterns_transcript_util::is_intentional_outside_read;
use crate::project_filter::{canonical_root_str, normalize_root};
use crate::worktree_resolve::{
    is_hard_ephemeral_path, is_worktree_or_swarm_marker, resolve_worktree_parent_repo,
};

const SUBCRATE_MARKERS: &[&str] = &[
    "/crates/",
    "/packages/",
    "/tools/aice-monitor",
    "/site/backup",
    "/site/src/",
];

const KNOWN_SUBDIR_NAMES: &[&str] = &[
    "crates",
    "packages",
    "tools",
    "apps",
    "site",
    "modules",
    "submodules",
    "libs",
    "services",
];

const CONTAINER_DIRS: &[&str] = &[
    "dev", "projects", "repos", "src", "work", "workspace", "code", "git",
];

const NON_CODE_EXTS: &[&str] = &[
    "md", "mdx", "json", "jsonc", "css", "scss", "sass", "less", "html", "htm",
    "txt", "svg", "xml", "yaml", "yml", "toml", "lock", "csv", "log", "rst", "adoc",
];

const BINARY_MEDIA_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "gif", "bmp", "ico", "tiff",
    "mp4", "webm", "mov", "mkv", "avi",
    "mp3", "wav", "ogg", "flac", "aac", "m4a",
    "pdf", "zip", "tar", "gz", "apk", "aab", "jar", "so", "wasm",
    "ttf", "otf", "woff", "woff2", "db", "sqlite",
];

const EXTENSIONLESS_SOURCE_NAMES: &[&str] = &[
    "Makefile", "Dockerfile", "Justfile", "Jenkinsfile", "Procfile", "Gemfile",
    "Rakefile", "Vagrantfile", "LICENSE", "README", "CHANGELOG",
    ".gitignore", ".env", ".bashrc", ".zshrc", ".profile",
];

pub(crate) fn is_bare_home_or_root(norm: &str) -> bool {
    let t = norm.trim_end_matches('/');
    if t.is_empty() || t == "/" {
        return true;
    }
    if let Some(home) = std_env("HOME") {
        let h = normalize_root(&home);
        if !h.is_empty() && t == h {
            return true;
        }
    }
    let segs: Vec<&str> = t.split('/').filter(|s| !s.is_empty()).collect();
    segs.len() == 2 && matches!(segs[0], "home" | "Users")
}

fn is_container_dir(norm: &str) -> bool {
    if is_bare_home_or_root(norm) {
        return true;
    }
    let segs: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    segs.len() == 3
        && matches!(segs[0], "home" | "Users")
        && CONTAINER_DIRS.contains(&segs[2])
}

pub(crate) fn is_non_project_junk_path(path: &Path) -> bool {
    let norm = normalize_root(&path.to_string_lossy());
    if norm.is_empty() || norm == "<unknown>" {
        return false;
    }
    if is_bare_home_or_root(&norm) {
        return true;
    }
    let lower = norm.to_ascii_lowercase();
    if lower.contains("/node_modules/") || lower.ends_with("/node_modules") {
        return true;
    }
    if lower.contains("/test_fixtures/") || lower.ends_with("/test_fixtures") {
        return true;
    }
    if (lower.contains("/tests/") || lower.contains("/test/"))
        && (lower.contains("/fixtures/") || lower.ends_with("/fixtures"))
    {
        return true;
    }
    false
}

/// Resolves a raw project root to its canonical enclosing repository root (`.git` dir/worktree,
/// Cargo/workspace parent, or known parent root in ledger) with memoization.
pub(crate) fn canonical_repo_root(
    raw: &str,
    known_roots: Option<&BTreeSet<String>>,
    memo: &mut HashMap<String, String>,
) -> String {
    if let Some(hit) = memo.get(raw) {
        return hit.clone();
    }
    let resolved = compute_canonical_repo_root(raw, known_roots);
    memo.insert(raw.to_string(), resolved.clone());
    resolved
}

pub(crate) fn canonical_repo_root_standalone(raw: &str) -> String {
    compute_canonical_repo_root(raw, None)
}

fn compute_canonical_repo_root(raw: &str, known_roots: Option<&BTreeSet<String>>) -> String {
    let norm = normalize_root(raw);
    if norm.is_empty() || norm == "<unknown>" || !norm.contains('/') {
        return norm;
    }
    let p = Path::new(&norm);
    if is_hard_ephemeral_path(p) {
        return norm;
    }
    if is_worktree_or_swarm_marker(p)
        && let Some(parent) = resolve_worktree_parent_repo(p)
    {
        return normalize_root(&canonicalize_or_normalize(&parent).to_string_lossy());
    }

    // 1. Roll up nested workspace/site subdirs when an enclosing parent root exists in the ledger
    //    (handles e.g. `/home/u/dev/ovh/site` -> `/home/u/dev/ovh` even if `site/` has its own `.git`).
    if let Some(roots) = known_roots {
        let mut anc = p.parent();
        for _ in 0..6 {
            let Some(a) = anc else { break };
            let astr = normalize_root(&a.to_string_lossy());
            if is_container_dir(&astr) {
                break;
            }
            if roots.contains(&astr)
                && let Some(rel) = norm.strip_prefix(&format!("{astr}/"))
                && let Some(first_seg) = rel.split('/').next()
                && KNOWN_SUBDIR_NAMES.contains(&first_seg)
            {
                return astr;
            }
            anc = a.parent();
        }
    }

    // 2. Disk-aware enclosing `.git` root walk (outermost repo below container dirs, handles nested submodules/sub-crates).
    let mut cur = p.to_path_buf();
    let mut git_root: Option<String> = None;
    for _ in 0..10 {
        let cur_str = normalize_root(&cur.to_string_lossy());
        if is_container_dir(&cur_str) || is_hard_ephemeral_path(&cur) {
            break;
        }
        let dot_git = cur.join(".git");
        if dot_git.is_file() {
            if let Some(parent) = resolve_worktree_parent_repo(&cur) {
                git_root = Some(normalize_root(&canonicalize_or_normalize(&parent).to_string_lossy()));
            } else {
                git_root = Some(normalize_root(&canonicalize_or_normalize(&cur).to_string_lossy()));
            }
        } else if dot_git.is_dir() {
            git_root = Some(normalize_root(&canonicalize_or_normalize(&cur).to_string_lossy()));
        }
        if !cur.pop() {
            break;
        }
    }
    if let Some(root) = git_root {
        return root;
    }

    // 3. Lexical sub-crate / nested-workspace rollup fallback (works even on deleted/unmounted historical paths).
    for marker in SUBCRATE_MARKERS {
        if let Some(idx) = norm.find(marker) {
            let prefix = &norm[..idx];
            if !prefix.is_empty() && !is_container_dir(prefix) {
                return normalize_root(&canonicalize_or_normalize(Path::new(prefix)).to_string_lossy());
            }
        }
    }

    canonical_root_str(&norm)
}

pub(crate) fn is_binary_or_media_path(path: &str) -> bool {
    let norm = path.trim().replace('\\', "/");
    let base = norm.rsplit('/').next().unwrap_or("");
    if let Some((_, ext)) = base.rsplit_once('.') {
        return BINARY_MEDIA_EXTS.contains(&ext.to_ascii_lowercase().as_str());
    }
    false
}

pub(crate) fn is_real_source_file_target(path: &str) -> bool {
    let t = path.trim();
    if t.is_empty()
        || is_sentinel_path(t)
        || is_intentional_outside_read(t)
        || t.ends_with('/')
        || is_binary_or_media_path(t)
    {
        return false;
    }
    let norm = t.replace('\\', "/");
    if norm.contains("/target/")
        || norm.contains("/cargo-target/")
        || norm.contains("/.local/bin/")
        || norm.starts_with("/usr/bin/")
        || norm.starts_with("/bin/")
        || norm.starts_with("/proc/")
        || norm.starts_with("/sys/")
        || norm.starts_with("/dev/")
    {
        return false;
    }
    if Path::new(t).is_dir() {
        return false;
    }
    let base = norm.rsplit('/').next().unwrap_or("");
    if base.is_empty() || base == "." || base == ".." {
        return false;
    }
    if EXTENSIONLESS_SOURCE_NAMES.contains(&base) {
        return true;
    }
    if let Some((stem, ext)) = base.rsplit_once('.')
        && !stem.is_empty()
        && !ext.is_empty()
        && ext.len() <= 10
        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return true;
    }
    false
}

pub(crate) fn is_non_code_or_binary_path(path: &str) -> bool {
    if is_binary_or_media_path(path) || !is_real_source_file_target(path) {
        return true;
    }
    let norm = path.trim().replace('\\', "/");
    let base = norm.rsplit('/').next().unwrap_or("");
    if let Some((_, ext)) = base.rsplit_once('.') {
        return NON_CODE_EXTS.contains(&ext.to_ascii_lowercase().as_str());
    }
    false
}
