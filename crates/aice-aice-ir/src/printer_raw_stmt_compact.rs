use crate::ir::Trivia;
use crate::lexer_tokens::TokenKind;
use crate::printer::PrintCtx;
use crate::printer_raw_compact::{format_compact_raw_expr, tokens_clean_balanced};

/// Returns true for Rust `let <pat> = <expr> else { ... };` statements.
pub(crate) fn is_compact_rust_let_else(s: &str) -> bool {
    if !s.starts_with("let ") || !(s.ends_with('}') || s.ends_with("};")) || s.contains('\r') {
        return false;
    }
    let Some(toks) = tokens_clean_balanced(s, false) else { return false };
    let real: Vec<_> = toks
        .iter()
        .filter(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Eof))
        .collect();
    if real.first().map(|t| t.kind) != Some(TokenKind::Let) {
        return false;
    }
    let (mut depth, mut else_idx) = (0usize, None);
    for (i, t) in real.iter().enumerate() {
        match t.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth = depth.saturating_sub(1),
            TokenKind::If if depth == 0 && else_idx.is_none() => return false,
            TokenKind::Else if depth == 0 => { else_idx = Some(i); break; }
            _ => {}
        }
    }
    let Some(ei) = else_idx else { return false };
    if real.get(ei + 1).map(|t| t.kind) != Some(TokenKind::LBrace) {
        return false;
    }
    let mut bd = 0usize;
    for (i, t) in real.iter().enumerate().skip(ei + 1) {
        if t.kind == TokenKind::LBrace { bd += 1; }
        else if t.kind == TokenKind::RBrace {
            bd -= 1;
            if bd == 0 {
                return i == real.len() - 1
                    || (i + 1 == real.len() - 1 && real[i + 1].kind == TokenKind::Semicolon);
            }
        }
    }
    false
}

/// Returns true for single-line Python `assert <cond>[, <msg>]` statements.
pub(crate) fn is_compact_py_assert(s: &str) -> bool {
    if !s.starts_with("assert ") || s.contains('\n') || s.contains('\r') {
        return false;
    }
    let Some(toks) = tokens_clean_balanced(s, false) else { return false };
    let real: Vec<_> = toks
        .iter()
        .filter(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Eof))
        .collect();
    real.len() >= 2
        && real[0].kind == TokenKind::Ident
        && real[0].lexeme == "assert"
        && real[0].span.end_byte < real[1].span.start_byte
        && !matches!(
            real[1].kind,
            TokenKind::Equal | TokenKind::ColonEqual | TokenKind::ColonColonEqual | TokenKind::Dot | TokenKind::LBracket | TokenKind::Colon
        )
        && !real.iter().any(|t| t.kind == TokenKind::Comment)
}

/// Returns true for Python `with ...:` / `async with ...:` block statements.
pub(crate) fn is_compact_py_with(s: &str) -> bool {
    if !(s.starts_with("with ") || s.starts_with("async with ")) || s.contains('\r') {
        return false;
    }
    let mut lines = s.lines();
    let Some(first) = lines.next() else { return false };
    if !first.trim_end().ends_with(':') {
        return false;
    }
    let mut has_body = false;
    for line in lines {
        if line.trim().is_empty() { continue; }
        if !(line.starts_with(' ') || line.starts_with('\t')) { return false; }
        has_body = true;
    }
    has_body && tokens_clean_balanced(s, true).is_some()
}

pub(crate) fn format_compact_raw_stmt(s: &str) -> Option<String> {
    if is_compact_rust_let_else(s) || is_compact_py_assert(s) {
        Some(s.to_string())
    } else {
        format_compact_raw_expr(s)
    }
}

pub(crate) fn emit_compact_raw_stmt_block(
    c: &mut PrintCtx<'_>,
    d: usize,
    text: &str,
    trivia: &Trivia,
) -> bool {
    if trivia.trailing.is_none() && is_compact_py_with(text) {
        c.emit_trivia(trivia, d);
        for (idx, line) in text.lines().enumerate() {
            if idx == 0 {
                c.line(d, line);
            } else if line.trim().is_empty() {
                c.out.push('\n');
            } else {
                c.indent(d);
                c.out.push_str(line);
                c.out.push('\n');
            }
        }
        return true;
    }
    if let Some(compact) = format_compact_raw_stmt(text) {
        c.emit_trivia(trivia, d);
        c.line_tr(d, &compact, trivia);
        return true;
    }
    false
}
