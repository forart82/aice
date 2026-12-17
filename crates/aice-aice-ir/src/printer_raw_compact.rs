use crate::ir_code::Expr;
use crate::lexer::lex_with_trivia;
use crate::lexer_tokens::{Token, TokenKind};

pub(crate) fn tokens_clean_balanced(s: &str, allow_indent: bool) -> Option<Vec<Token>> {
    let toks = lex_with_trivia(s).ok()?;
    let (mut p, mut b, mut c) = (0isize, 0isize, 0isize);
    for t in &toks {
        match t.kind {
            TokenKind::Indent | TokenKind::Dedent if !allow_indent => return None,
            TokenKind::LParen => p += 1,
            TokenKind::RParen => { p -= 1; if p < 0 { return None; } }
            TokenKind::LBracket => b += 1,
            TokenKind::RBracket => { b -= 1; if b < 0 { return None; } }
            TokenKind::LBrace => c += 1,
            TokenKind::RBrace => { c -= 1; if c < 0 { return None; } }
            _ => {}
        }
    }
    (p == 0 && b == 0 && c == 0).then_some(toks)
}

/// Returns true if `s` is a single char/rune/byte literal (`'a'`, `'\n'`, `b'a'`, `L'a'`).
pub(crate) fn is_compact_char_lit(s: &str) -> bool {
    if s.is_empty() || s.contains('\n') || s.contains('\r') {
        return false;
    }
    let Ok(toks) = lex_with_trivia(s) else { return false };
    let real: Vec<_> = toks
        .iter()
        .filter(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Eof | TokenKind::Indent | TokenKind::Dedent))
        .collect();
    real.len() == 1 && real[0].kind == TokenKind::CharLit && real[0].lexeme == s
}

fn has_matching_outer_parens(s: &str) -> bool {
    if !(s.starts_with('(') && s.ends_with(')')) {
        return false;
    }
    let mut depth = 0usize;
    for (i, ch) in s.char_indices() {
        if ch == '(' { depth += 1; }
        else if ch == ')' {
            depth -= 1;
            if depth == 0 { return i == s.len() - 1; }
        }
    }
    false
}

/// Returns true for single-line Rust range expressions (`0..n`, `0..=n`, `..n`, `1..`, `..`, `(0..n)`).
pub(crate) fn is_compact_rust_range(s: &str) -> bool {
    let s = if has_matching_outer_parens(s) { s[1..s.len() - 1].trim() } else { s };
    if s.is_empty() || s.contains('\n') || s.contains('\r') || !s.contains("..") || s.contains("...") {
        return false;
    }
    if s.starts_with('"') || s.starts_with('\'') || s.starts_with("raw ") {
        return false;
    }
    let Some(toks) = tokens_clean_balanced(s, false) else { return false };
    let real: Vec<_> = toks
        .iter()
        .filter(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Eof))
        .collect();
    if real.is_empty() {
        return false;
    }
    let (mut depth, mut has_top_dots) = (0usize, false);
    for (i, t) in real.iter().enumerate() {
        match t.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth = depth.saturating_sub(1),
            TokenKind::Comment | TokenKind::Semicolon | TokenKind::FatArrow | TokenKind::Colon
                if depth == 0 => return false,
            TokenKind::Dot if depth == 0 && real.get(i + 1).is_some_and(|n| n.kind == TokenKind::Dot) => {
                if has_top_dots { return false; }
                has_top_dots = true;
            }
            _ if depth == 0 && matches!(t.kind, TokenKind::Let | TokenKind::If | TokenKind::For | TokenKind::While | TokenKind::Match | TokenKind::Loop | TokenKind::Fn | TokenKind::Async) => {
                return false;
            }
            _ => {}
        }
    }
    has_top_dots
}

/// Returns true for Rust `async { ... }` / `async move { ... }` block expressions.
pub(crate) fn is_compact_async_block(s: &str) -> bool {
    let rest = if let Some(r) = s.strip_prefix("async move") {
        r.trim_start()
    } else if let Some(r) = s.strip_prefix("async") {
        if r.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_') {
            return false;
        }
        r.trim_start()
    } else {
        return false;
    };
    if !rest.starts_with('{') || !rest.ends_with('}') {
        return false;
    }
    let Some(toks) = tokens_clean_balanced(s, false) else { return false };
    let real: Vec<_> = toks
        .iter()
        .filter(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Eof))
        .collect();
    let Some(first_brace) = real.iter().position(|t| t.kind == TokenKind::LBrace) else {
        return false;
    };
    let mut depth = 0usize;
    for (i, t) in real.iter().enumerate().skip(first_brace) {
        if t.kind == TokenKind::LBrace { depth += 1; }
        else if t.kind == TokenKind::RBrace {
            depth -= 1;
            if depth == 0 {
                return i == real.len() - 1;
            }
        }
    }
    false
}

