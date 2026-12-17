use crate::ir::Trivia;
use crate::ir_code::Stmt;
use crate::lexer_tokens::TokenKind;
use crate::parser::Parser;
use crate::parser_expr::{assign_op_from_tok, can_start_expr_tok};
use crate::parser_native_raw::find_matching_delim;

pub(crate) fn has_let_else_ahead(p: &Parser<'_>) -> bool {
    if p.peek_kind() != TokenKind::Let {
        return false;
    }
    let (mut idx, mut depth) = (p.pos + 1, 0usize);
    while idx < p.tokens.len() {
        match p.tokens[idx].kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                if depth == 0 { return false; }
                depth -= 1;
            }
            TokenKind::If if depth == 0 => return false,
            TokenKind::Else if depth == 0 => {
                return p.tokens.get(idx + 1).is_some_and(|t| t.kind == TokenKind::LBrace);
            }
            TokenKind::Newline | TokenKind::Semicolon | TokenKind::Dedent | TokenKind::Eof if depth == 0 => return false,
            _ => {}
        }
        idx += 1;
    }
    false
}

pub(crate) fn try_parse_native_stmt(p: &mut Parser<'_>) -> Option<Stmt> {
    if has_let_else_ahead(p) {
        let start = p.peek().span.start_byte;
        let (mut idx, mut depth) = (p.pos + 1, 0usize);
        while idx < p.tokens.len() {
            match p.tokens[idx].kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth = depth.saturating_sub(1),
                TokenKind::Else if depth == 0 => break,
                _ => {}
            }
            idx += 1;
        }
        let end_brace = find_matching_delim(p, idx + 1, TokenKind::LBrace, TokenKind::RBrace)?;
        let final_idx = if p.tokens.get(end_brace + 1).is_some_and(|t| t.kind == TokenKind::Semicolon) {
            end_brace + 1
        } else {
            end_brace
        };
        let end = p.tokens[final_idx].span.end_byte;
        p.pos = final_idx + 1;
        return Some(Stmt::Raw { text: p.src[start..end].trim().to_string(), trivia: Trivia::default() });
    }
    if p.peek_kind() == TokenKind::Ident && p.peek().lexeme == "assert" {
        let next = p.peek_n(1);
        if p.peek().span.end_byte < next.span.start_byte
            && can_start_expr_tok(next.kind)
            && assign_op_from_tok(next.kind).is_none()
            && !matches!(next.kind, TokenKind::Dot | TokenKind::LBracket)
        {
            let text = crate::parser_nil::consume_raw_stmt_line(p);
            return Some(Stmt::Raw { text, trivia: Trivia::default() });
        }
    }
    try_parse_py_with_stmt(p)
}

fn try_parse_py_with_stmt(p: &mut Parser<'_>) -> Option<Stmt> {
    let is_async = p.peek_kind() == TokenKind::Async
        && p.peek_n(1).kind == TokenKind::Ident
        && p.peek_n(1).lexeme == "with";
    let is_sync = p.peek_kind() == TokenKind::Ident && p.peek().lexeme == "with";
    if !is_async && !is_sync {
        return None;
    }
    let mut idx = p.pos + 1 + usize::from(is_async);
    let (mut depth, mut colon_idx) = (0usize, None);
    while idx < p.tokens.len() {
        match p.tokens[idx].kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth = depth.saturating_sub(1),
            TokenKind::Colon if depth == 0 => { colon_idx = Some(idx); break; }
            TokenKind::Newline | TokenKind::Semicolon | TokenKind::Eof | TokenKind::Dedent if depth == 0 => return None,
            _ => {}
        }
        idx += 1;
    }
    let ci = colon_idx?;
    let hdr_start = p.peek().span.start_byte;
    let hdr_col = p.peek().span.column.saturating_sub(1);
    let mut cur = ci + 1;
    if p.tokens.get(cur).is_some_and(|t| t.kind == TokenKind::Comment) { cur += 1; }
    if !p.tokens.get(cur).is_some_and(|t| t.kind == TokenKind::Newline) {
        return None;
    }
    while p.tokens.get(cur).is_some_and(|t| t.kind == TokenKind::Newline) { cur += 1; }
    if p.tokens.get(cur).map(|t| t.kind) != Some(TokenKind::Indent) {
        return None;
    }
    cur += 1;
    let (mut ind_depth, mut body_end) = (1usize, p.tokens[ci].span.end_byte);
    while cur < p.tokens.len() && ind_depth > 0 {
        match p.tokens[cur].kind {
            TokenKind::Indent => ind_depth += 1,
            TokenKind::Dedent => ind_depth -= 1,
            TokenKind::Eof => break,
            TokenKind::Newline => {}
            _ => body_end = p.tokens[cur].span.end_byte,
        }
        cur += 1;
    }
    p.pos = cur;
    let dedented = dedent_after_first(&p.src[hdr_start..body_end], hdr_col);
    Some(Stmt::Raw { text: dedented, trivia: Trivia::default() })
}

fn dedent_after_first(slice: &str, strip_cols: usize) -> String {
    let mut out = String::with_capacity(slice.len());
    for (i, line) in slice.lines().enumerate() {
        if i > 0 { out.push('\n'); }
        if i == 0 || line.trim().is_empty() {
            out.push_str(line.trim_end());
        } else {
            let (mut rem, mut cut) = (strip_cols, 0usize);
            for (bi, ch) in line.char_indices() {
                if rem == 0 { cut = bi; break; }
                match ch {
                    ' ' => { rem -= 1; cut = bi + 1; }
                    '\t' => { rem = rem.saturating_sub(2); cut = bi + 1; }
                    _ => { cut = bi; break; }
                }
            }
            out.push_str(line[cut..].trim_end());
        }
    }
    out
}
