use crate::regex_compile::{CharClassItem, RegexAtom, RegexNode};

pub(crate) fn parse_regex(pat: &str) -> Result<RegexNode, ()> {
    parse_regex_detailed(pat).map_err(|_| ())
}

pub(crate) fn parse_regex_detailed(pat: &str) -> Result<RegexNode, &'static str> {
    let chars: Vec<char> = pat.chars().collect();
    let mut pos = 0usize;
    let node = parse_alt(&chars, &mut pos)?;
    if pos != chars.len() {
        return Err("unmatched ')' or trailing syntax");
    }
    Ok(node)
}

fn parse_alt(c: &[char], pos: &mut usize) -> Result<RegexNode, &'static str> {
    let mut branches = vec![parse_seq(c, pos)?];
    while *pos < c.len() && c[*pos] == '|' {
        *pos += 1;
        branches.push(parse_seq(c, pos)?);
    }
    Ok(if branches.len() == 1 {
        branches.pop().ok_or("empty alternation")?
    } else {
        RegexNode::Alt(branches)
    })
}

fn parse_seq(c: &[char], pos: &mut usize) -> Result<RegexNode, &'static str> {
    let mut items = Vec::new();
    while *pos < c.len() && !matches!(c[*pos], '|' | ')') {
        let atom = parse_atom(c, pos)?;
        let node = parse_quantifier(c, pos, atom)?;
        items.push(node);
    }
    Ok(if items.len() == 1 {
        items.pop().ok_or("empty sequence")?
    } else {
        RegexNode::Seq(items)
    })
}

fn parse_atom(c: &[char], pos: &mut usize) -> Result<RegexNode, &'static str> {
    let ch = c[*pos];
    *pos += 1;
    match ch {
        '^' => Ok(RegexNode::AnchorStart),
        '$' => Ok(RegexNode::AnchorEnd),
        '.' => Ok(RegexNode::Atom(RegexAtom::Any)),
        '*' | '+' | '?' | '{' => Err("dangling quantifier or unescaped metacharacter"),
        '(' => {
            if *pos < c.len() && c[*pos] == '?' {
                if *pos + 1 < c.len() && c[*pos + 1] == ':' {
                    *pos += 2;
                } else {
                    return Err("unsupported group construct '(?...)' (lookaround, named group, or inline flags)");
                }
            }
            let inner = parse_alt(c, pos)?;
            if *pos >= c.len() || c[*pos] != ')' {
                return Err("unclosed '('");
            }
            *pos += 1;
            Ok(inner)
        }
        '[' => parse_char_class(c, pos),
        '\\' => parse_escape(c, pos),
        other => Ok(RegexNode::Atom(RegexAtom::Lit(other))),
    }
}

fn parse_escape(c: &[char], pos: &mut usize) -> Result<RegexNode, &'static str> {
    if *pos >= c.len() {
        return Err("trailing '\\'");
    }
    let ch = c[*pos];
    *pos += 1;
    match ch {
        '1'..='9' => Err("backreferences (\\1-\\9) are not supported"),
        'b' => Ok(RegexNode::WordBoundary),
        'B' => Ok(RegexNode::NonWordBoundary),
        'd' => Ok(RegexNode::Atom(RegexAtom::Digit)),
        'D' => Ok(RegexNode::Atom(RegexAtom::NotDigit)),
        'w' => Ok(RegexNode::Atom(RegexAtom::Word)),
        'W' => Ok(RegexNode::Atom(RegexAtom::NotWord)),
        's' => Ok(RegexNode::Atom(RegexAtom::Space)),
        'S' => Ok(RegexNode::Atom(RegexAtom::NotSpace)),
        'n' => Ok(RegexNode::Atom(RegexAtom::Lit('\n'))),
        't' => Ok(RegexNode::Atom(RegexAtom::Lit('\t'))),
        'r' => Ok(RegexNode::Atom(RegexAtom::Lit('\r'))),
        other => Ok(RegexNode::Atom(RegexAtom::Lit(other))),
    }
}

