use std::fs;
use std::path::{Path, PathBuf};

const PROHIBITED_CRATES: [&str; 10] = [
    "clap",
    "serde",
    "serde_json",
    "sqlparser",
    "pg_query",
    "graphql-parser",
    "regex",
    "ignore",
    "toml",
    "tiktoken-rs",
];

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut in_str = false;
    let mut block_depth = 0usize;
    while i < chars.len() {
        if block_depth > 0 {
            if chars[i] == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
                block_depth += 1;
                i += 2;
            } else if chars[i] == '*' && i + 1 < chars.len() && chars[i + 1] == '/' {
                block_depth -= 1;
                i += 2;
                if block_depth == 0 {
                    out.push(' ');
                }
            } else {
                i += 1;
            }
            continue;
        }
        if in_str {
            out.push(chars[i]);
            if chars[i] == '\\' && i + 1 < chars.len() {
                i += 1;
                out.push(chars[i]);
            } else if chars[i] == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if chars[i] == '\'' {
            // Skip char literal like '"' or '\n' without confusing string state.
            if i + 2 < chars.len() && chars[i + 1] != '\\' && chars[i + 2] == '\'' {
                out.push(chars[i]);
                out.push(chars[i + 1]);
                out.push(chars[i + 2]);
                i += 3;
                continue;
            }
            if i + 3 < chars.len() && chars[i + 1] == '\\' && chars[i + 3] == '\'' {
                out.push(chars[i]);
                out.push(chars[i + 1]);
                out.push(chars[i + 2]);
                out.push(chars[i + 3]);
                i += 4;
                continue;
            }
        }
        if chars[i] == '"' {
            in_str = true;
            out.push(chars[i]);
            i += 1;
        } else if chars[i] == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if chars[i] == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            block_depth = 1;
            i += 2;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn normalize_ws(src: &str) -> String {
    let mut collapsed = String::with_capacity(src.len());
    let mut prev_ws = false;
    for ch in src.chars() {
        if ch.is_ascii_whitespace() {
            if !prev_ws {
                collapsed.push(' ');
                prev_ws = true;
            }
        } else {
            collapsed.push(ch);
            prev_ws = false;
        }
    }
    collapsed
        .replace(" :: ", "::")
        .replace(":: ", "::")
        .replace(" ::", "::")
        .replace(" . ", ".")
        .replace(". ", ".")
        .replace(" .", ".")
        .replace(" (", "(")
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_dq = false;
    let mut in_sq = false;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_dq {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_dq = false;
            }
        } else if in_sq {
            if b == b'\'' {
                in_sq = false;
            }
        } else if b == b'"' {
            in_dq = true;
        } else if b == b'\'' {
            in_sq = true;
        } else if b == b'#' {
            return &line[..i];
        }
        i += 1;
    }
    line
}

