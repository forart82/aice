use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use crate::json::{JsonValue, parse_json};

pub(crate) type EnvFn<'a> = &'a dyn Fn(&str) -> Option<String>;

pub(crate) fn std_env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.trim().is_empty())
}

pub(crate) fn unwrap_json_str(val: &str) -> String {
    let s = val.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"')
        && let Ok(JsonValue::String(decoded)) = parse_json(s)
    {
        return decoded.trim().to_string();
    }
    s.to_string()
}

pub(crate) fn env_home_dir(env: EnvFn<'_>) -> PathBuf {
    env("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

pub(crate) fn expand_tilde(raw: &str, env: EnvFn<'_>) -> String {
    if raw == "~" {
        return env_home_dir(env).display().to_string();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return env_home_dir(env).join(rest).display().to_string();
    }
    raw.to_string()
}

pub(crate) fn expand_path_str(p: &str, env: EnvFn<'_>) -> String {
    let u = unwrap_json_str(p);
    if u.is_empty() {
        return u;
    }
    if u == "$TMPDIR" || u == "${TMPDIR}" {
        return env("TMPDIR").unwrap_or_else(|| "/tmp".to_string());
    }
    if let Some(rest) = u.strip_prefix("$TMPDIR/").or_else(|| u.strip_prefix("${TMPDIR}/")) {
        let base = env("TMPDIR").unwrap_or_else(|| "/tmp".to_string());
        return format!("{}/{rest}", base.trim_end_matches('/'));
    }
    expand_tilde(&u, env)
}

pub(crate) fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let is_abs = path.is_absolute();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !is_abs {
                    out.push("..");
                }
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    if out.as_os_str().is_empty() {
        if is_abs { PathBuf::from("/") } else { PathBuf::from(".") }
    } else {
        out
    }
}

pub(crate) fn norm_join(base: &Path, raw_target: &str, env: EnvFn<'_>) -> PathBuf {
    let exp = expand_path_str(raw_target, env);
    if exp.is_empty() {
        return normalize_lexical(base);
    }
    let p = Path::new(&exp);
    if p.is_absolute() {
        normalize_lexical(p)
    } else {
        normalize_lexical(&base.join(p))
    }
}

pub(crate) fn realpath_best_effort(path: &Path) -> PathBuf {
    let norm = if path.is_absolute() {
        normalize_lexical(path)
    } else if let Ok(cwd) = std::env::current_dir() {
        normalize_lexical(&cwd.join(path))
    } else {
        normalize_lexical(path)
    };
    if let Ok(c) = std::fs::canonicalize(&norm) {
        return c;
    }
    let mut tail = Vec::new();
    let mut cur = norm.as_path();
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(mut resolved) = std::fs::canonicalize(parent) {
            for seg in tail.into_iter().rev() {
                resolved.push(seg);
            }
            return normalize_lexical(&resolved);
        }
        if parent == cur {
            break;
        }
        cur = parent;
    }
    norm
}

pub(crate) fn inside_root(root_real: &Path, abs_path: &Path) -> bool {
    realpath_best_effort(abs_path).starts_with(root_real)
}

pub(crate) fn norm_key(k: &str) -> String {
    k.chars()
        .filter(|c| *c != '_' && *c != '-')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

pub(crate) fn first_str(inp: &BTreeMap<String, JsonValue>, keys: &[&str]) -> Option<String> {
    first_str_with_key(inp, keys).map(|(_, v)| v)
}

pub(crate) fn first_str_with_key(
    inp: &BTreeMap<String, JsonValue>,
    keys: &[&str],
) -> Option<(String, String)> {
    for (k, v) in inp {
        if let Some(s) = v.as_str()
            && !s.trim().is_empty()
            && keys.contains(&norm_key(k).as_str())
        {
            let u = unwrap_json_str(s);
            if !u.is_empty() {
                return Some((k.clone(), u));
            }
        }
    }
    None
}
