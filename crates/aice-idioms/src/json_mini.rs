use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum JsonVal {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(BTreeMap<String, JsonVal>),
}

impl JsonVal {
    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self { Self::Bool(b) => Some(*b), _ => None }
    }
    pub(crate) fn as_str(&self) -> Option<&str> {
        match self { Self::Str(s) => Some(s.as_str()), _ => None }
    }
    pub(crate) fn as_usize(&self) -> Option<usize> {
        match self { Self::Num(n) if *n >= 0.0 && n.is_finite() => Some(n.trunc() as usize), _ => None }
    }
    pub(crate) fn as_isize(&self) -> Option<isize> {
        match self { Self::Num(n) if n.is_finite() => Some(n.trunc() as isize), _ => None }
    }
    pub(crate) fn as_arr(&self) -> Option<&[JsonVal]> {
        match self { Self::Arr(v) => Some(v.as_slice()), _ => None }
    }
    pub(crate) fn as_obj(&self) -> Option<&BTreeMap<String, JsonVal>> {
        match self { Self::Obj(m) => Some(m), _ => None }
    }
}

pub(crate) fn strip_jsonc(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let b = input.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    while i < b.len() {
        if in_str {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            if ch == '\\' && i + 1 < b.len() {
                i += ch.len_utf8();
                let next = input[i..].chars().next().unwrap();
                out.push(next);
                i += next.len_utf8();
                continue;
            }
            if ch == '"' { in_str = false; }
            i += ch.len_utf8();
            continue;
        }
        if b[i] == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
        } else if b[i] == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' { i += 1; }
        } else if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                if b[i] == b'\n' { out.push('\n'); }
                i += 1;
            }
            i = (i + 2).min(b.len());
        } else {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

pub(crate) fn parse_jsonc(raw: &str) -> Result<JsonVal, String> {
    let clean = strip_jsonc(raw);
    let mut p = Parser { s: &clean, b: clean.as_bytes(), i: 0 };
    p.ws();
    let v = p.value()?;
    p.ws();
    if p.i < p.b.len() {
        return Err(format!("trailing JSON content at byte {}", p.i));
    }
    Ok(v)
}

struct Parser<'a> {
    s: &'a str,
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
    }

    fn value(&mut self) -> Result<JsonVal, String> {
        self.ws();
        let Some(&c) = self.b.get(self.i) else { return Err("unexpected EOF in JSON".into()); };
        match c {
            b'{' => self.object(),
            b'[' => self.array(),
            b'"' => self.string().map(JsonVal::Str),
            b't' => self.lit("true", JsonVal::Bool(true)),
            b'f' => self.lit("false", JsonVal::Bool(false)),
            b'n' => self.lit("null", JsonVal::Null),
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err(format!("unexpected byte '{}' at {}", c as char, self.i)),
        }
    }

    fn lit(&mut self, kw: &str, v: JsonVal) -> Result<JsonVal, String> {
        if self.s[self.i..].starts_with(kw) {
            self.i += kw.len();
            Ok(v)
        } else {
            Err(format!("expected '{kw}' at {}", self.i))
        }
    }

    fn object(&mut self) -> Result<JsonVal, String> {
        self.i += 1;
        let mut map = BTreeMap::new();
        loop {
            self.ws();
            if self.b.get(self.i) == Some(&b'}') { self.i += 1; return Ok(JsonVal::Obj(map)); }
            let key = self.string()?;
            self.ws();
            if self.b.get(self.i) != Some(&b':') { return Err(format!("expected ':' at {}", self.i)); }
            self.i += 1;
            let val = self.value()?;
            map.insert(key, val);
            self.ws();
            match self.b.get(self.i) {
                Some(&b',') => {
                    self.i += 1;
                    self.ws();
                    if self.b.get(self.i) == Some(&b'}') { self.i += 1; return Ok(JsonVal::Obj(map)); }
                }
                Some(&b'}') => { self.i += 1; return Ok(JsonVal::Obj(map)); }
                _ => return Err(format!("expected ',' or '}}' at {}", self.i)),
            }
        }
    }

    fn array(&mut self) -> Result<JsonVal, String> {
        self.i += 1;
        let mut arr = Vec::new();
        loop {
            self.ws();
            if self.b.get(self.i) == Some(&b']') { self.i += 1; return Ok(JsonVal::Arr(arr)); }
            arr.push(self.value()?);
            self.ws();
            match self.b.get(self.i) {
                Some(&b',') => {
                    self.i += 1;
                    self.ws();
                    if self.b.get(self.i) == Some(&b']') { self.i += 1; return Ok(JsonVal::Arr(arr)); }
                }
                Some(&b']') => { self.i += 1; return Ok(JsonVal::Arr(arr)); }
                _ => return Err(format!("expected ',' or ']' at {}", self.i)),
            }
        }
    }

    fn string(&mut self) -> Result<String, String> {
        if self.b.get(self.i) != Some(&b'"') { return Err(format!("expected '\"' at {}", self.i)); }
        self.i += 1;
        let mut out = String::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            if c == b'"' { self.i += 1; return Ok(out); }
            if c == b'\\' {
                self.i += 1;
                let esc = *self.b.get(self.i).ok_or_else(|| "unterminated escape".to_string())?;
                self.i += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0c'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let hex = self.s.get(self.i..self.i + 4).ok_or_else(|| "short \\u escape".to_string())?;
                        let code = u32::from_str_radix(hex, 16).map_err(|_| "bad \\u hex".to_string())?;
                        self.i += 4;
                        if let Some(ch) = char::from_u32(code) { out.push(ch); }
                    }
                    _ => return Err(format!("invalid escape \\{}", esc as char)),
                }
            } else {
                let ch = self.s[self.i..].chars().next().unwrap();
                out.push(ch);
                self.i += ch.len_utf8();
            }
        }
        Err("unterminated JSON string".into())
    }

    fn number(&mut self) -> Result<JsonVal, String> {
        let start = self.i;
        if self.b.get(self.i) == Some(&b'-') { self.i += 1; }
        while self.i < self.b.len() && self.b[self.i].is_ascii_digit() { self.i += 1; }
        if self.b.get(self.i) == Some(&b'.') {
            self.i += 1;
            while self.i < self.b.len() && self.b[self.i].is_ascii_digit() { self.i += 1; }
        }
        if matches!(self.b.get(self.i), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.b.get(self.i), Some(b'+' | b'-')) { self.i += 1; }
            while self.i < self.b.len() && self.b[self.i].is_ascii_digit() { self.i += 1; }
        }
        let n: f64 = self.s[start..self.i].parse().map_err(|_| format!("invalid number at {start}"))?;
        Ok(JsonVal::Num(n))
    }
}