fn extract_package_aliases(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i + 7 < bytes.len() {
        if &bytes[i..i + 7] == b"package" {
            let prev_ok =
                i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_' || bytes[i - 1] == b'-');
            let mut j = i + 7;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if prev_ok && j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let q = bytes[j];
                    j += 1;
                    let start = j;
                    while j < bytes.len() && bytes[j] != q {
                        j += 1;
                    }
                    if j < bytes.len() {
                        out.push(line[start..j].to_string());
                        i = j + 1;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    out
}

#[test]
fn prohibited_dependencies_absent() {
    let root = workspace_root();
    let mut manifests = vec![root.join("Cargo.toml")];
    for entry in fs::read_dir(root.join("crates")).expect("read crates").flatten() {
        let m = entry.path().join("Cargo.toml");
        if m.is_file() {
            manifests.push(m);
        }
    }

    for manifest in manifests {
        let raw = fs::read_to_string(&manifest).expect("read Cargo.toml");
        let mut in_dep_section = false;
        for (line_no, raw_line) in raw.lines().enumerate() {
            let line = strip_toml_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                let section = &line[1..line.len() - 1];
                in_dep_section = section.ends_with("dependencies")
                    || section.contains("dependencies.");
                continue;
            }
            if !in_dep_section {
                continue;
            }
            if let Some((lhs, _)) = line.split_once('=') {
                let dep = lhs
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'')
                    .split('.')
                    .next()
                    .unwrap_or("");
                assert!(
                    !PROHIBITED_CRATES.contains(&dep),
                    "Prohibited dependency '{dep}' in {} at line {}",
                    manifest.display(),
                    line_no + 1
                );
            }
            for pkg in extract_package_aliases(line) {
                assert!(
                    !PROHIBITED_CRATES.contains(&pkg.as_str()),
                    "Prohibited aliased dependency '{pkg}' in {} at line {}",
                    manifest.display(),
                    line_no + 1
                );
            }
        }
    }
}

fn contains_ident_call(code: &str, pat: &str) -> bool {
    let mut start = 0;
    while let Some(idx) = code[start..].find(pat) {
        let abs = start + idx;
        let prev_ok = abs == 0
            || !code[..abs]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if prev_ok {
            return true;
        }
        start = abs + pat.len();
    }
    false
}

fn contains_exact_ident(code: &str, ident: &str) -> bool {
    let mut start = 0;
    while let Some(idx) = code[start..].find(ident) {
        let abs = start + idx;
        let prev_ok = abs == 0
            || !code[..abs]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let end = abs + ident.len();
        let next_ok = end == code.len()
            || !code[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if prev_ok && next_ok {
            return true;
        }
        start = abs + ident.len();
    }
    false
}

#[test]
fn stdout_and_disk_write_bypass_guard() {
    let root = workspace_root();
    let mut files = Vec::new();
    for entry in fs::read_dir(root.join("crates")).expect("read crates").flatten() {
        collect_rs_files(&entry.path().join("src"), &mut files);
    }

    let authorized_disk_write_prefixes = [
        "crates/aice-batch-write/src/",
        "crates/aice-telemetry/src/ledger.rs",
        "crates/aice-telemetry/src/error_log.rs",
        "crates/aice-governance/src/config.rs",
        "crates/aice-governance/src/rules_sync.rs",
        "crates/aice-cli/src/verify_spill.rs",
    ];

    for path in files {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let stripped = strip_comments(&fs::read_to_string(&path).expect("read source"));
        let norm = normalize_ws(&stripped);

        if rel != "crates/aice-pipeline/src/writer.rs" {
            let stdout_check = if matches!(
                rel.as_str(),
                "crates/aice-cli/src/cmd_verify.rs" | "crates/aice-ast-engine/src/git_meta.rs"
            ) {
                norm.replace(".stdout(Stdio::piped())", "")
            } else {
                norm.clone()
            };
            for pat in ["println!", "print!", "io::stdout", "stdout("] {
                assert!(
                    !contains_ident_call(&stdout_check, pat),
                    "Forbidden stdout reference '{pat}' in {rel}"
                );
            }
            for ident in ["Stdout", "from_raw_fd"] {
                assert!(
                    !contains_exact_ident(&norm, ident),
                    "Forbidden stdout identifier '{ident}' in {rel}"
                );
            }
        }

        let is_authorized_writer = authorized_disk_write_prefixes
            .iter()
            .any(|prefix| rel.starts_with(prefix));
        if !is_authorized_writer {
            for pat in [
                "fs::write",
                "OpenOptions",
                "File::create",
                "File::options",
                "fs::copy",
                "fs::rename",
                "fs::remove_file",
                "fs::remove_dir",
                "fs::remove_dir_all",
                "fs::create_dir",
                "fs::hard_link",
                "symlink",
            ] {
                assert!(
                    !norm.contains(pat),
                    "Forbidden disk write '{pat}' in {rel}"
                );
            }
        }

        assert!(
            !contains_exact_ident(&norm, "ExecutedOutcome"),
            "Unsealed ExecutedOutcome trait must not exist anywhere ({rel})"
        );
    }

    // Narrow audited boundary for Rule 11 verify overflow spill: must write ONLY under
    // $TMPDIR/temp_dir() `aice-verify-<uid>/last-fail.log` with no caller-supplied destination path.
    let spill_src = strip_comments(
        &fs::read_to_string(root.join("crates/aice-cli/src/verify_spill.rs"))
            .expect("read verify_spill.rs"),
    );
    let spill_norm = normalize_ws(&spill_src);
    assert!(
        !spill_norm.contains("pub fn "),
        "verify_spill.rs must not expose any public pub fn"
    );
    assert_eq!(
        spill_norm.matches("pub(crate) fn ").count(),
        1,
        "verify_spill.rs must expose strictly one pub(crate) fn entry point"
    );
    let spill_sig = extract_fn_signature(&spill_src, "pub(crate) fn write_verify_spill_log");
    let spill_sig_norm = normalize_ws(spill_sig);
    assert!(
        spill_sig_norm.contains("write_verify_spill_log(content: &str)"),
        "write_verify_spill_log must accept only content: &str (no caller path), got: {spill_sig_norm}"
    );
    for req in [
        "\"TMPDIR\"",
        "std::env::temp_dir()",
        "aice-verify-",
        "\"last-fail.log\"",
        "0o700",
        "0o600",
        "symlink_metadata",
    ] {
        assert!(
            spill_norm.contains(req),
            "verify_spill.rs missing required temp-only spill invariant '{req}'"
        );
    }
    assert!(
        !contains_exact_ident(&spill_norm, "unsafe"),
        "verify_spill.rs must contain zero unsafe blocks"
    );
}

#[test]
fn typestate_seal_and_firewall_integrity() {
    let root = workspace_root();

    let typestate = strip_comments(
        &fs::read_to_string(root.join("crates/aice-governance/src/typestate.rs"))
            .expect("read typestate.rs"),
    );
    let gov_block = extract_struct_body(&typestate, "pub struct Governed");
    assert!(gov_block.contains("_sealed: ()"));
    assert!(!gov_block.contains("pub "), "Governed must have zero pub fields");
    assert!(
        !has_derive_clone(&typestate, "pub struct Governed"),
        "Governed must not derive Clone"
    );

    let admin_gov_block = extract_struct_body(&typestate, "pub struct AdminGoverned");
    assert!(admin_gov_block.contains("_sealed: ()"));
    assert!(
        !admin_gov_block.contains("pub "),
        "AdminGoverned must have zero pub fields"
    );
    assert!(
        !has_derive_clone(&typestate, "pub struct AdminGoverned"),
        "AdminGoverned must not derive Clone"
    );

    let req_block = extract_struct_body(&typestate, "pub struct PipelineRequest");
    assert!(
        !req_block.contains("pub "),
        "PipelineRequest<S, Op> must have zero pub fields"
    );

    let state = strip_comments(
        &fs::read_to_string(root.join("crates/aice-pipeline/src/state.rs"))
            .expect("read state.rs"),
    );
    let exec_block = extract_struct_body(&state, "pub struct Executed");
    assert!(exec_block.contains("_sealed: ()"));
    assert!(!exec_block.contains("pub "), "Executed must have zero pub fields");

    let seal = strip_comments(
        &fs::read_to_string(root.join("crates/aice-pipeline/src/seal.rs"))
            .expect("read seal.rs"),
    );
    let metered_block = extract_struct_body(&seal, "pub struct MeteredOutput");
    assert!(metered_block.contains("_sealed: ()"));
    assert!(
        !metered_block.contains("pub "),
        "MeteredOutput must have zero pub fields"
    );
    let seal_verify_sig = extract_fn_signature(&seal, "pub fn seal_verify_output");
    let seal_verify_norm = normalize_ws(seal_verify_sig);
    assert!(
        seal_verify_norm.contains("&AdminGoverned") || seal_verify_norm.contains("&Governed"),
        "seal_verify_output must require a sealed governance token (&AdminGoverned or &Governed), got: {seal_verify_norm}"
    );
    assert!(
        !seal_verify_norm.contains("project_root: &Path") && !seal_verify_norm.contains("project_root:&Path"),
        "seal_verify_output must not accept an unsealed bare project_root: &Path: {seal_verify_norm}"
    );

    assert!(
        !root.join("crates/aice-telemetry/src/writer.rs").exists(),
        "aice-telemetry must not contain writer.rs"
    );
    assert!(
        !root.join("crates/aice-telemetry/src/seal.rs").exists(),
        "aice-telemetry must not contain legacy unsealed seal.rs"
    );

    for rel in [
        "crates/aice-lang-registry/src/traits.rs",
        "crates/aice-ast-engine/src/firewall.rs",
    ] {
        let src = fs::read_to_string(root.join(rel)).expect("read firewall source");
        assert!(
            !src.contains("force"),
            "SyntaxFirewall must never accept a force parameter ({rel})"
        );
    }

    let pipeline_lib = normalize_ws(&strip_comments(
        &fs::read_to_string(root.join("crates/aice-pipeline/src/lib.rs"))
            .expect("read aice-pipeline/src/lib.rs"),
    ));
    for flow_mod in [
        "admin_flow",
        "find_flow",
        "read_flow",
        "search_flow",
        "write_flow",
    ] {
        assert!(
            !pipeline_lib.contains(&format!("pub mod {flow_mod}")),
            "aice-pipeline flow module '{flow_mod}' must be private, not pub mod"
        );
    }
    let mut rest = pipeline_lib.as_str();
    while let Some(idx) = rest.find("pub mod ") {
        let after = &rest[idx + "pub mod ".len()..];
        let ident: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        assert!(
            !ident.ends_with("_flow"),
            "aice-pipeline/src/lib.rs must not expose pub mod {ident}"
        );
        rest = after;
    }
}

#[test]
fn mcp_surface_lock() {
    let root = workspace_root();
    let mcp = fs::read_to_string(root.join("crates/aice-cli/src/mcp_server.rs"))
        .expect("read mcp_server.rs");
    assert!(
        mcp.contains("[\"aice_read\", \"aice_splice\"]"),
        "MCP_EXPOSED_TOOLS must strictly expose [\"aice_read\", \"aice_splice\"]"
    );
    for legacy in [
        "aice_context",
        "aice_outline",
        "aice_idioms",
        "aice_create",
        "aice_gain",
        "aice_project_config",
        "aice_write",
        "aice_read_file",
        "aice_find",
        "aice_search",
        "aice_status",
    ] {
        assert!(
            !mcp.contains(legacy),
            "Legacy hidden MCP tool '{legacy}' must not appear in mcp_server.rs"
        );
    }
}

#[test]
fn watch1_comma_selector_symmetry_and_no_process_spawn() {
    let root = workspace_root();
    let cmd_write = strip_comments(
        &fs::read_to_string(root.join("crates/aice-cli/src/cmd_write.rs"))
            .expect("read cmd_write.rs"),
    );
    assert!(
        cmd_write.contains("has_regex_selector_part"),
        "cmd_write.rs must use has_regex_selector_part for Watch #1 comma-selector symmetry"
    );
    assert!(
        !cmd_write.contains(".starts_with('/')"),
        "cmd_write.rs must not regress to single-part .starts_with('/') selector check"
    );

    let mut files = Vec::new();
    for entry in fs::read_dir(root.join("crates")).expect("read crates").flatten() {
        collect_rs_files(&entry.path().join("src"), &mut files);
    }
    const ALLOWED_VERIFY_SPAWN: &str = "crates/aice-cli/src/cmd_verify.rs";
    const ALLOWED_GIT_SPAWN: &str = "crates/aice-ast-engine/src/git_meta.rs";
    let mut verify_spawn_seen = false;
    let mut git_spawn_seen = false;
    for path in files {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let stripped = normalize_ws(&strip_comments(
            &fs::read_to_string(&path).expect("read source"),
        ));
        if rel == ALLOWED_VERIFY_SPAWN {
            verify_spawn_seen = true;
            continue;
        }
        if rel == ALLOWED_GIT_SPAWN {
            git_spawn_seen = true;
            assert!(
                stripped.contains("Command::new(\"git\")"),
                "{ALLOWED_GIT_SPAWN} must invoke literal Command::new(\"git\")"
            );
            assert_eq!(
                stripped.matches("Command::new(").count(),
                1,
                "{ALLOWED_GIT_SPAWN} must contain strictly one Command::new(\"git\") call"
            );
            assert!(
                stripped.contains("\"--no-pager\""),
                "{ALLOWED_GIT_SPAWN} must pass \"--no-pager\" to git"
            );
            for shell in ["\"sh\"", "\"bash\"", "\"cmd\"", "\"/bin/sh\"", "\"powershell\"", "\"pwsh\""] {
                assert!(
                    !stripped.contains(shell),
                    "{ALLOWED_GIT_SPAWN} must NEVER invoke shell {shell}"
                );
            }
            continue;
        }
        assert!(
            !stripped.contains("process::Command"),
            "External process spawn (std::process::Command) is forbidden in {rel} (allowed ONLY in {ALLOWED_VERIFY_SPAWN} and {ALLOWED_GIT_SPAWN})"
        );
        if matches!(
            rel.as_str(),
            "crates/aice-cli/src/mcp_server.rs"
                | "crates/aice-cli/src/cmd_read.rs"
                | "crates/aice-cli/src/cmd_write.rs"
                | "crates/aice-cli/src/cmd_discover.rs"
        ) {
            assert!(
                !stripped.contains("cmd_verify"),
                "Opt-in cmd_verify must never be reachable from {rel}"
            );
        }
    }
    assert!(
        verify_spawn_seen,
        "Expected opt-in spawn boundary {ALLOWED_VERIFY_SPAWN} to exist"
    );
    assert!(
        git_spawn_seen,
        "Expected audited read-only git boundary {ALLOWED_GIT_SPAWN} to exist"
    );
}

fn extract_fn_signature<'a>(src: &'a str, marker: &str) -> &'a str {
    let start = src.find(marker).expect("fn marker");
    let rest = &src[start..];
    let open = rest.find('{').expect("fn open brace");
    &rest[..open]
}

