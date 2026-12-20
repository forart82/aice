use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;

use aice_governance::escape_json_str;

use crate::config::is_loopback_host;
use crate::url::{parse_query, split_target};

pub const MAX_HEADER_BYTES: usize = 32 * 1024;
pub const MAX_HEADERS: usize = 64;
pub const MAX_BODY_BYTES: usize = 1024 * 1024;

pub const CSP_HEADER: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'";

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: String,
    pub raw_path: String,
    pub query: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl HttpRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_ascii_lowercase()).map(String::as_str)
    }

    pub fn query_param(&self, key: &str) -> Option<&str> {
        self.query.get(key).map(String::as_str)
    }
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub reason: &'static str,
    pub content_type: &'static str,
    pub cache_control: &'static str,
    pub extra_headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn new(status: u16, content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status,
            reason: status_reason(status),
            content_type,
            cache_control: "no-store",
            extra_headers: Vec::new(),
            body,
        }
    }

    pub fn json(status: u16, body: String) -> Self {
        Self::new(status, "application/json; charset=utf-8", body.into_bytes())
    }

    pub fn error_json(status: u16, msg: &str) -> Self {
        let mut out = String::from("{\"ok\":false,\"error\":");
        escape_json_str(msg, &mut out);
        out.push('}');
        Self::json(status, out)
    }

    pub fn markdown(body: String) -> Self {
        Self::new(200, "text/markdown; charset=utf-8", body.into_bytes())
    }

    pub fn with_header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.extra_headers.push((name, value.into()));
        self
    }

    pub fn with_cache(mut self, cache_control: &'static str) -> Self {
        self.cache_control = cache_control;
        self
    }

    pub fn method_not_allowed(allow: &str) -> Self {
        Self::error_json(405, "method not allowed").with_header("Allow", allow)
    }

    pub fn write_to(&self, stream: &mut TcpStream, head_only: bool) -> std::io::Result<()> {
        let mut head = format!(
            "HTTP/1.1 {} {}\r\n\
             Content-Type: {}\r\n\
             Content-Length: {}\r\n\
             Cache-Control: {}\r\n\
             X-Content-Type-Options: nosniff\r\n\
             X-Frame-Options: DENY\r\n\
             Referrer-Policy: no-referrer\r\n\
             Content-Security-Policy: {}\r\n\
             Connection: close\r\n",
            self.status,
            self.reason,
            self.content_type,
            self.body.len(),
            self.cache_control,
            CSP_HEADER,
        );
        for (k, v) in &self.extra_headers {
            head.push_str(k);
            head.push_str(": ");
            head.push_str(v);
            head.push_str("\r\n");
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        if !head_only && !self.body.is_empty() {
            stream.write_all(&self.body)?;
        }
        stream.flush()
    }
}

