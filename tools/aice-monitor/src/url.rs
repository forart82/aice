use std::collections::BTreeMap;

pub fn percent_decode(input: &str, plus_as_space: bool) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' if plus_as_space => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= bytes.len() {
                    return Err("truncated percent-escape".to_string());
                }
                let hi = hex_val(bytes[i + 1])
                    .ok_or_else(|| "invalid hex digit in percent-escape".to_string())?;
                let lo = hex_val(bytes[i + 2])
                    .ok_or_else(|| "invalid hex digit in percent-escape".to_string())?;
                let b = (hi << 4) | lo;
                if b == 0 {
                    return Err("null byte not permitted in URL".to_string());
                }
                out.push(b);
                i += 3;
            }
            0 => return Err("null byte not permitted in URL".to_string()),
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| "invalid UTF-8 in URL".to_string())
}

pub fn split_target(target: &str) -> Result<(String, String), String> {
    if target.is_empty() || !target.starts_with('/') {
        return Err("request target must start with '/'".to_string());
    }
    if target.contains('\0') {
        return Err("null byte not permitted in target".to_string());
    }
    let without_frag = target.split('#').next().unwrap_or(target);
    let (raw_path, raw_query) = match without_frag.split_once('?') {
        Some((p, q)) => (p, q),
        None => (without_frag, ""),
    };
    Ok((raw_path.to_string(), raw_query.to_string()))
}

pub fn parse_query(raw_query: &str) -> Result<BTreeMap<String, String>, String> {
    let mut params = BTreeMap::new();
    if raw_query.is_empty() {
        return Ok(params);
    }
    for pair in raw_query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k_raw, v_raw) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        let key = percent_decode(k_raw, true)?;
        let val = percent_decode(v_raw, true)?;
        params.insert(key, val);
    }
    Ok(params)
}

pub fn has_traversal_in_path(raw_path: &str) -> bool {
    if raw_path.contains('\\') || raw_path.contains('\0') {
        return true;
    }
    let lower = raw_path.to_ascii_lowercase();
    if lower.contains("%2e%2e")
        || lower.contains("%5c")
        || lower.contains("%00")
        || lower.contains("..%2f")
        || lower.contains("%2f..")
    {
        return true;
    }
    raw_path
        .split('/')
        .any(|seg| seg == ".." || seg == ".")
}

pub fn decode_path_segment(raw_seg: &str) -> Result<String, String> {
    let lower = raw_seg.to_ascii_lowercase();
    if lower.contains("%2f") || lower.contains("%5c") || lower.contains("%00") {
        return Err("encoded path separator or null byte not permitted".to_string());
    }
    let decoded = percent_decode(raw_seg, false)?;
    if decoded.is_empty()
        || decoded == "."
        || decoded == ".."
        || decoded.contains('/')
        || decoded.contains('\\')
        || decoded.contains('\0')
    {
        return Err("invalid path segment".to_string());
    }
    Ok(decoded)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