fn extract_struct_body<'a>(src: &'a str, marker: &str) -> &'a str {
    let start = src.find(marker).expect("struct marker");
    let rest = &src[start..];
    let open = rest.find('{').expect("struct open brace");
    let close = rest[open..].find('}').expect("struct close brace");
    &rest[open + 1..open + close]
}

fn has_derive_clone(src: &str, marker: &str) -> bool {
    let Some(pos) = src.find(marker) else {
        return false;
    };
    let mut rest = src[..pos].trim_end();
    let mut attr_block = String::new();
    while rest.ends_with(']') {
        let Some(open_idx) = rest.rfind("#[") else {
            break;
        };
        attr_block.push_str(&rest[open_idx..]);
        attr_block.push('\n');
        rest = rest[..open_idx].trim_end();
    }
    attr_block.contains("derive") && contains_exact_ident(&attr_block, "Clone")
}

#[test]
fn idioms_crate_boundary_hygiene() {
    let root = workspace_root();
    let idioms_dir = root.join("crates/aice-idioms");
    assert!(idioms_dir.is_dir(), "crates/aice-idioms crate must exist");
    let manifest = fs::read_to_string(idioms_dir.join("Cargo.toml")).expect("read aice-idioms Cargo.toml");
    let mut in_deps = false;
    for (line_no, raw_line) in manifest.lines().enumerate() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let sec = &line[1..line.len() - 1];
            in_deps = sec.ends_with("dependencies") || sec.contains("dependencies.");
            continue;
        }
        if !in_deps {
            continue;
        }
        if let Some((lhs, _)) = line.split_once('=') {
            let dep = lhs.trim().trim_matches('"').trim_matches('\'').split('.').next().unwrap_or("");
            assert!(
                !PROHIBITED_CRATES.contains(&dep),
                "Prohibited dep '{dep}' in aice-idioms/Cargo.toml line {}",
                line_no + 1
            );
        }
        for pkg in extract_package_aliases(line) {
            assert!(
                !PROHIBITED_CRATES.contains(&pkg.as_str()),
                "Prohibited aliased dep '{pkg}' in aice-idioms/Cargo.toml line {}",
                line_no + 1
            );
        }
    }

    let mut files = Vec::new();
    collect_rs_files(&idioms_dir.join("src"), &mut files);
    assert!(!files.is_empty(), "aice-idioms/src must contain Rust sources");
    for path in files {
        let rel = path.strip_prefix(&root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        let norm = normalize_ws(&strip_comments(&fs::read_to_string(&path).expect("read idioms src")));
        for pat in ["println!", "print!", "io::stdout", "stdout("] {
            assert!(!contains_ident_call(&norm, pat), "Forbidden stdout '{pat}' in {rel}");
        }
        for ident in ["Stdout", "from_raw_fd"] {
            assert!(!contains_exact_ident(&norm, ident), "Forbidden stdout ident '{ident}' in {rel}");
        }
        for pat in [
            "fs::write", "OpenOptions", "File::create", "File::options", "fs::copy",
            "fs::rename", "fs::remove_file", "fs::remove_dir", "fs::remove_dir_all",
            "fs::create_dir", "fs::hard_link", "symlink", "process::Command", "Command::new",
        ] {
            assert!(!norm.contains(pat), "Forbidden side effect '{pat}' in {rel}");
        }
    }

    let tools_list = aice_pipeline::build_tools_list_result().to_compact_string().to_ascii_lowercase();
    assert!(
        !tools_list.contains("idiom"),
        "aice-idioms must never surface as an MCP tool or schema parameter: {tools_list}"
    );
}

