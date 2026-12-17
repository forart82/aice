use crate::ir_code::{Expr, MemberKind};
use crate::lexer_tokens::TokenKind;
use crate::parser::Parser;
use crate::parser_expr::can_start_expr_tok;
use crate::parser_iter::{ParseCont, ParseVal};
use crate::parser_iter_expr::pop_expr;

fn is_range_stop(k: TokenKind) -> bool {
    matches!(
        k,
        TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace
            | TokenKind::Comma | TokenKind::Colon | TokenKind::Semicolon
            | TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof
            | TokenKind::Comment | TokenKind::FatArrow
    )
}

pub(crate) fn find_matching_delim(p: &Parser<'_>, start: usize, open: TokenKind, close: TokenKind) -> Option<usize> {
    if p.tokens.get(start)?.kind != open { return None; }
    let (mut idx, mut depth) = (start + 1, 1usize);
    while idx < p.tokens.len() && depth > 0 {
        let k = p.tokens[idx].kind;
        if k == open { depth += 1; }
        else if k == close {
            depth -= 1;
            if depth == 0 { return Some(idx); }
        } else if k == TokenKind::Eof {
            return None;
        }
        idx += 1;
    }
    None
}

fn scan_go_type_to_lbrace(p: &Parser<'_>, mut idx: usize) -> Option<usize> {
    let mut consumed = false;
    while idx < p.tokens.len() {
        match p.tokens[idx].kind {
            TokenKind::Star => { idx += 1; consumed = true; }
            TokenKind::LBracket => {
                idx = find_matching_delim(p, idx, TokenKind::LBracket, TokenKind::RBracket)? + 1;
                consumed = true;
            }
            TokenKind::Ident if p.tokens[idx].lexeme == "map" && p.tokens.get(idx + 1).is_some_and(|t| t.kind == TokenKind::LBracket) => {
                idx = find_matching_delim(p, idx + 1, TokenKind::LBracket, TokenKind::RBracket)? + 1;
                consumed = true;
            }
            TokenKind::Struct | TokenKind::Interface if p.tokens.get(idx + 1).is_some_and(|t| t.kind == TokenKind::LBrace) => {
                idx = find_matching_delim(p, idx + 1, TokenKind::LBrace, TokenKind::RBrace)? + 1;
                consumed = true;
                break;
            }
            TokenKind::Ident => {
                idx += 1;
                consumed = true;
                while p.tokens.get(idx).is_some_and(|t| t.kind == TokenKind::Dot)
                    && p.tokens.get(idx + 1).is_some_and(|t| t.kind == TokenKind::Ident)
                {
                    idx += 2;
                }
                break;
            }
            _ => break,
        }
    }
    if consumed
        && p.tokens.get(idx).is_some_and(|t| t.kind == TokenKind::LBrace)
        && p.tokens[idx - 1].span.end_byte == p.tokens[idx].span.start_byte
    {
        Some(idx)
    } else {
        None
    }
}

pub(crate) fn try_parse_prefix_native_raw(
    p: &mut Parser<'_>,
    stack: &mut Vec<ParseCont>,
    vals: &mut Vec<ParseVal>,
) -> bool {
    let k0 = p.peek_kind();
    if k0 == TokenKind::Dot && p.peek_n(1).kind == TokenKind::Dot {
        p.advance();
        p.advance();
        let op = if p.eat(TokenKind::Equal) { "..=" } else { ".." };
        if is_range_stop(p.peek_kind()) || !can_start_expr_tok(p.peek_kind()) {
            vals.push(ParseVal::Expr(Expr::Raw(op.to_string())));
        } else {
            let rhs_start = p.peek().span.start_byte;
            stack.push(ParseCont::ExprRangeEnd { prefix: op.to_string(), rhs_start });
            stack.push(ParseCont::Expr(4));
        }
        return true;
    }
    if k0 == TokenKind::Async {
        let lbrace_off = if p.peek_n(1).kind == TokenKind::LBrace {
            Some(1)
        } else if p.peek_n(1).kind == TokenKind::Ident
            && p.peek_n(1).lexeme == "move"
            && p.peek_n(2).kind == TokenKind::LBrace
        {
            Some(2)
        } else {
            None
        };
        if let Some(off) = lbrace_off
            && let Some(end_idx) = find_matching_delim(p, p.pos + off, TokenKind::LBrace, TokenKind::RBrace)
        {
            let start = p.peek().span.start_byte;
            let end = p.tokens[end_idx].span.end_byte;
            p.pos = end_idx + 1;
            vals.push(ParseVal::Expr(Expr::Raw(p.src[start..end].to_string())));
            return true;
        }
    }
    if let Some(expr) = try_parse_php_arrow_expr(p) {
        vals.push(ParseVal::Expr(expr));
        return true;
    }
    if (matches!(k0, TokenKind::LBracket | TokenKind::Struct)
        || (k0 == TokenKind::Ident && p.peek().lexeme == "map" && p.peek_n(1).kind == TokenKind::LBracket))
        && let Some(lbrace_idx) = scan_go_type_to_lbrace(p, p.pos)
        && let Some(end_idx) = find_matching_delim(p, lbrace_idx, TokenKind::LBrace, TokenKind::RBrace)
    {
        let start = p.peek().span.start_byte;
        let end = p.tokens[end_idx].span.end_byte;
        p.pos = end_idx + 1;
        vals.push(ParseVal::Expr(Expr::Raw(p.src[start..end].to_string())));
        return true;
    }
    false
}

