use crate::code_lex_js::scan_js_token;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RustStrKind {
    Normal,
    Raw(usize),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeLexState {
    pub block_depth: usize,
    pub rs: Option<RustStrKind>,
    pub tpl: Vec<usize>,
    pub go_raw: bool,
    pub tq: bool,
    pub(crate) js_after_value: bool,
    pub(crate) js_after_dot: bool,
    pub(crate) js_last_ctrl_kw: bool,
    pub(crate) js_ctrl_parens: Vec<bool>,
}

impl CodeLexState {
    pub fn is_active(&self) -> bool {
        self.block_depth > 0 || self.rs.is_some() || !self.tpl.is_empty() || self.go_raw || self.tq
    }

    pub(crate) fn set_js_value(&mut self, after_value: bool) {
        self.js_after_value = after_value;
        self.js_after_dot = false;
        self.js_last_ctrl_kw = false;
    }
}

fn supports_block_comment(ext: &str) -> bool {
    matches!(
        ext,
        "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "c" | "h" | "cpp" | "cc" | "cxx"
            | "hpp" | "hh" | "go" | "java" | "cs" | "kt" | "kts" | "gradle" | "dart" | "php"
            | "css" | "scss" | "less" | "sql" | "psql" | "pgsql" | "mysql" | "sqlite" | "tsql"
            | "prisma" | "cypher"
    )
}

pub fn scan_code_lex_line(line: &str, ext: &str, st: &mut CodeLexState) -> bool {
    let started = st.is_active();
    let (has_bc, has_tpl, is_jsx, has_tq, is_raw_tq, is_rs, is_go, is_sql) = (
        supports_block_comment(ext),
        matches!(ext, "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs"),
        matches!(ext, "tsx" | "jsx"),
        matches!(ext, "java" | "cs" | "kt" | "kts" | "gradle"),
        matches!(ext, "cs" | "kt" | "kts"),
        ext == "rs",
        ext == "go",
        matches!(ext, "sql" | "psql" | "pgsql" | "mysql" | "sqlite" | "tsql"),
    );
    if !started && !has_bc && !has_tpl && !has_tq && !is_rs && !is_go {
        return false;
    }
    let (b, mut i) = (line.as_bytes(), 0);
    while i < b.len() {
        if st.block_depth > 0 {
            if is_rs && b[i..].starts_with(b"/*") {
                st.block_depth += 1;
                i += 2;
            } else if b[i..].starts_with(b"*/") {
                st.block_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if st.tq {
            if b[i..].starts_with(b"\"\"\"") {
                st.tq = false;
                i += 3;
            } else {
                i += if !is_raw_tq && b[i] == b'\\' && i + 1 < b.len() { 2 } else { 1 };
            }
            continue;
        }
        if st.go_raw {
            if b[i] == b'`' {
                st.go_raw = false;
            }
            i += 1;
            continue;
        }
        if let Some(rk) = st.rs {
            match rk {
                RustStrKind::Raw(h)
                    if b[i] == b'"'
                        && i + 1 + h <= b.len()
                        && b[i + 1..i + 1 + h].iter().all(|&c| c == b'#') =>
                {
                    st.rs = None;
                    i += 1 + h;
                }
                RustStrKind::Normal if b[i] == b'\\' && i + 1 < b.len() => i += 2,
                RustStrKind::Normal if b[i] == b'"' => {
                    st.rs = None;
                    i += 1;
                }
                _ => i += 1,
            }
            continue;
        }
        if st.tpl.last() == Some(&0) {
            if b[i] == b'\\' && i + 1 < b.len() {
                i += 2;
            } else if b[i] == b'`' {
                st.tpl.pop();
                st.set_js_value(true);
                i += 1;
            } else if b[i..].starts_with(b"${") {
                *st.tpl.last_mut().unwrap() = 1;
                st.set_js_value(false);
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if (!is_sql && b[i..].starts_with(b"//"))
            || (is_sql && b[i..].starts_with(b"--"))
            || (ext == "php" && b[i] == b'#')
        {
            break;
        }
        if has_bc && b[i..].starts_with(b"/*") {
            st.block_depth = 1;
            i += 2;
            continue;
        }
        if is_rs {
            if b[i] == b'\'' {
                if b.get(i + 1) == Some(&b'\\')
                    && let Some(r) = line.get(i + 3..).and_then(|s| s.find('\''))
                    && r < 10
                {
                    i += 4 + r;
                } else if i + 2 < b.len() && b[i + 2] == b'\'' {
                    i += 3;
                } else {
                    i += 1;
                }
                continue;
            }
            let prev_ok = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
            let pfx = if prev_ok && b[i] == b'r' {
                1
            } else if prev_ok && matches!(b[i], b'b' | b'c') && b.get(i + 1) == Some(&b'r') {
                2
            } else {
                0
            };
            if pfx > 0 {
                let h = b[i + pfx..].iter().take_while(|&&c| c == b'#').count();
                if b.get(i + pfx + h) == Some(&b'"') {
                    st.rs = Some(RustStrKind::Raw(h));
                    i += pfx + h + 1;
                    continue;
                }
            }
            if b[i] == b'"' {
                st.rs = Some(RustStrKind::Normal);
                i += 1;
                continue;
            }
        } else {
            if has_tq && b[i..].starts_with(b"\"\"\"") {
                st.tq = true;
                i += 3;
                continue;
            }
            if b[i] == b'"' || b[i] == b'\'' {
                let q = b[i];
                i += 1;
                while i < b.len() {
                    if b[i] == b'\\' && i + 1 < b.len() {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    if b[i - 1] == q {
                        break;
                    }
                }
                if has_tpl {
                    st.set_js_value(true);
                }
                continue;
            }
            if is_go && b[i] == b'`' {
                st.go_raw = true;
                i += 1;
                continue;
            }
            if has_tpl && b[i] == b'`' {
                st.tpl.push(0);
                i += 1;
                continue;
            }
            if has_tpl {
                i = scan_js_token(line, b, i, is_jsx, st);
                continue;
            }
        }
        i += 1;
    }
    started || st.is_active()
}