fn parse_char_class(c: &[char], pos: &mut usize) -> Result<RegexNode, &'static str> {
    let negated = *pos < c.len() && c[*pos] == '^';
    if negated {
        *pos += 1;
    }
    let mut items = Vec::new();
    let mut first = true;
    while *pos < c.len() && (first || c[*pos] != ']') {
        first = false;
        let item = parse_class_item(c, pos)?;
        if let CharClassItem::Single(start) = item
            && *pos + 1 < c.len()
            && c[*pos] == '-'
            && c[*pos + 1] != ']'
        {
            *pos += 1;
            if let CharClassItem::Single(end) = parse_class_item(c, pos)? {
                if start > end {
                    return Err("reversed range in character class");
                }
                items.push(CharClassItem::Range(start, end));
                continue;
            }
            return Err("invalid range in character class");
        }
        items.push(item);
    }
    if *pos >= c.len() || c[*pos] != ']' || items.is_empty() {
        return Err("invalid or unclosed character class '['");
    }
    *pos += 1;
    Ok(RegexNode::Atom(RegexAtom::Class { negated, items }))
}

fn parse_class_item(c: &[char], pos: &mut usize) -> Result<CharClassItem, &'static str> {
    if *pos >= c.len() {
        return Err("unclosed character class '['");
    }
    let ch = c[*pos];
    *pos += 1;
    if ch == '\\' {
        if *pos >= c.len() {
            return Err("trailing '\\' in character class");
        }
        let esc = c[*pos];
        *pos += 1;
        return Ok(match esc {
            'd' => CharClassItem::Digit,
            'D' => CharClassItem::NotDigit,
            'w' => CharClassItem::Word,
            'W' => CharClassItem::NotWord,
            's' => CharClassItem::Space,
            'S' => CharClassItem::NotSpace,
            'n' => CharClassItem::Single('\n'),
            't' => CharClassItem::Single('\t'),
            'r' => CharClassItem::Single('\r'),
            other => CharClassItem::Single(other),
        });
    }
    Ok(CharClassItem::Single(ch))
}

fn parse_quantifier(c: &[char], pos: &mut usize, node: RegexNode) -> Result<RegexNode, &'static str> {
    if *pos >= c.len() {
        return Ok(node);
    }
    let (min, max) = match c[*pos] {
        '*' => {
            *pos += 1;
            (0, None)
        }
        '+' => {
            *pos += 1;
            (1, None)
        }
        '?' => {
            *pos += 1;
            (0, Some(1))
        }
        '{' => {
            let save = *pos;
            if let Some(bounds) = parse_brace_bounds(c, pos) {
                bounds
            } else {
                *pos = save;
                return Ok(node);
            }
        }
        _ => return Ok(node),
    };
    if matches!(
        node,
        RegexNode::AnchorStart
            | RegexNode::AnchorEnd
            | RegexNode::WordBoundary
            | RegexNode::NonWordBoundary
    ) {
        return Err("quantifier applied to zero-width anchor");
    }
    let greedy = if *pos < c.len() && c[*pos] == '?' {
        *pos += 1;
        false
    } else {
        true
    };
    if *pos < c.len() && c[*pos] == '+' {
        return Err("possessive quantifiers are not supported");
    }
    Ok(RegexNode::Repeat {
        node: Box::new(node),
        min,
        max,
        greedy,
    })
}

fn parse_brace_bounds(c: &[char], pos: &mut usize) -> Option<(usize, Option<usize>)> {
    let mut i = *pos + 1;
    let start = i;
    while i < c.len() && c[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return None;
    }
    let min: usize = c[start..i].iter().collect::<String>().parse().ok()?;
    let max = if i < c.len() && c[i] == ',' {
        i += 1;
        let max_start = i;
        while i < c.len() && c[i].is_ascii_digit() {
            i += 1;
        }
        if i == max_start {
            None
        } else {
            let m: usize = c[max_start..i].iter().collect::<String>().parse().ok()?;
            if m < min {
                return None;
            }
            Some(m)
        }
    } else {
        Some(min)
    };
    if i >= c.len() || c[i] != '}' {
        return None;
    }
    *pos = i + 1;
    Some((min, max))
}

pub fn has_redos_risk(pat: &str) -> bool {
    if pat.len() > 512 {
        return true;
    }
    if pat.matches(".*").count() + pat.matches(".+").count() > 4 {
        return true;
    }
    let bytes = pat.as_bytes();
    let mut depth = 0usize;
    let mut inner_quant = [false; 32];
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        match bytes[i] {
            b'(' => {
                depth = (depth + 1).min(31);
                inner_quant[depth] = false;
            }
            b')' => {
                let had_quant = inner_quant[depth];
                depth = depth.saturating_sub(1);
                if had_quant && matches!(bytes.get(i + 1), Some(b'*' | b'+' | b'{')) {
                    return true;
                }
                if had_quant {
                    inner_quant[depth] = true;
                }
            }
            b'*' | b'+' => inner_quant[depth] = true,
            _ => {}
        }
        i += 1;
    }
    false
}
