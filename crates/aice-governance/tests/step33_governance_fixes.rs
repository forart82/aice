//! Step 33_01: Real-data TDD + adversarial negative-gate tests for `aice-governance`:
//! 1. JS/TS regex literals in multi-file heredoc batches (`scan_code_lex_line`)
//! 2. Pre-tool hook `rm` passthrough while preserving all shell write guards
//! 3. Ranged outline selectors (`Lstart-Lend:outline` / `outline:Lstart-Lend`)
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::heredoc_targets::{CodeLexState, scan_code_lex_line};
use aice_governance::{
    GovernanceError, HookDecision, HookMode, HookRunOptions, OutputSurface, PipelineRequest,
    ReadOp, WriteOp, authorize, detect_chained_selector_error, evaluate_hook_stdin_with_env,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_ws(tag: &str, cfg: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_s33_gov_{tag}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src/parsers")).unwrap();
    fs::write(dir.join("aice.config.json"), cfg).unwrap();
    dir
}

fn write_batch(batch: &str) -> WriteOp {
    WriteOp {
        path: None,
        symbol: None,
        code: None,
        from_file: None,
        from_stdin: false,
        delete: None,
        insert_after: None,
        insert_before: None,
        edits: None,
        batch: Some(batch.to_string()),
        create: false,
        overwrite: false,
        force: false,
        dry_run: true,
        diff: false,
        json: false,
        preserve_docs: true,
        target_paths: vec![],
    }
}

fn read_op(target: &str) -> ReadOp {
    ReadOp {
        targets: vec![target.to_string()],
        target_paths: vec![],
        outline: false,
        outline_target: false,
        full: false,
        raw: false,
        ir: false,
        depth: None,
        symbol: None,
        search: None,
        context_lines: None,
        files_only: false,
        compact: true,
        include_types: true,
        include_deps: true,
        include_callers: true,
        max_tokens: None,
        json: false,
        stats: false,
    }
}

fn eval_agy_shell(cwd: &Path, home: &Path, cmd: &str) -> HookDecision {
    let esc = cmd.replace('\\', "\\\\").replace('"', "\\\"");
    let payload = format!(
        "{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"{esc}\"}}}}}}"
    );
    let home_s = home.to_string_lossy().into_owned();
    evaluate_hook_stdin_with_env(
        &payload,
        cwd,
        &HookRunOptions { mode: HookMode::Active, force_agy: None },
        &|k| matches!(k, "HOME" | "AICE_AGENT_HOME").then(|| home_s.clone()),
    )
    .decision
}

fn eval_claude_shell(cwd: &Path, home: &Path, cmd: &str) -> HookDecision {
    let esc = cmd.replace('\\', "\\\\").replace('"', "\\\"");
    let payload = format!(
        "{{\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"{esc}\"}},\"cwd\":\"{}\"}}",
        cwd.display()
    );
    let home_s = home.to_string_lossy().into_owned();
    evaluate_hook_stdin_with_env(
        &payload,
        cwd,
        &HookRunOptions { mode: HookMode::Active, force_agy: None },
        &|k| matches!(k, "HOME" | "AICE_AGENT_HOME").then(|| home_s.clone()),
    )
    .decision
}

#[test]
fn s33_01_js_ts_regex_literals_in_multifile_heredoc_batch_do_not_swallow_headers() {
    let dir = fresh_ws("js_regex_batch", "{\"enabled\":true}\n");
    fs::write(dir.join("src/parsers/sql.ts"), "export const a = 1;\n").unwrap();
    fs::write(dir.join("src/parsers/graphql.ts"), "export const b = 2;\n").unwrap();

    // Exact forensic pattern from 720a50e6 sql.ts L118: even `"` inside `[^"]` leaves string mode
    // and odd `` ` `` inside `` [^`] `` pushes unclosed `st.tpl`, swallowing `graphql.ts`!
    let exact_repro_batch = concat!(
        "=== src/parsers/sql.ts:overwrite ===\n",
        "export const CREATE_RE = /\\bCREATE\\s+(?:TEMP(?:ORARY)?\\s+)?TABLE\\s+(?:IF\\s+NOT\\s+EXISTS\\s+)?(?:(?:\"[^\"]+\"|\\w+)\\.)?(?:\"([^\"]+)\"|`([^`]+)`)/gi;\n",
        "=== src/parsers/graphql.ts:overwrite ===\n",
        "export function parseGraphql(src: string): string {\n",
        "  return src.trim();\n",
        "}\n",
    );
    let gov_repro = authorize(PipelineRequest::new(
        write_batch(exact_repro_batch),
        dir.clone(),
        OutputSurface::Mcp,
    ))
    .expect("exact 720a50e6 sql.ts + graphql.ts batch must authorize both files");
    assert_eq!(
        gov_repro.state().authorized_paths().len(),
        2,
        "graphql.ts header was swallowed by sql.ts regex!"
    );

    // Additional regex shapes: char classes, escaped slashes, keyword/if-paren prefixes
    let batch = concat!(
        "=== src/parsers/sql.ts:overwrite ===\n",
        "export function parseCreate(src: string): RegExp[] {\n",
        "  const compact = /\\bCREATE...(\"[^\"]+\"|`[^`]+`...)/gi;\n",
        "  const chars = /[\"'/`\\\\]/gi;\n",
        "  const escapedSlash = /foo\\/bar\\\\/g;\n",
        "  const urlAndClassSlash = /https?:\\/\\/(\"[^\"]+\"|`[^`]+`)/gi;\n",
        "  const classCommentChars = /[/*]`[^`]+`/gi;\n",
        "  const negAny = /[^]`[^`]+`/g;\n",
        "  const afterKw = () => { return /`[^`]+`/i; };\n",
        "  if (src.length > 0) /`[^`]+`/.test(src);\n",
        "  const oddFinal = /`[^`]+`/g;\n",
        "  return [compact, chars, escapedSlash, urlAndClassSlash, classCommentChars, negAny, afterKw(), oddFinal];\n",
        "}\n",
        "=== src/parsers/graphql.ts:overwrite ===\n",
        "export function parseGraphql(src: string): string {\n",
        "  return src.trim();\n",
        "}\n",
    );

    let gov = authorize(PipelineRequest::new(
        write_batch(batch),
        dir.clone(),
        OutputSurface::Mcp,
    ))
    .expect("multi-file JS/TS batch with regex literals must authorize both files");
    let paths: Vec<String> = gov
        .state()
        .authorized_paths()
        .iter()
        .map(|p| p.canonical.display().to_string())
        .collect();
    assert_eq!(
        paths.len(),
        2,
        "graphql.ts header was swallowed by sql.ts regex! authorized={paths:?}"
    );
    assert!(paths.iter().any(|p| p.ends_with("sql.ts")));
    assert!(paths.iter().any(|p| p.ends_with("graphql.ts")));

    // Security negative gate: an escape header AFTER a regex with odd backticks MUST still be caught!
    let escape_after_regex = concat!(
        "=== src/parsers/sql.ts:overwrite ===\n",
        "const r = /\\bCREATE\\s+(?:(?:\"[^\"]+\")\\.)?(?:\"([^\"]+)\"|`([^`]+)`)/gi;\n",
        "=== /etc/shadow ===\n",
        "evil\n",
    );
    let err = authorize(PipelineRequest::new(
        write_batch(escape_after_regex),
        dir.clone(),
        OutputSurface::Mcp,
    ))
    .unwrap_err();
    assert!(
        matches!(err, GovernanceError::PathOutsideAllowedRoots(_)),
        "regex must not mask subsequent /etc/shadow escape: {err:?}"
    );

    // Direct lexer check across all JS/TS extensions + multiline operator -> regex + regex inside ${...}
    for ext in ["ts", "tsx", "js", "jsx", "mjs", "cjs"] {
        let mut st = CodeLexState::default();
        assert!(!scan_code_lex_line(
            r#"const re = /\bCREATE...("[^"]+"|`[^`]+`...)/gi;"#,
            ext,
            &mut st
        ));
        assert!(!st.is_active(), "ext={ext} left active state after regex: {st:?}");
        assert!(!scan_code_lex_line(r#"const r2 = /["'`/\\]\/\\/g;"#, ext, &mut st));
        assert!(!st.is_active(), "ext={ext} left active state after char-class/escapes: {st:?}");
        assert!(!scan_code_lex_line("const r3 =", ext, &mut st));
        assert!(!scan_code_lex_line("  /`[^`]+`/gi;", ext, &mut st));
        assert!(!st.is_active(), "ext={ext} left active state after multiline regex: {st:?}");
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn s33_01_js_ts_division_comments_templates_and_jsx_negative_gates() {
    let dir = fresh_ws("js_neg_gates", "{\"enabled\":true}\n");
    fs::write(dir.join("src/a.ts"), "export const a = 1;\n").unwrap();
    fs::write(dir.join("src/b.tsx"), "export const b = 2;\n").unwrap();

    // 1. Division MUST NOT be misparsed as regex (otherwise `"foo/bar"` or following template breaks!)
    //    Template literals containing `=== /etc/passwd ===` MUST STILL be ignored as literal text!
    let batch = concat!(
        "=== src/a.ts:overwrite ===\n",
        "export function calc(a: number, b: number, c: number, obj: { default: number }, val?: number) {\n",
        "  const d1 = a / b / c;\n",
        "  const d2 = (a + b) / c / d1;\n",
        "  const d3 = a / b; const s = \"foo/bar\"; const t1 = `\n",
        "=== /etc/passwd ===\n",
        "`;\n",
        "  const of = 10; const as = 20; const dKwId = of / as / 2;\n",
        "  const d4 = obj.default / val! / 2; const s2 = \"x/y\"; const t2 = `\n",
        "=== /etc/shadow ===\n",
        "`;\n",
        "  let m = a; const d5 = m++ / c; const t3 = `prefix ${s.replace(/[\"'`]/g, \"\")} ${/a{1,2}/g.test(s)}\n",
        "=== /etc/hosts ===\n",
        "suffix`;\n",
        "  // comment with /unclosed `backtick`\n",
        "  /* multiline comment /with `backtick`\n",
        "=== /etc/passwd ===\n",
        "  */\n",
        "  const d6 = a /* inline */ / b; const s3 = \"p/q\"; const t4 = `\n",
        "=== /etc/group ===\n",
        "`;\n",
        "  const multiDiv = a\n",
        "    / b\n",
        "    / c;\n",
        "  const divByRegexLen = a / /`[^`]+`/.source.length;\n",
        "  return [d1, d2, d3, dKwId, d4, d5, d6, multiDiv, divByRegexLen, t1, t2, t3, t4, s, s2, s3];\n",
        "}\n",
        "=== src/b.tsx:overwrite ===\n",
        "export function View() {\n",
        "  return <div><span>\"hi\"</span><span>\"there\"</span><input type=\"text\" /></div>;\n",
        "}\n",
    );

    let gov = authorize(PipelineRequest::new(
        write_batch(batch),
        dir.clone(),
        OutputSurface::Mcp,
    ))
    .expect("division, comments, templates, and JSX must all lex cleanly without false headers or leaks");
    assert_eq!(gov.state().authorized_paths().len(), 2);

    // 2. Verify template literal containing `=== fake ===` returns true (suppressed) on inner line
    let mut st = CodeLexState::default();
    assert!(scan_code_lex_line("const tpl = `", "ts", &mut st));
    assert!(scan_code_lex_line("=== fake ===", "ts", &mut st));
    assert!(scan_code_lex_line("`;", "ts", &mut st));
    assert!(!st.is_active());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn s33_02_hook_rm_passthrough_and_write_bypass_negative_gates() {
    let home = fresh_ws("hook_rm_home", "{\"enabled\":true}\n");
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    fs::write(
        home.join(".gemini/config/mcp_config.json"),
        "{\"mcpServers\":{\"aice\":{\"command\":\"aice\",\"args\":[\"mcp\"]}}}\n",
    )
    .unwrap();
    let cli_dir = fresh_ws("hook_rm_cli", "{\"enabled\":true,\"mode\":\"cli\"}\n");
    let mcp_dir = fresh_ws("hook_rm_mcp", "{\"enabled\":true,\"mode\":\"mcp\"}\n");
    let both_dir = fresh_ws("hook_rm_both", "{\"enabled\":true,\"mode\":\"both\"}\n");

    for dir in [&cli_dir, &mcp_dir, &both_dir] {
        fs::write(dir.join("src/IssueStore.php"), "<?php class IssueStore {}\n").unwrap();
        fs::write(dir.join("src/app.rs"), "pub fn app() -> i32 { 1 }\n").unwrap();
        fs::write(dir.join("src/other.rs"), "pub fn other() -> i32 { 2 }\n").unwrap();
    }

    // 1. Exact Catch-22 repro (`8182fea4` s=36) & shell rm variants MUST ALLOW across cli/mcp/both
    for dir in [&cli_dir, &mcp_dir, &both_dir] {
        for rm_cmd in [
            "rm -f src/IssueStore.php",
            "rm src/IssueStore.php",
            "rm -rf src/parsers",
            "rm -- src/IssueStore.php",
            "env rm -f src/IssueStore.php",
            "/bin/rm -f src/IssueStore.php",
            "sh -c \"rm -f src/IssueStore.php\"",
        ] {
            assert_eq!(
                eval_agy_shell(dir, &home, rm_cmd),
                HookDecision::Allow,
                "AGY active hook must allow `{rm_cmd}` in {}",
                dir.display()
            );
            assert_eq!(
                eval_claude_shell(dir, &home, rm_cmd),
                HookDecision::Allow,
                "Claude active hook must allow `{rm_cmd}` in {}",
                dir.display()
            );
        }
    }

    // 2. Chained `cat && rm` in CLI mode rewrites `cat` while preserving `rm`
    let chained = eval_agy_shell(&cli_dir, &home, "cat src/app.rs && rm -f src/IssueStore.php");
    match chained {
        HookDecision::RewriteAllow { rewritten_cmd, .. } => {
            assert!(
                rewritten_cmd.contains("aice read src/app.rs") && !rewritten_cmd.contains("--full"),
                "got: {rewritten_cmd}"
            );
            assert!(rewritten_cmd.contains("rm -f src/IssueStore.php"), "got: {rewritten_cmd}");
        }
        other => panic!("expected RewriteAllow for `cat && rm`, got {other:?}"),
    }

    // 3. Adversarial negative gates: ALL AICE-replaceable shell write ops (incl. rm with redirect / piped tee / chained writes) MUST DENY!
    for dir in [&cli_dir, &mcp_dir] {
        for blocked in [
            "rm -f src/IssueStore.php > src/app.rs",
            "rm -f src/IssueStore.php | tee src/app.rs",
            "rm -f src/IssueStore.php && sed -i 's/1/2/' src/app.rs",
            "rm -f src/IssueStore.php && echo bad > src/app.rs",
            "sed -i 's/1/2/' src/app.rs",
            "cat > src/app.rs",
            "echo hacked > src/app.rs",
            "echo hacked >> src/app.rs",
            "tee src/app.rs",
            "python3 -c \"open('src/app.rs','w').write('x')\"",
            "node -e \"require('fs').writeFileSync('src/app.rs','x')\"",
            "cp src/other.rs src/app.rs",
            "mv src/other.rs src/app.rs",
            "truncate -s 0 src/app.rs",
            "dd if=/dev/zero of=src/app.rs bs=1 count=1",
            "perl -pi -e 's/1/2/' src/app.rs",
        ] {
            assert!(
                matches!(eval_agy_shell(dir, &home, blocked), HookDecision::Deny { .. }),
                "AGY active hook MUST still deny `{blocked}` in {}",
                dir.display()
            );
            assert!(
                matches!(eval_claude_shell(dir, &home, blocked), HookDecision::Deny { .. }),
                "Claude active hook MUST still deny `{blocked}` in {}",
                dir.display()
            );
        }
    }

    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&cli_dir);
    let _ = fs::remove_dir_all(&mcp_dir);
    let _ = fs::remove_dir_all(&both_dir);
}

#[test]
fn s33_03_ranged_outline_selector_validation_and_negative_gates() {
    let dir = fresh_ws("ranged_outline", "{\"enabled\":true}\n");
    fs::write(dir.join("src/orchestrator.rs"), "pub fn run() {}\n").unwrap();
    fs::write(dir.join("src/GLBatch.ts"), "export function draw() {}\n").unwrap();
    fs::write(dir.join("src/style.css"), ".btn:hover { color: red; }\n").unwrap();

    // 1. Valid ranged outline selectors (real-world repros + edge bounds) MUST PASS
    for valid in [
        "src/orchestrator.rs:L1343-L4279:outline",
        "src/orchestrator.rs:outline:L1343-L4279",
        "src/GLBatch.ts:L1350-L2366:outline",
        "src/GLBatch.ts:outline:L1350-L2366",
        "src/orchestrator.rs:L1-L1:outline",
        "src/orchestrator.rs:outline:L1-L1",
        "src/orchestrator.rs:l10-l20:outline",
        "src/orchestrator.rs:10-20:outline",
        "src/orchestrator.rs:outline:10-20",
        "src/orchestrator.rs:L10..L20:outline",
        "src/orchestrator.rs:outline:L10..L20",
        "src/orchestrator.rs:L1-L50:outline,L100-L150:outline",
        "src/orchestrator.rs#L1343-L4279:outline",
        "src/orchestrator.rs:Foo::bar",
        "src/orchestrator.rs:L1-L2,L4-L5",
        "src/orchestrator.rs:/foo,bar:L1-L5/",
        "src/style.css:.btn:hover",
    ] {
        authorize(PipelineRequest::new(read_op(valid), dir.clone(), OutputSurface::Cli))
            .unwrap_or_else(|e| panic!("expected valid selector `{valid}` to authorize, got {e:?}"));
    }
    assert_eq!(detect_chained_selector_error("orchestrator.rs", "L1343-L4279:outline"), None);
    assert_eq!(detect_chained_selector_error("orchestrator.rs", "outline:L1343-L4279"), None);

    // 2. Hostile invalid combinations MUST REJECT with InvalidSelector
    for invalid in [
        "src/orchestrator.rs:L10-L5:outline",
        "src/orchestrator.rs:outline:L10-L5",
        "src/orchestrator.rs:L10..L5:outline",
        "src/orchestrator.rs:outline:L10..L5",
        "src/orchestrator.rs:10-5:outline",
        "src/orchestrator.rs:L0-L10:outline",
        "src/orchestrator.rs:outline:L0-L10",
        "src/orchestrator.rs:L0-L0:outline",
        "src/orchestrator.rs:0-10:outline",
        "src/orchestrator.rs:L0..L10:outline",
        "src/orchestrator.rs:L99999999999999999999999999-L1:outline",
        "src/orchestrator.rs:L1-L99999999999999999999999999:outline",
        "src/orchestrator.rs:foo:bar:baz",
        "src/orchestrator.rs:L1-L10:outline:raw",
        "src/orchestrator.rs:L1-L10:outline:foo",
        "src/orchestrator.rs:outline:L1-L10:extra",
        "src/orchestrator.rs:outline:outline:L1-L10",
        "src/orchestrator.rs:L1-L10:bogus",
        "src/orchestrator.rs:bogus:L1-L10",
        "src/orchestrator.rs:L1-L10:outlines",
        "src/orchestrator.rs:L1-L10:imports",
        "src/orchestrator.rs:imports:L1-L10",
        "src/orchestrator.rs:L1-L10:full",
        "src/orchestrator.rs:L1-L10:raw",
        "src/orchestrator.rs:L1-L10:files",
        "src/orchestrator.rs:L1-L10:",
        "src/orchestrator.rs:outline:",
        "src/orchestrator.rs::outline",
        "src/orchestrator.rs:L10:outline",
        "src/orchestrator.rs:L0:outline",
        "src/orchestrator.rs:parse_args:L1-L5",
        "src/orchestrator.rs:search:parse_args",
        "src/orchestrator.rs:outline:foo",
        "src/orchestrator.rs:foo:outline",
        "src/orchestrator.rs:L1-L5:L6-L10",
        "src/orchestrator.rs:L1-L5-L10:outline",
        "src/orchestrator.rs:-L10:outline",
        "src/orchestrator.rs:L-1-L10:outline",
        "src/orchestrator.rs:L1--L10:outline",
        "src/orchestrator.rs:L1-L10:outline,L10-L5:outline",
        "src/orchestrator.rs:L1-L10:outline,foo:bar:baz",
    ] {
        let err = authorize(PipelineRequest::new(read_op(invalid), dir.clone(), OutputSurface::Cli))
            .expect_err(&format!("expected `{invalid}` to be rejected"));
        assert!(
            matches!(err, GovernanceError::InvalidSelector(_)),
            "expected InvalidSelector for `{invalid}`, got {err:?}"
        );
    }

    // 3. Traversal disguised around `:outline` MUST still be rejected as PathOutsideAllowedRoots
    for trav in [
        "src/orchestrator.rs:../etc/passwd:outline",
        "src/orchestrator.rs:outline:../etc/passwd",
    ] {
        let err = authorize(PipelineRequest::new(read_op(trav), dir.clone(), OutputSurface::Cli))
            .expect_err(&format!("expected traversal `{trav}` to be rejected"));
        assert!(
            matches!(err, GovernanceError::PathOutsideAllowedRoots(_)),
            "expected PathOutsideAllowedRoots for `{trav}`, got {err:?}"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}