#[test]
fn zero_new_flags_14_subcommands_and_strict_2_tool_mcp_schema() {
    let root = workspace_root();
    // 1. Strictly 14 CLI subcommands
    let expected_cmds = [
        "read", "search", "find", "splice", "verify", "doctor", "enable", "disable", "config",
        "agents", "gain", "analyze", "mcp", "benchmark",
    ];
    assert_eq!(expected_cmds.len(), 14);
    for cmd in expected_cmds {
        assert_eq!(
            aice_cli::cli::canonical_command_name(cmd),
            Some(cmd),
            "canonical subcommand '{cmd}' missing"
        );
    }
    for bogus in ["idioms", "git", "status-all", "check", "lint", "patch"] {
        assert_eq!(
            aice_cli::cli::canonical_command_name(bogus),
            None,
            "unexpected subcommand '{bogus}' added"
        );
    }
    let help_text = fs::read_to_string(root.join("crates/aice-pipeline/src/help_text.rs"))
        .expect("read help_text.rs");
    let footer_line = help_text
        .lines()
        .find(|l| l.contains("ALL COMMANDS:"))
        .expect("ALL COMMANDS footer");
    let listed: Vec<&str> = footer_line
        .split("ALL COMMANDS:")
        .nth(1)
        .unwrap()
        .trim_end_matches(['"', ';', 'n', '\\'])
        .split('|')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    assert_eq!(listed, expected_cmds, "help ALL COMMANDS must stay strictly 14 commands");
    assert!(!help_text.contains("--color"), "dead --color claim must be removed from help_text.rs");
    let help_sub = fs::read_to_string(root.join("crates/aice-pipeline/src/help_subcommands.rs"))
        .expect("read help_subcommands.rs");
    assert!(!help_sub.contains("--color"), "dead --color claim must not appear in help_subcommands.rs");

    // 2. Reject newly invented & retired Tier-1 CLI flags across read/search/splice/enable/config/gain/analyze
    for bad_argv in [
        &["--color", "read", "a.rs"][..],
        &["--no-color", "read", "a.rs"][..],
        &["read", "--git", "a.rs"][..],
        &["read", "--no-git", "a.rs"][..],
        &["read", "--idioms", "a.rs"][..],
        &["read", "--search", "foo"][..],
        &["read", "--files"][..],
        &["search", "--git", "foo"][..],
        &["splice", "--partial", "a.rs"][..],
        &["splice", "--atomic", "a.rs"][..],
        &["splice", "--in-place", "a.rs", "-c", "x"][..],
        &["splice", "a.rs", "-t", "x"][..],
        &["splice", "a.rs", "-b", "x"][..],
        &["config", "--enable"][..],
        &["config", "--disable"][..],
        &["config", "--force"][..],
        &["gain", "-i"][..],
        &["agents", "setup", "--hook=nudge"][..],
        &["agents", "setup", "--hook=strict"][..],
        &["enable", "--idioms"][..],
        &["analyze", "--idioms"][..],
    ] {
        let args: Vec<String> = bad_argv.iter().map(|s| (*s).to_string()).collect();
        assert!(
            aice_cli::cli::parse_args(&args, &root).is_err(),
            "unexpected or retired CLI flag accepted: {bad_argv:?}"
        );
    }

    // 3. Strictly 2 MCP tools with ZERO added schema property keys
    let tools_val = aice_pipeline::build_tools_list_result();
    let tools = tools_val
        .as_object()
        .and_then(|o| o.get("tools"))
        .and_then(aice_governance::JsonValue::as_array)
        .expect("tools array");
    assert_eq!(tools.len(), 2, "MCP must expose strictly 2 tools");
    let names: Vec<&str> = tools
        .iter()
        .map(|t| t.as_object().unwrap().get("name").unwrap().as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["aice_read", "aice_splice"]);

    let read_keys: Vec<&str> = tools[0]
        .as_object()
        .unwrap()
        .get("inputSchema")
        .unwrap()
        .as_object()
        .unwrap()
        .get("properties")
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        read_keys,
        vec!["glob", "lines", "path", "paths", "search", "symbol"],
        "aice_read MCP schema must lock exact slim 6-key contract"
    );

    let splice_keys: Vec<&str> = tools[1]
        .as_object()
        .unwrap()
        .get("inputSchema")
        .unwrap()
        .as_object()
        .unwrap()
        .get("properties")
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        splice_keys,
        vec!["code", "delete", "diff", "dryRun", "filePath", "symbol"],
        "aice_splice MCP schema must lock exact slim 6-key contract"
    );
}