/// Returns true for PHP arrow functions `fn($x) => ...`, `fn(int $x): int => ...`, `static fn(...) => ...`.
pub(crate) fn is_compact_php_arrow(s: &str) -> bool {
    if s.contains('\n') || s.contains('\r') || !s.contains("=>") {
        return false;
    }
    let is_static = s.starts_with("static fn(") || s.starts_with("static fn (");
    let is_plain = s.starts_with("fn(") || s.starts_with("fn (");
    if !is_static && !is_plain {
        return false;
    }
    let Some(toks) = tokens_clean_balanced(s, false) else { return false };
    let real: Vec<_> = toks
        .iter()
        .filter(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Eof))
        .collect();
    let fn_idx = usize::from(is_static);
    if real.get(fn_idx).map(|t| t.kind) != Some(TokenKind::Fn)
        || real.get(fn_idx + 1).map(|t| t.kind) != Some(TokenKind::LParen)
    {
        return false;
    }
    let (mut idx, mut depth) = (fn_idx + 2, 1usize);
    let mut has_php_param = is_static;
    while idx < real.len() && depth > 0 {
        match real[idx].kind {
            TokenKind::LParen => depth += 1,
            TokenKind::RParen => depth -= 1,
            TokenKind::Dollar | TokenKind::Amp | TokenKind::Question => has_php_param = true,
            _ => {}
        }
        idx += 1;
    }
    if depth != 0 || idx >= real.len() {
        return false;
    }
    if real[idx].kind == TokenKind::Colon {
        has_php_param = true;
        while idx < real.len() && real[idx].kind != TokenKind::FatArrow {
            idx += 1;
        }
    }
    if real.get(idx).map(|t| t.kind) != Some(TokenKind::FatArrow) {
        return false;
    }
    let body = &real[idx + 1..];
    if body.is_empty() || (!has_php_param && !body.iter().any(|t| t.kind == TokenKind::Dollar)) {
        return false;
    }
    let mut d = 0usize;
    for t in body {
        match t.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => d += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => d = d.saturating_sub(1),
            TokenKind::Comma | TokenKind::Semicolon | TokenKind::Comment if d == 0 => return false,
            _ => {}
        }
    }
    true
}

/// Returns true for Go composite literals `T{...}`, `pkg.T{...}`, `[]T{...}`, `map[K]V{...}`, `struct{...}{...}`.
pub(crate) fn is_compact_go_composite(s: &str) -> bool {
    if !s.ends_with('}') || s.contains('\r') {
        return false;
    }
    let Some(toks) = tokens_clean_balanced(s, false) else { return false };
    let real: Vec<_> = toks
        .iter()
        .filter(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Eof))
        .collect();
    if real.len() < 3 || real.last().map(|t| t.kind) != Some(TokenKind::RBrace) {
        return false;
    }
    let (mut depth, mut open_idx) = (0usize, None);
    for (i, t) in real.iter().enumerate().rev() {
        match t.kind {
            TokenKind::RBrace => depth += 1,
            TokenKind::LBrace => {
                depth -= 1;
                if depth == 0 { open_idx = Some(i); break; }
            }
            _ => {}
        }
    }
    let Some(oi) = open_idx else { return false };
    if oi == 0 || real[oi - 1].span.end_byte != real[oi].span.start_byte {
        return false;
    }
    let head = &real[..oi];
    match head[0].kind {
        TokenKind::LBracket => true,
        TokenKind::Ident if head[0].lexeme == "map" && head.get(1).is_some_and(|t| t.kind == TokenKind::LBracket) => true,
        TokenKind::Struct if head.get(1).is_some_and(|t| t.kind == TokenKind::LBrace) => true,
        TokenKind::Ident if !matches!(head[0].lexeme.as_str(), "new" | "raw" | "func") => {
            head.len() % 2 == 1
                && head.iter().enumerate().all(|(idx, t)| {
                    if idx % 2 == 0 { t.kind == TokenKind::Ident } else { t.kind == TokenKind::Dot }
                })
        }
        _ => false,
    }
}

pub(crate) fn format_compact_raw_expr(s: &str) -> Option<String> {
    if is_compact_char_lit(s)
        || is_compact_rust_range(s)
        || is_compact_async_block(s)
        || is_compact_php_arrow(s)
        || is_compact_go_composite(s)
    {
        Some(s.to_string())
    } else {
        None
    }
}

pub(crate) fn needs_compact_raw_parens(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Raw(s) if !has_matching_outer_parens(s) && (is_compact_rust_range(s) || is_compact_php_arrow(s))
    )
}