pub fn read_request(stream: &mut TcpStream, enforce_loopback_host: bool) -> Result<HttpRequest, HttpResponse> {
    let mut reader = BufReader::new(stream.try_clone().map_err(|_| HttpResponse::error_json(500, "stream clone failed"))?);
    let mut req_line = String::new();
    let line_len = read_bounded_line(&mut reader, &mut req_line, MAX_HEADER_BYTES)?;
    if line_len == 0 {
        return Err(HttpResponse::error_json(400, "empty request"));
    }
    let req_line = req_line.trim_end_matches(['\r', '\n']);
    let mut parts = req_line.split_whitespace();
    let method = parts.next().ok_or_else(|| HttpResponse::error_json(400, "missing method"))?.to_string();
    let target = parts.next().ok_or_else(|| HttpResponse::error_json(400, "missing request target"))?;
    let version = parts.next().ok_or_else(|| HttpResponse::error_json(400, "missing HTTP version"))?;
    if parts.next().is_some() {
        return Err(HttpResponse::error_json(400, "malformed request line"));
    }
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(HttpResponse::error_json(505, "unsupported HTTP version"));
    }
    let (raw_path, raw_query) = split_target(target).map_err(|e| HttpResponse::error_json(400, &e))?;
    let query = parse_query(&raw_query).map_err(|e| HttpResponse::error_json(400, &e))?;

    let mut total_bytes = line_len;
    let mut headers = BTreeMap::new();
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = read_bounded_line(&mut reader, &mut line, MAX_HEADER_BYTES.saturating_sub(total_bytes))?;
        if n == 0 {
            return Err(HttpResponse::error_json(400, "unexpected EOF in headers"));
        }
        total_bytes += n;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if headers.len() >= MAX_HEADERS {
            return Err(HttpResponse::error_json(431, "too many headers"));
        }
        let (k, v) = trimmed
            .split_once(':')
            .ok_or_else(|| HttpResponse::error_json(400, "malformed header line"))?;
        let key = k.trim().to_ascii_lowercase();
        if key.is_empty() {
            return Err(HttpResponse::error_json(400, "empty header name"));
        }
        let val = v.trim().to_string();
        if key == "content-length" {
            let parsed = val
                .parse::<usize>()
                .map_err(|_| HttpResponse::error_json(400, "invalid Content-Length"))?;
            if let Some(prev) = content_length
                && prev != parsed
            {
                return Err(HttpResponse::error_json(400, "conflicting Content-Length headers"));
            }
            content_length = Some(parsed);
        }
        headers.insert(key, val);
    }

    if let Some(te) = headers.get("transfer-encoding")
        && !te.eq_ignore_ascii_case("identity")
    {
        return Err(HttpResponse::error_json(501, "Transfer-Encoding not supported"));
    }

    if enforce_loopback_host {
        validate_loopback_headers(&method, &headers)?;
    }

    let body_len = content_length.unwrap_or(0);
    if body_len > MAX_BODY_BYTES {
        return Err(HttpResponse::error_json(413, "request body exceeds 1 MiB limit"));
    }
    if body_len > 0
        && headers
            .get("expect")
            .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
    {
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
        let _ = stream.flush();
    }

    let mut body = vec![0u8; body_len];
    if body_len > 0 {
        reader
            .read_exact(&mut body)
            .map_err(|_| HttpResponse::error_json(400, "incomplete request body"))?;
    }

    Ok(HttpRequest {
        method,
        raw_path,
        query,
        headers,
        body,
    })
}

fn validate_loopback_headers(method: &str, headers: &BTreeMap<String, String>) -> Result<(), HttpResponse> {
    if let Some(host_val) = headers.get("host") {
        let host_only = strip_port(host_val);
        if !is_loopback_host(host_only) {
            return Err(HttpResponse::error_json(403, "non-loopback Host header rejected"));
        }
    }
    if matches!(method, "POST" | "PATCH" | "PUT" | "DELETE")
        && let Some(origin) = headers.get("origin")
    {
        let stripped = origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"))
            .unwrap_or("");
        let host_only = strip_port(stripped.split('/').next().unwrap_or(""));
        if !is_loopback_host(host_only) {
            return Err(HttpResponse::error_json(403, "cross-origin mutation rejected"));
        }
    }
    Ok(())
}

fn strip_port(authority: &str) -> &str {
    if let Some(rest) = authority.strip_prefix('[')
        && let Some(end) = rest.find(']')
    {
        return &rest[..end];
    }
    authority.split(':').next().unwrap_or(authority)
}

fn read_bounded_line<R: BufRead>(reader: &mut R, out: &mut String, max_bytes: usize) -> Result<usize, HttpResponse> {
    let mut read_total = 0usize;
    let mut buf = Vec::new();
    loop {
        let available = reader
            .fill_buf()
            .map_err(|_| HttpResponse::error_json(408, "request read timeout or error"))?;
        if available.is_empty() {
            break;
        }
        if let Some(pos) = available.iter().position(|b| *b == b'\n') {
            let chunk = &available[..=pos];
            let chunk_len = chunk.len();
            read_total += chunk_len;
            if read_total > max_bytes {
                return Err(HttpResponse::error_json(431, "request headers too large"));
            }
            buf.extend_from_slice(chunk);
            reader.consume(chunk_len);
            break;
        }
        let len = available.len();
        read_total += len;
        if read_total > max_bytes {
            return Err(HttpResponse::error_json(431, "request headers too large"));
        }
        buf.extend_from_slice(available);
        reader.consume(len);
    }
    *out = String::from_utf8(buf).map_err(|_| HttpResponse::error_json(400, "invalid UTF-8 in headers"))?;
    Ok(read_total)
}

pub fn status_reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        505 => "HTTP Version Not Supported",
        _ => "Error",
    }
}