fn extract_fn_body<'a>(src: &'a str, marker: &str) -> &'a str {
    let start = src
        .find(marker)
        .unwrap_or_else(|| panic!("missing function marker '{marker}'"));
    let open = src[start..]
        .find('{')
        .map(|i| start + i)
        .unwrap_or_else(|| panic!("missing opening brace for '{marker}'"));
    let mut depth = 0usize;
    for (idx, ch) in src[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &src[open..=open + idx];
                }
            }
            _ => {}
        }
    }
    panic!("unclosed function body for '{marker}'");
}

#[test]
fn rule08_typestate_spine_no_shortcuts_and_authorize_before_exec() {
    let root = workspace_root();

    // 1. Negative gate: forbid dummy AdminAction::Version outside real `version` command.
    let mut rs_files = Vec::new();
    for entry in fs::read_dir(root.join("crates")).expect("read crates").flatten() {
        collect_rs_files(&entry.path().join("src"), &mut rs_files);
    }
    let allowed_version_files = [
        "crates/aice-governance/src/ops.rs",
        "crates/aice-pipeline/src/admin_flow.rs",
        "crates/aice-cli/src/cmd_admin.rs",
    ];
    for path in &rs_files {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let norm = normalize_ws(&strip_comments(
            &fs::read_to_string(path).expect("read source"),
        ));
        if norm.contains("AdminAction::Version") {
            assert!(
                allowed_version_files.contains(&rel.as_str()),
                "Forbidden dummy AdminAction::Version usage in {rel}; use a dedicated AdminAction variant"
            );
        }
    }
    // Verify cmd_admin.rs only uses AdminAction::Version inside run_version.
    let cmd_admin = normalize_ws(&strip_comments(
        &fs::read_to_string(root.join("crates/aice-cli/src/cmd_admin.rs")).expect("cmd_admin"),
    ));
    assert_eq!(
        cmd_admin.matches("AdminAction::Version").count(),
        1,
        "cmd_admin.rs must use AdminAction::Version strictly once (in run_version)"
    );
    assert!(
        extract_fn_body(&cmd_admin, "fn run_version").contains("AdminAction::Version"),
        "cmd_admin.rs AdminAction::Version must belong to run_version"
    );

    // 2. cmd_verify.rs: AdminAction::Verify + authorize_admin BEFORE execute_command + Executed->MeteredOutput->StdoutWriter::emit.
    let cmd_verify = normalize_ws(&strip_comments(
        &fs::read_to_string(root.join("crates/aice-cli/src/cmd_verify.rs")).expect("cmd_verify"),
    ));
    let verify_body = extract_fn_body(&cmd_verify, "fn run_verify");
    assert!(
        verify_body.contains("AdminAction::Verify"),
        "run_verify must authorize with AdminAction::Verify"
    );
    assert!(
        !verify_body.contains("AdminAction::Version"),
        "run_verify must not use dummy AdminAction::Version"
    );
    let verify_auth = verify_body
        .find("authorize_admin(")
        .expect("run_verify must call authorize_admin");
    let verify_exec = verify_body
        .find("execute_command(")
        .expect("run_verify must call execute_command");
    assert!(
        verify_auth < verify_exec,
        "run_verify must call authorize_admin BEFORE execute_command"
    );
    assert!(
        verify_body.contains("PipelineResult::seal_verify_executed")
            && verify_body.contains("meter_and_seal(")
            && verify_body.contains("StdoutWriter::emit("),
        "run_verify must seal via PipelineResult<Executed> -> meter_and_seal -> StdoutWriter::emit"
    );

    // 3. cmd_doctor.rs: AdminAction::Doctor + authorize_admin BEFORE collect_doctor_report + Executed->MeteredOutput->StdoutWriter::emit.
    let cmd_doctor = normalize_ws(&strip_comments(
        &fs::read_to_string(root.join("crates/aice-cli/src/cmd_doctor.rs")).expect("cmd_doctor"),
    ));
    let doctor_body = extract_fn_body(&cmd_doctor, "fn run_doctor");
    assert!(
        doctor_body.contains("AdminAction::Doctor"),
        "run_doctor must authorize with AdminAction::Doctor"
    );
    assert!(
        !doctor_body.contains("AdminAction::Version"),
        "run_doctor must not use dummy AdminAction::Version"
    );
    let doctor_auth = doctor_body
        .find("authorize_admin(")
        .expect("run_doctor must call authorize_admin");
    let doctor_exec = doctor_body
        .find("collect_doctor_report(")
        .expect("run_doctor must call collect_doctor_report");
    assert!(
        doctor_auth < doctor_exec,
        "run_doctor must call authorize_admin BEFORE collect_doctor_report"
    );
    assert!(
        doctor_body.contains("PipelineResult::seal_doctor_executed")
            && doctor_body.contains("meter_and_seal(")
            && doctor_body.contains("StdoutWriter::emit("),
        "run_doctor must seal via PipelineResult<Executed> -> meter_and_seal -> StdoutWriter::emit"
    );

    // 4. hook_flow.rs & writer.rs: zero raw-to-stdout emit_hook_json bypass; full 5-stage spine.
    let writer = normalize_ws(&strip_comments(
        &fs::read_to_string(root.join("crates/aice-pipeline/src/writer.rs")).expect("writer"),
    ));
    assert!(
        !writer.contains("emit_hook_json"),
        "writer.rs must not expose raw-to-stdout bypass StdoutWriter::emit_hook_json"
    );
    let hook_flow = normalize_ws(&strip_comments(
        &fs::read_to_string(root.join("crates/aice-pipeline/src/hook_flow.rs")).expect("hook_flow"),
    ));
    let hook_body = extract_fn_body(&hook_flow, "fn run_agents_hook");
    assert!(
        hook_body.contains("AdminAction::Hook"),
        "run_agents_hook must authorize with AdminAction::Hook"
    );
    let hook_auth = hook_body
        .find("authorize_admin(")
        .expect("run_agents_hook must call authorize_admin");
    let hook_exec = hook_body
        .find("execute_admin(")
        .expect("run_agents_hook must call execute_admin");
    assert!(
        hook_auth < hook_exec,
        "run_agents_hook must authorize BEFORE executing hook"
    );
    assert!(
        hook_body.contains("meter_and_seal(") && hook_body.contains("StdoutWriter::emit("),
        "run_agents_hook must emit via meter_and_seal -> StdoutWriter::emit"
    );
    assert!(
        !hook_flow.contains("emit_hook_json"),
        "hook_flow.rs must not call emit_hook_json"
    );

    // 5. All CLI and MCP execution entrypoints authorize before executing and emit only via spine.
    for (rel, fn_marker, auth_call, exec_call, emit_call) in [
        ("crates/aice-cli/src/cmd_read.rs", "fn run_read", "authorize(", "execute_read(", "StdoutWriter::emit(meter_and_seal("),
        ("crates/aice-cli/src/cmd_discover.rs", "fn run_find", "authorize(", "execute_find(", "StdoutWriter::emit(meter_and_seal("),
        ("crates/aice-cli/src/cmd_discover.rs", "fn run_search", "authorize(", "execute_search(", "StdoutWriter::emit(meter_and_seal("),
        ("crates/aice-cli/src/cmd_write.rs", "fn run_write", "authorize(", "execute_write(", "StdoutWriter::emit("),
        ("crates/aice-cli/src/cmd_admin.rs", "fn run_admin", "authorize_admin(", "execute_admin(", "StdoutWriter::emit(meter_and_seal("),
        ("crates/aice-cli/src/mcp_map_read.rs", "fn handle_read_with_session", "authorize(", "execute_read_with_session(", "StdoutWriter::emit_mcp_tool_result(meter_and_seal("),
        ("crates/aice-cli/src/mcp_map_write.rs", "fn handle_write", "authorize(", "execute_write(", "StdoutWriter::emit_mcp_tool_result("),
    ] {
        let src = normalize_ws(&strip_comments(
            &fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}")),
        ));
        let body = extract_fn_body(&src, fn_marker);
        let auth_pos = body
            .find(auth_call)
            .unwrap_or_else(|| panic!("{rel} ({fn_marker}) missing {auth_call}"));
        let exec_pos = body
            .find(exec_call)
            .unwrap_or_else(|| panic!("{rel} ({fn_marker}) missing {exec_call}"));
        assert!(
            auth_pos < exec_pos,
            "{rel} ({fn_marker}) must call {auth_call} BEFORE {exec_call}"
        );
        assert!(
            body.contains(emit_call),
            "{rel} ({fn_marker}) must emit via {emit_call}"
        );
    }
}