fn try_parse_php_arrow_expr(p: &mut Parser<'_>) -> Option<Expr> {
    let is_static = p.peek_kind() == TokenKind::Ident
        && p.peek().lexeme == "static"
        && p.peek_n(1).kind == TokenKind::Fn
        && p.peek_n(2).kind == TokenKind::LParen;
    let is_plain = p.peek_kind() == TokenKind::Fn && p.peek_n(1).kind == TokenKind::LParen;
    if !is_static && !is_plain { return None; }
    let lparen_idx = p.pos + usize::from(is_static) + 1;
    let rparen_idx = find_matching_delim(p, lparen_idx, TokenKind::LParen, TokenKind::RParen)?;
    let mut has_php_marker = is_static
        || p.tokens[lparen_idx + 1..rparen_idx]
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Dollar | TokenKind::Amp | TokenKind::Question));
    let mut arrow_idx = rparen_idx + 1;
    if p.tokens.get(arrow_idx).is_some_and(|t| t.kind == TokenKind::Colon) {
        has_php_marker = true;
        while arrow_idx < p.tokens.len()
            && !matches!(p.tokens[arrow_idx].kind, TokenKind::FatArrow | TokenKind::Newline | TokenKind::Eof)
        {
            arrow_idx += 1;
        }
    }
    if p.tokens.get(arrow_idx).map(|t| t.kind) != Some(TokenKind::FatArrow) {
        return None;
    }
    let start = p.peek().span.start_byte;
    let (mut idx, mut depth, mut ternary_depth) = (arrow_idx + 1, 0usize, 0usize);
    let mut body_has_dollar = false;
    while idx < p.tokens.len() {
        match p.tokens[idx].kind {
            TokenKind::Dollar => body_has_dollar = true,
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                if depth == 0 { break; }
                depth -= 1;
            }
            TokenKind::Comma | TokenKind::Semicolon | TokenKind::Newline | TokenKind::Dedent | TokenKind::Eof | TokenKind::Comment
                if depth == 0 => break,
            TokenKind::Question if depth == 0 => {
                if p.tokens.get(idx + 1).is_some_and(|t| t.kind == TokenKind::Colon) { idx += 2; continue; }
                if !p.tokens.get(idx + 1).is_some_and(|t| t.kind == TokenKind::Arrow) { ternary_depth += 1; }
            }
            TokenKind::Colon if depth == 0 => {
                if ternary_depth > 0 { ternary_depth -= 1; } else { break; }
            }
            _ => {}
        }
        idx += 1;
    }
    if idx <= arrow_idx + 1 || (!has_php_marker && !body_has_dollar) { return None; }
    let end = p.tokens[idx - 1].span.end_byte;
    p.pos = idx;
    Some(Expr::Raw(p.src[start..end].trim().to_string()))
}

pub(crate) fn try_parse_infix_native_raw(
    p: &mut Parser<'_>,
    min_prec: u8,
    stack: &mut Vec<ParseCont>,
    vals: &mut Vec<ParseVal>,
) -> bool {
    if min_prec <= 3 && p.peek_kind() == TokenKind::Dot && p.peek_n(1).kind == TokenKind::Dot {
        let lhs = pop_expr(vals);
        let lhs_str = crate::printer_expr::print_expr(&lhs).replace("\\#nil", "nil");
        p.advance();
        p.advance();
        let op = if p.eat(TokenKind::Equal) { "..=" } else { ".." };
        let prefix = format!("{lhs_str}{op}");
        if is_range_stop(p.peek_kind()) || !can_start_expr_tok(p.peek_kind()) {
            vals.push(ParseVal::Expr(Expr::Raw(prefix)));
        } else {
            let rhs_start = p.peek().span.start_byte;
            stack.push(ParseCont::ExprRangeEnd { prefix, rhs_start });
            stack.push(ParseCont::Expr(4));
        }
        return true;
    }
    let valid_go_lhs = matches!(
        vals.last(),
        Some(ParseVal::Expr(Expr::Ident(s))) if !s.is_empty() && s != "new" && s != "raw"
    ) || matches!(
        vals.last(),
        Some(ParseVal::Expr(Expr::Member { kind: MemberKind::Dot, .. }))
    );
    if min_prec <= 17
        && p.peek_kind() == TokenKind::LBrace
        && p.pos > 0
        && p.tokens[p.pos - 1].span.end_byte == p.peek().span.start_byte
        && valid_go_lhs
        && let Some(end_idx) = find_matching_delim(p, p.pos, TokenKind::LBrace, TokenKind::RBrace)
    {
        let lhs = pop_expr(vals);
        let lhs_str = crate::printer_expr::print_expr(&lhs).replace("\\#nil", "nil");
        let brace_start = p.peek().span.start_byte;
        let brace_end = p.tokens[end_idx].span.end_byte;
        p.pos = end_idx + 1;
        vals.push(ParseVal::Expr(Expr::Raw(format!("{lhs_str}{}", &p.src[brace_start..brace_end]))));
        stack.push(ParseCont::ExprInfix(min_prec));
        return true;
    }
    false
}

pub(crate) fn finish_range_end(p: &Parser<'_>, prefix: String, rhs_start: usize, vals: &mut Vec<ParseVal>) {
    let _ = pop_expr(vals);
    let end = p.tokens.get(p.pos.saturating_sub(1)).map_or(rhs_start, |t| t.span.end_byte);
    let rhs = p.src.get(rhs_start..end.max(rhs_start)).unwrap_or("").trim();
    vals.push(ParseVal::Expr(Expr::Raw(format!("{prefix}{rhs}"))));
}
