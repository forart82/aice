fn diagnostic_header_lower(error_text: &str) -> String {
    let mut hdr = String::with_capacity(error_text.len().min(320));
    for line in error_text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("Context around ")
            || t.starts_with("Hunk payload around ")
            || t.starts_with("Closest disk context")
            || t.starts_with("Match #")
            || t.starts_with("Did you mean:")
            || t.starts_with("Expected:")
            || t.contains('│')
        {
            break;
        }
        if !hdr.is_empty() {
            hdr.push(' ');
        }
        hdr.push_str(t);
        if hdr.len() >= 480 {
            break;
        }
    }
    if hdr.is_empty() {
        error_text.to_ascii_lowercase()
    } else {
        hdr.to_ascii_lowercase()
    }
}

pub(crate) fn classify_friction_cause_ext(error_text: &str) -> &'static str {
    let lower = diagnostic_header_lower(error_text);
    if lower.contains("pre-write syntax") || lower.contains("unbalanced braces") {
        "Pre-write syntax validation rejection"
    } else if lower.contains("syntaxfirewall")
        || lower.contains("unmatched closing delimiter")
        || lower.contains("unexpected closing delimiter")
        || lower.contains("unclosed delimiter")
    {
        "Syntax / indentation validation error"
    } else if lower.contains("half-open")
        || (lower.contains("line-range")
            && (lower.contains("delimiter") || lower.contains("boundary")))
        || (lower.contains("ambiguous") && lower.contains("boundary"))
    {
        "Line-range delimiter / boundary rejection"
    } else if lower.contains("aice is disabled for this project") {
        "Project disabled via aice.config.json"
    } else if lower.contains("escapes workspace root")
        || lower.contains("outside allowed project roots")
    {
        "Access denied: path escapes workspace"
    } else if lower.contains("method not found") && lower.contains("server/discover") {
        "MCP client capability probe"
    } else if lower.contains("ambiguous hunk matched") || lower.contains("ambiguous hunk match") {
        "Ambiguous hunk match"
    } else if lower.contains("overlapping line-range edits")
        || lower.contains("overlapping line ranges")
    {
        "Overlapping line-range edits"
    } else if lower.contains("invalid regex selector") {
        "Invalid regex selector"
    } else if lower.contains("did not match target scope")
        || lower.contains("search block did not match")
        || lower.contains("search block not found")
    {
        "Hunk search block mismatch"
    } else if lower.contains("malformed hunk")
        || lower.contains("missing closing '>>>'")
        || lower.contains("without matching '==='")
    {
        "Malformed hunk delimiter / terminator"
    } else if lower.contains("empty or malformed splice block")
        || lower.contains("heredoc stream must start with")
        || (lower.contains("malformed") && lower.contains("header"))
    {
        "Malformed splice stream header / block"
    } else if lower.contains("file not found")
        || lower.contains("path not found")
        || lower.contains("target path does not exist")
        || lower.contains("no such file")
        || lower.contains("failed reading")
        || lower.contains("failed to stat")
    {
        "File read / path not found"
    } else if lower.contains("symbol not found")
        || ((lower.contains("symbol '")
            || lower.contains("symbol \"")
            || lower.contains("symbol `")
            || lower.contains("symbol:"))
            && lower.contains("not found"))
    {
        "Symbol not found (or header hijack)"
    } else if lower.contains("unsupported target") || lower.contains("unsupported language") {
        "Unsupported file extension"
    } else if lower.contains("unknown option") || lower.contains("unknown command") {
        "CLI unknown option / subcommand"
    } else if lower.contains("already exists") && lower.contains("lines") {
        "Pre-existing file overwrite guard"
    } else if lower.contains("verify command exited") || lower.contains("exited non-zero") {
        "Verify command failure"
    } else if lower.contains("json parse")
        || lower.contains("yaml parse")
        || lower.contains("invalid json")
        || lower.contains("invalid yaml")
        || lower.contains("invalid --edits json")
        || lower.contains("json error")
        || lower.contains("yaml error")
        || lower.contains("dialect hunk")
        || lower.contains("splice json manifest")
        || ((lower.contains("json") || lower.contains("yaml"))
            && (lower.contains("parse")
                || lower.contains("malformed")
                || lower.contains("failed to parse"))
            && !lower.contains("aice.config.json"))
    {
        "Dialect hunk / JSON-YAML parse error"
    } else if lower.contains("syntax")
        || lower.contains("indentation")
        || lower.contains("unterminated")
    {
        "Syntax / indentation validation error"
    } else if lower.contains("invalid line range") {
        "Invalid line range"
    } else if lower.contains("partial ") && lower.contains("written") {
        "Partial batch-splice failure"
    } else {
        "AICE execution / tool error"
    }
}
