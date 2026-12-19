use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GitIgnoreDecision {
    Ignored,
    Unignored,
    NotMentioned,
}

#[derive(Debug, Clone)]
struct GitRule {
    negated: bool,
    dir_only: bool,
    anchored: bool,
    has_slash: bool,
    pattern: String,
}

#[derive(Debug, Clone)]
pub(crate) struct RootGitIgnore {
    root: PathBuf,
    canon_root: PathBuf,
    rules: Vec<GitRule>,
}

impl RootGitIgnore {
    pub(crate) fn load(project_root: &Path, canon_root: &Path) -> Option<Self> {
        let gi = project_root.join(".gitignore");
        let exclude = project_root.join(".git/info/exclude");
        let has_gi = is_contained_regular_file(&gi, canon_root);
        let has_ex = is_contained_regular_file(&exclude, canon_root);
        if !has_gi && !has_ex {
            return None;
        }
        let mut out = Self {
            root: project_root.to_path_buf(),
            canon_root: canon_root.to_path_buf(),
            rules: Vec::new(),
        };
        if has_ex {
            out.load_file(&exclude);
        }
        if has_gi {
            out.load_file(&gi);
        }
        Some(out)
    }

    fn load_file(&mut self, path: &Path) {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return;
        };
        for line in raw.lines() {
            let trimmed = line.trim_end_matches(['\r', ' ']);
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let (negated, rest) = if let Some(r) = trimmed.strip_prefix('!') {
                (true, r)
            } else if let Some(r) = trimmed.strip_prefix("\\#").or_else(|| trimmed.strip_prefix("\\!")) {
                (false, r)
            } else {
                (false, trimmed)
            };
            if rest.is_empty() {
                continue;
            }
            let dir_only = rest.ends_with('/');
            let no_trail = rest.trim_end_matches('/');
            let anchored = no_trail.starts_with('/');
            let pat = no_trail.trim_start_matches('/');
            if pat.is_empty() {
                continue;
            }
            let has_slash = pat.contains('/');
            self.rules.push(GitRule {
                negated,
                dir_only,
                anchored,
                has_slash,
                pattern: pat.to_string(),
            });
        }
    }

    pub(crate) fn rel_posix(&self, path: &Path) -> Option<String> {
        let rel = path
            .strip_prefix(&self.root)
            .ok()
            .or_else(|| path.strip_prefix(&self.canon_root).ok())?;
        let s = rel
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_matches('/')
            .to_string();
        (!s.is_empty()).then_some(s)
    }

    pub(crate) fn is_root_level_dir(&self, dir_path: &Path) -> bool {
        self.rel_posix(dir_path).is_some_and(|r| !r.contains('/'))
    }

    pub(crate) fn eval_dir(&self, dir_path: &Path) -> GitIgnoreDecision {
        let Some(rel) = self.rel_posix(dir_path) else {
            return GitIgnoreDecision::NotMentioned;
        };
        let parts: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            return GitIgnoreDecision::NotMentioned;
        }
        let mut prefix = String::new();
        for seg in &parts[..parts.len() - 1] {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(seg);
            if self.eval_single(&prefix, true) == GitIgnoreDecision::Ignored {
                return GitIgnoreDecision::Ignored;
            }
        }
        let res = self.eval_single(&parts.join("/"), true);
        if let Some(parent) = dir_path.parent()
            && parent != self.root
            && parent != self.canon_root
            && let Some(sub_gi) = Self::load_sub_dir_gi(parent, &self.canon_root)
        {
            let sub_res = sub_gi.eval_single(parts[parts.len() - 1], true);
            if sub_res != GitIgnoreDecision::NotMentioned {
                return sub_res;
            }
        }
        res
    }

    pub(crate) fn should_skip_build_dir(&self, dir_path: &Path) -> bool {
        match self.eval_dir(dir_path) {
            GitIgnoreDecision::Ignored => true,
            GitIgnoreDecision::Unignored => false,
            GitIgnoreDecision::NotMentioned => self.is_root_level_dir(dir_path),
        }
    }

    fn load_sub_dir_gi(dir: &Path, canon_root: &Path) -> Option<Self> {
        let gi = dir.join(".gitignore");
        if !is_contained_regular_file(&gi, canon_root) {
            return None;
        }
        let mut out = Self {
            root: dir.to_path_buf(),
            canon_root: dir.to_path_buf(),
            rules: Vec::new(),
        };
        out.load_file(&gi);
        Some(out)
    }

    fn eval_single(&self, rel: &str, is_dir: bool) -> GitIgnoreDecision {
        let mut decision = GitIgnoreDecision::NotMentioned;
        for rule in &self.rules {
            if rule.dir_only && !is_dir {
                continue;
            }
            let matched = if !rule.anchored && !rule.has_slash {
                let base = rel.rsplit('/').next().unwrap_or(rel);
                glob_match(&rule.pattern, base)
            } else {
                glob_match(&rule.pattern, rel)
            };
            if matched {
                decision = if rule.negated {
                    GitIgnoreDecision::Unignored
                } else {
                    GitIgnoreDecision::Ignored
                };
            }
        }
        decision
    }
}

fn is_contained_regular_file(path: &Path, canon_root: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    if std::fs::read_link(path).is_ok() {
        return std::fs::canonicalize(path)
            .ok()
            .is_some_and(|c| c.starts_with(canon_root));
    }
    true
}

fn glob_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (m, n) = (p.len(), t.len());
    let mut dp = vec![vec![false; n + 1]; m + 1];
    dp[0][0] = true;
    for i in 1..=m {
        if p[i - 1] == '*' {
            dp[i][0] = dp[i - 1][0];
        } else if i >= 3 && p[i - 3] == '*' && p[i - 2] == '*' && p[i - 1] == '/' {
            dp[i][0] = dp[i - 3][0];
        }
    }
    for i in 1..=m {
        let pc = p[i - 1];
        if pc == '*' {
            let is_double = (i >= 2 && p[i - 2] == '*') || (i < m && p[i] == '*');
            for j in 0..=n {
                dp[i][j] = dp[i - 1][j]
                    || (j > 0 && dp[i][j - 1] && (is_double || t[j - 1] != '/'));
            }
        } else if pc == '/' && i >= 3 && p[i - 2] == '*' && p[i - 3] == '*' {
            for j in 0..=n {
                dp[i][j] = dp[i - 3][j] || (j > 0 && t[j - 1] == '/' && dp[i - 1][j - 1]);
            }
        } else {
            for j in 1..=n {
                let ch_ok = pc == '?' && t[j - 1] != '/' || pc == t[j - 1];
                dp[i][j] = ch_ok && dp[i - 1][j - 1];
            }
        }
    }
    dp[m][n]
}

/// Returns `true` when a nested `.gitignore` contains an active catch-all `*` or `/*` rule
/// and every `!` negation line (if any) only re-includes ignored dotfiles (e.g. `!.gitignore`,
/// `!.gitkeep`) with no path separators or globs — never real source files or subdirectories.
pub(crate) fn is_catchall_gitignore(path: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };
    let mut has_catchall = false;
    for line in raw.lines() {
        let trimmed = line.trim_end_matches(['\r', ' ']);
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(neg) = trimmed.strip_prefix('!') {
            let pat = neg.strip_prefix('/').unwrap_or(neg);
            let is_dotfile = pat.starts_with('.')
                && pat.len() > 1
                && !pat.contains('/')
                && !pat.contains('*')
                && !pat.contains('?');
            if !is_dotfile {
                return false;
            }
            continue;
        }
        if trimmed == "*" || trimmed == "/*" {
            has_catchall = true;
        }
    }
    has_catchall
}
