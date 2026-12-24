//! Step 34_02: Red -> Green -> Refactor real-data & adversarial TDD suite
//! covering all 3 `aice-batch-read` fix clusters (zero mocked production logic):
//! 1. Nearest-existing-ancestor `Did you mean:` suggestions for multi-level missing paths
//!    (with gitignore, garbage-noise, symlink, and outside-root escape negative gates)
//! 2. Explicit `:Lstart-Lend` slices on HTML (`<style>`, `<script>`, straddling, top) & XML
//!    NEVER collapsing to `pub component Page:\n  pass` or dropping lines (with normal HTML
//!    read & `:outline` negative gates)
//! 3. Explicit same-turn parallel continuation cue on multi-chunk inline-cap footers while
//!    preserving backward-compatible `next:` / ` | parallel:` substrings & 1-chunk omission
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use aice_batch_read::budget::DEFAULT_MCP_MULTI_BYTE_BUDGET;
use aice_batch_read::discovery::format_find_pack;
use aice_batch_read::search::execute_search_with_session;
use aice_batch_read::{BatchReadPack, execute_batch_read_with_session};
use aice_find_engine::{FindWalkOpts, walk_governed_with_opts};
use aice_governance::{FindOp, OutputSurface, PipelineRequest, ReadOp, SearchOp, authorize};

static SEQ: AtomicUsize = AtomicUsize::new(1);

struct TempWs(PathBuf);

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aice_s34_br_{tag}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }

    fn read(&self, op: ReadOp, surface: OutputSurface) -> BatchReadPack {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface)).unwrap();
        execute_batch_read_with_session(gov.state(), &op, None).unwrap()
    }

    fn try_read(&self, op: ReadOp, surface: OutputSurface) -> Result<BatchReadPack, String> {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface))
            .map_err(|e| format!("{e:?}"))?;
        execute_batch_read_with_session(gov.state(), &op, None).map_err(|e| format!("{e:?}"))
    }

    fn search(&self, op: SearchOp, surface: OutputSurface) -> BatchReadPack {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface)).unwrap();
        execute_search_with_session(gov.state(), &op, None).unwrap()
    }

    fn try_search(&self, op: SearchOp, surface: OutputSurface) -> Result<BatchReadPack, String> {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface))
            .map_err(|e| format!("{e:?}"))?;
        execute_search_with_session(gov.state(), &op, None).map_err(|e| format!("{e:?}"))
    }

    fn find(&self, targets: &[&str], surface: OutputSurface) -> BatchReadPack {
        let op = FindOp {
            pattern: None,
            targets: targets.iter().map(|s| (*s).to_string()).collect(),
            target_paths: Vec::new(),
            depth: None,
            dirs_only: false,
            search: None,
            full: false,
            max_tokens: None,
            json: false,
        };
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), surface)).unwrap();
        let opts = FindWalkOpts {
            explicit_targets: op.targets.clone(),
            walk_project_root_if_untargeted: op.targets.is_empty(),
            include_binary: false,
            measure_lines: true,
            ..FindWalkOpts::default()
        };
        let walk = walk_governed_with_opts(gov.state(), &opts).unwrap_or_default();
        format_find_pack(gov.state(), walk, &op)
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read_op(targets: &[&str]) -> ReadOp {
    ReadOp {
        targets: targets.iter().map(|s| (*s).to_string()).collect(),
        target_paths: Vec::new(),
        outline: false,
        outline_target: false,
        full: false,
        raw: false,
        ir: true,
        depth: None,
        symbol: None,
        search: None,
        context_lines: None,
        files_only: false,
        compact: true,
        include_types: true,
        include_deps: false,
        include_callers: false,
        max_tokens: None,
        json: false,
        stats: false,
    }
}

fn search_op(pattern: &str, targets: &[&str]) -> SearchOp {
    SearchOp {
        pattern: pattern.to_string(),
        targets: targets.iter().map(|s| (*s).to_string()).collect(),
        target_paths: Vec::new(),
        context_lines: None,
        line_numbers: false,
        symbol: None,
        files_with_matches: false,
        full: false,
        max_tokens: None,
        json: false,
        stats: false,
    }
}

fn parse_cap_ranges(footer: &str, rel_path: &str) -> Vec<(usize, usize, bool)> {
    let prefix = format!("{rel_path}:L");
    let mut out = Vec::new();
    let mut rest = footer;
    while let Some(pos) = rest.find(&prefix) {
        rest = &rest[pos + prefix.len()..];
        let s_str: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let after_s = &rest[s_str.len()..];
        if let Some(after_dash) = after_s.strip_prefix("-L") {
            let e_str: String = after_dash.chars().take_while(|c| c.is_ascii_digit()).collect();
            let tail = &after_dash[e_str.len()..];
            let is_outline = tail.starts_with(":outline");
            if let (Ok(s), Ok(e)) = (s_str.parse::<usize>(), e_str.parse::<usize>()) {
                out.push((s, e, is_outline));
            }
            rest = tail;
        }
    }
    out
}

// ───────── 1. Nearest-Existing-Ancestor `Did you mean:` & Security Negative Gates ─────────

#[test]
fn s34_01_nearest_ancestor_did_you_mean_and_security_gates() {
    let ws = TempWs::new("ancestor_suggest");
    let outside = TempWs::new("ancestor_outside_secret");
    outside.write("secret-listings.md", "# top secret\n");
    outside.write("en-US/secret.txt", "do not leak\n");

    ws.write("Cargo.toml", "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n");
    ws.write("README.md", "# Demo Repo\n");
    ws.write("src/main.rs", "fn main() {}\n");
    ws.write("crates/apb-l10n-media/src/lib.rs", "pub fn locale() -> &'static str { \"en\" }\n");
    ws.write("crates/apb-browser/src/lib.rs", "pub fn browse() {}\n");
    ws.write(
        "docs/play-store/store-listings-all-12-locales.md",
        "# Play Store Listings\n## en-US\nTitle: HeadItUp\n",
    );
    ws.write("docs/play-store/upload-pack/en-US/listing.txt", "HeadItUp listing\n");
    ws.write("docs/play-store/upload-pack/de-DE/listing.txt", "HeadItUp DE\n");
    ws.write("docs/play-store/upload-pack/fr-FR/listing.txt", "HeadItUp FR\n");
    ws.write("docs/play-store/upload-pack/ja-JP/listing.txt", "HeadItUp JA\n");
    ws.write("docs/play-store/screenshots/readme.txt", "Screenshots\n");
    ws.write("docs/play-store/ignored-listings.md", "ignored\n");
    ws.write("docs/play-store/ignored-pack/en-US/listing.txt", "ignored\n");
    ws.write(
        ".gitignore",
        "docs/play-store/ignored-listings.md\ndocs/play-store/ignored-pack/\n",
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(ws.0.join("docs/play-store"), ws.0.join("docs/link-store")).unwrap();
        symlink(&outside.0, ws.0.join("docs/escape-store")).unwrap();
        symlink(
            outside.0.join("secret-listings.md"),
            ws.0.join("docs/play-store/listings-symlink.md"),
        )
        .unwrap();
    }

    // 1. Exact #39 Problem #4 repro: 2-level missing `docs/play-store/listings/en-US/`
    let miss_read = ws.read(read_op(&["docs/play-store/listings/en-US/"]), OutputSurface::Mcp);
    assert_eq!(miss_read.exit_code, 1);
    assert!(
        miss_read.stderr_output.contains("File not found: docs/play-store/listings/en-US/"),
        "File not found prefix broken:\n{}",
        miss_read.stderr_output
    );
    assert!(
        miss_read.stderr_output.contains("Did you mean:")
            && miss_read.stderr_output.contains("docs/play-store/store-listings-all-12-locales.md"),
        "missing nearest-ancestor suggestion for docs/play-store/listings/en-US/:\n{}",
        miss_read.stderr_output
    );
    assert!(
        miss_read.stderr_output.contains("docs/play-store/upload-pack/en-US"),
        "expected depth-2 matching locale dir docs/play-store/upload-pack/en-US:\n{}",
        miss_read.stderr_output
    );
    for forbidden in [
        "screenshots", "ignored-listings", "ignored-pack", "listings-symlink",
        "secret-listings", "de-DE", "fr-FR", "ja-JP",
    ] {
        assert!(
            !miss_read.stderr_output.contains(forbidden),
            "forbidden entry '{forbidden}' leaked into Did you mean:\n{}",
            miss_read.stderr_output
        );
    }

    // 2. Same path without trailing slash & 3-level nested missing path
    let miss_no_slash = ws.read(read_op(&["docs/play-store/listings/en-US"]), OutputSurface::Cli);
    assert_eq!(miss_no_slash.exit_code, 1);
    assert!(
        miss_no_slash.stderr_output.contains("Did you mean:")
            && miss_no_slash.stderr_output.contains("docs/play-store/store-listings-all-12-locales.md"),
        "no-slash 2-level missing path lost Did you mean:\n{}",
        miss_no_slash.stderr_output
    );

    let miss_3level = ws.read(read_op(&["docs/play-store/listings/en-US/deep/"]), OutputSurface::Mcp);
    assert_eq!(miss_3level.exit_code, 1);
    assert!(
        miss_3level.stderr_output.contains("Did you mean:")
            && miss_3level.stderr_output.contains("docs/play-store/store-listings-all-12-locales.md"),
        "3-level missing path lost Did you mean:\n{}",
        miss_3level.stderr_output
    );

    // 3. `search` and `find` also surface nearest-ancestor suggestions
    let miss_search = ws.search(search_op("HeadItUp", &["docs/play-store/listings/en-US/"]), OutputSurface::Cli);
    assert_eq!(miss_search.exit_code, 1);
    assert!(
        miss_search.stderr_output.contains("Target path does not exist:")
            && miss_search.stderr_output.contains("Did you mean:")
            && miss_search.stderr_output.contains("docs/play-store/store-listings-all-12-locales.md"),
        "search missing nearest-ancestor suggestion:\n{}",
        miss_search.stderr_output
    );

    let miss_find = ws.find(&["docs/play-store/listings/en-US/"], OutputSurface::Cli);
    assert_eq!(miss_find.exit_code, 1);
    assert!(
        miss_find.stderr_output.contains("Did you mean:")
            && miss_find.stderr_output.contains("docs/play-store/store-listings-all-12-locales.md"),
        "find missing nearest-ancestor suggestion:\n{}",
        miss_find.stderr_output
    );

    // 4. Existing 1-level sibling suggestions stay intact
    let miss_1lvl = ws.read(read_op(&["crates/apb-l10n"]), OutputSurface::Mcp);
    assert_eq!(miss_1lvl.exit_code, 1);
    assert!(
        miss_1lvl.stderr_output.contains("File not found: crates/apb-l10n")
            && miss_1lvl.stderr_output.contains("Did you mean:")
            && miss_1lvl.stderr_output.contains("crates/apb-l10n-media"),
        "1-level sibling suggestion regressed:\n{}",
        miss_1lvl.stderr_output
    );

    // 5. Partial match isolation: `ko-KR` (absent locale) suggests only `listings`, NEVER unrelated locales
    let miss_ko = ws.read(read_op(&["docs/play-store/listings/ko-KR/"]), OutputSurface::Mcp);
    assert_eq!(miss_ko.exit_code, 1);
    assert!(
        miss_ko.stderr_output.contains("docs/play-store/store-listings-all-12-locales.md")
            && !miss_ko.stderr_output.contains("upload-pack/en-US")
            && !miss_ko.stderr_output.contains("upload-pack/de-DE"),
        "unrelated locale leaked for ko-KR query:\n{}",
        miss_ko.stderr_output
    );

    // 6. Adversarial negative gate: completely unrelated garbage paths emit NO `Did you mean:`
    for junk in [
        "foo/bar/zzz_nonexistent_xyz/",
        "docs/play-store/zzz_nonexistent/qqq_missing/",
        "crates/nonexistent_parent/child/",
    ] {
        let r = ws.read(read_op(&[junk]), OutputSurface::Mcp);
        assert_eq!(r.exit_code, 1);
        assert!(
            r.stderr_output.contains(&format!("File not found: {junk}")),
            "missing prefix for {junk}:\n{}",
            r.stderr_output
        );
        assert!(
            !r.stderr_output.contains("Did you mean:"),
            "unrelated garbage path '{junk}' leaked Did you mean noise:\n{}",
            r.stderr_output
        );
        let s = ws.search(search_op("HeadItUp", &[junk]), OutputSurface::Cli);
        assert_eq!(s.exit_code, 1);
        assert!(
            !s.stderr_output.contains("Did you mean:"),
            "search garbage path '{junk}' leaked Did you mean noise:\n{}",
            s.stderr_output
        );
    }

    // 7. Adversarial negative gate: symlink & outside-root traversal strictly blocked
    let out_name = outside.0.file_name().unwrap().to_str().unwrap();
    for esc in [
        format!("../{out_name}/listings/en-US/"),
        format!("docs/play-store/../../../{out_name}/listings/en-US/"),
    ] {
        for res in [
            ws.try_read(read_op(&[&esc]), OutputSurface::Mcp),
            ws.try_search(search_op("secret", &[&esc]), OutputSurface::Cli),
        ] {
            match res {
                Err(e) => assert!(!e.contains("secret-listings"), "outside leak in err: {e}"),
                Ok(pack) => {
                    assert_eq!(pack.exit_code, 1);
                    assert!(
                        !pack.stderr_output.contains("Did you mean:")
                            && !pack.stderr_output.contains("secret-listings"),
                        "outside escape '{esc}' leaked suggestions:\n{}",
                        pack.stderr_output
                    );
                }
            }
        }
    }

    #[cfg(unix)]
    {
        for sym_target in ["docs/link-store/listings/en-US/", "docs/escape-store/listings/en-US/"] {
            for res in [
                ws.try_read(read_op(&[sym_target]), OutputSurface::Mcp),
                ws.try_search(search_op("secret", &[sym_target]), OutputSurface::Cli),
            ] {
                match res {
                    Err(e) => assert!(!e.contains("secret-listings"), "symlink leak in err: {e}"),
                    Ok(pack) => {
                        assert_eq!(pack.exit_code, 1);
                        assert!(
                            !pack.stderr_output.contains("Did you mean:")
                                && !pack.stderr_output.contains("secret-listings"),
                            "symlink target '{sym_target}' bypassed symlink guard:\n{}",
                            pack.stderr_output
                        );
                    }
                }
            }
        }
    }
}

// ───────── 2. HTML `<style>` / `<script>` Explicit Line-Range Verbatim Preservation ─────────

fn build_deploy_checklist_html() -> String {
    let mut lines: Vec<String> = Vec::with_capacity(610);
    lines.push("<!DOCTYPE html>".into()); // L1
    lines.push("<html lang=\"en\">".into()); // L2
    lines.push("<head>".into()); // L3
    lines.push("  <meta charset=\"utf-8\">".into()); // L4
    lines.push("  <title>Deploy Checklist</title>".into()); // L5
    lines.push("  <style>".into()); // L6
    lines.push("    :root { --bg-obsidian: #020306; --accent-cyan: #00f0ff; }".into()); // L7
    lines.push("    body { margin: 0; font-family: system-ui, sans-serif; background: var(--bg-obsidian); }".into()); // L8
    lines.push("    /* Generated rule table for checklist cards */".into()); // L9
    // L10..=L560: 551 lines of real CSS rules inside <style>
    for ln in 10..=560 {
        lines.push(format!(
            "    .deploy-card-{ln:03} {{ padding: 12px 16px; border: 1px solid #1e293b; color: #e2e8f0; --step-idx: {ln}; }}"
        ));
    }
    lines.push("  </style>".into()); // L561
    lines.push("</head>".into()); // L562
    lines.push("<body>".into()); // L563
    lines.push("  <main id=\"checklist-root\">".into()); // L564
    lines.push("    <section id=\"preflight\">".into()); // L565
    lines.push("      <h1>Preflight Release Checklist</h1>".into()); // L566
    lines.push("      <p>Verify signing key, store listing metadata, and release notes.</p>".into()); // L567
    lines.push("    </section>".into()); // L568
    lines.push("    <section id=\"rollout\">".into()); // L569
    lines.push("      <h2>Production Rollout</h2>".into()); // L570
    lines.push("      <p>Promote artifact to 100% after staged crash-free gate.</p>".into()); // L571
    lines.push("    </section>".into()); // L572
    lines.push("  </main>".into()); // L573
    lines.push("  <script>".into()); // L574
    lines.push("    function validateDeployStep(stepId, envName) {".into()); // L575
    lines.push("      const badge = \"<div>inline-probe</div>\";".into()); // L576
    lines.push("      const status = stepId > 0 ? \"ready\" : \"pending\";".into()); // L577
    lines.push("      return `${envName}:${stepId}:${status}:${badge}`;".into()); // L578
    lines.push("    }".into()); // L579
    for idx in 1..=15 {
        lines.push(format!(
            "    console.log(validateDeployStep({idx}, \"prod-stage-{idx:02}\"));"
        ));
    }
    lines.push("  </script>".into()); // L595
    lines.push("</body>".into()); // L596
    lines.push("</html>".into()); // L597
    format!("{}\n", lines.join("\n"))
}

#[test]
fn s34_02_html_style_and_script_explicit_line_ranges_preserve_verbatim_lines() {
    let ws = TempWs::new("html_style_slice");
    let html = build_deploy_checklist_html();
    ws.write("DEPLOY_CHECKLIST.html", &html);
    ws.write(
        "small.html",
        "<!DOCTYPE html>\n<html>\n<body>\n  <section id=\"status\">\n    <h1>Release Status</h1>\n    <p>All green.</p>\n  </section>\n</body>\n</html>\n",
    );
    ws.write(
        "manifest.xml",
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<resources>\n  <string name=\"notes\">\n    line_a_payload\n    line_b_payload\n    line_c_payload\n  </string>\n</resources>\n",
    );

    // 1. Mid-<style> CSS slice (L251-L320): MUST return real CSS lines, NEVER `pub component Page:\n  pass`
    for surface in [OutputSurface::Cli, OutputSurface::Mcp] {
        let pack = ws.read(read_op(&["DEPLOY_CHECKLIST.html:L251-L320"]), surface);
        assert_eq!(pack.exit_code, 0, "stderr={}", pack.stderr_output);
        assert!(
            !pack.emitted_output.contains("pub component Page:")
                && !pack.emitted_output.contains("\n  pass"),
            "HTML <style> slice collapsed to empty Page stub ({surface:?}):\n{}",
            pack.emitted_output
        );
        assert!(
            !pack.emitted_output.contains("[ir:read-only]"),
            "HTML explicit :L slice must deliver verbatim native lines ({surface:?}):\n{}",
            pack.emitted_output
        );
        for marker in [".deploy-card-251", ".deploy-card-285", ".deploy-card-320"] {
            assert!(
                pack.emitted_output.contains(marker),
                "HTML <style> slice missing verbatim CSS line {marker} ({surface:?}):\n{}",
                pack.emitted_output
            );
        }
    }

    // 2. Exact #39 300-line repro (`DEPLOY_CHECKLIST.html:L251-L550`)
    let mcp_300 = ws.read(read_op(&["DEPLOY_CHECKLIST.html:L251-L550"]), OutputSurface::Mcp);
    assert_eq!(mcp_300.exit_code, 0);
    assert!(
        mcp_300.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET,
        "MCP 300L slice spilled: {}B",
        mcp_300.emitted_output.len()
    );
    assert!(
        mcp_300.emitted_output.len() > 2_000
            && !mcp_300.emitted_output.contains("pub component Page:")
            && mcp_300.emitted_output.contains(".deploy-card-251"),
        "MCP 300L <style> slice collapsed instead of emitting real CSS lines ({}B):\n{}",
        mcp_300.emitted_output.len(),
        mcp_300.emitted_output
    );
    let html_footer = mcp_300
        .emitted_output
        .lines()
        .rev()
        .find(|l| l.starts_with("// ... [capped at inline limit"))
        .unwrap_or_else(|| panic!("expected cap footer on 300L <style> slice:\n{}", mcp_300.emitted_output));
    let html_ranges = parse_cap_ranges(html_footer, "DEPLOY_CHECKLIST.html");
    assert!(html_ranges.len() >= 2, "expected parallel continuation chunks on 300L CSS slice: {html_footer}");
    for &(s, e, is_ol) in &html_ranges {
        assert!(!is_ol && s > 251 && e <= 550, "bad HTML CSS continuation range L{s}-L{e}");
        let sel = format!("DEPLOY_CHECKLIST.html:L{s}-L{e}");
        let cont = ws.read(read_op(&[&sel]), OutputSurface::Mcp);
        assert_eq!(cont.exit_code, 0);
        assert!(
            cont.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET
                && !cont.emitted_output.contains("capped at inline limit")
                && !cont.emitted_output.contains("pub component Page:")
                && cont.emitted_output.contains(&format!(".deploy-card-{s:03}")),
            "HTML CSS continuation {sel} failed:\n{}",
            cont.emitted_output
        );
    }

    // Regex selector inside <style> and tagless HTML fragment full read never collapse to `pass`
    let rx_css = ws.read(read_op(&["DEPLOY_CHECKLIST.html:/deploy-card-255/"]), OutputSurface::Mcp);
    assert_eq!(rx_css.exit_code, 0);
    assert!(
        rx_css.emitted_output.contains(".deploy-card-255")
            && !rx_css.emitted_output.contains("pub component Page:"),
        "HTML regex slice inside <style> collapsed:\n{}",
        rx_css.emitted_output
    );
    ws.write("fragment_only.html", ".btn-primary { color: #00f0ff; padding: 8px 16px; }\n");
    let frag = ws.read(read_op(&["fragment_only.html"]), OutputSurface::Mcp);
    assert_eq!(frag.exit_code, 0);
    assert!(
        frag.emitted_output.contains(".btn-primary") && !frag.emitted_output.contains("\n  pass"),
        "tagless HTML fragment collapsed to empty Page stub:\n{}",
        frag.emitted_output
    );

    let mut full_300_op = read_op(&["DEPLOY_CHECKLIST.html:L251-L550"]);
    full_300_op.full = true;
    let cli_full_300 = ws.read(full_300_op, OutputSurface::Cli);
    assert_eq!(cli_full_300.exit_code, 0);
    assert!(
        cli_full_300.emitted_output.contains(".deploy-card-251")
            && cli_full_300.emitted_output.contains(".deploy-card-400")
            && cli_full_300.emitted_output.contains(".deploy-card-550")
            && !cli_full_300.emitted_output.contains("pub component Page:"),
        "CLI --full L251-L550 lost CSS lines:\n{}",
        &cli_full_300.emitted_output[..cli_full_300.emitted_output.len().min(600)]
    );

    // 3. Straddling slice (CSS tail + </style></head><body><section id="preflight">)
    let straddle = ws.read(read_op(&["DEPLOY_CHECKLIST.html:L545-L570"]), OutputSurface::Mcp);
    assert_eq!(straddle.exit_code, 0);
    for marker in [".deploy-card-545", ".deploy-card-560", "</style>", "<section id=\"preflight\">"] {
        assert!(
            straddle.emitted_output.contains(marker),
            "straddling HTML slice dropped {marker}:\n{}",
            straddle.emitted_output
        );
    }

    // 4. Top-of-file slice (L1-L20): MUST NOT leak whole-file Page component past L20!
    let top = ws.read(read_op(&["DEPLOY_CHECKLIST.html:L1-L20"]), OutputSurface::Mcp);
    assert_eq!(top.exit_code, 0);
    assert!(
        top.emitted_output.contains("<!DOCTYPE html>")
            && top.emitted_output.contains(".deploy-card-015")
            && !top.emitted_output.contains("preflight")
            && !top.emitted_output.contains("pub component Page:"),
        "top HTML slice leaked or collapsed:\n{}",
        top.emitted_output
    );

    // 5. Mid-<script> slice containing an HTML tag inside a JS string literal
    let script_slice = ws.read(read_op(&["DEPLOY_CHECKLIST.html:L575-L590"]), OutputSurface::Mcp);
    assert_eq!(script_slice.exit_code, 0);
    assert!(
        script_slice.emitted_output.contains("function validateDeployStep")
            && script_slice.emitted_output.contains("inline-probe")
            && script_slice.emitted_output.contains("prod-stage-05")
            && !script_slice.emitted_output.contains("pub component Page:"),
        "HTML <script> slice lost JS lines:\n{}",
        script_slice.emitted_output
    );

    // 6. XML text-body slice defense-in-depth
    let xml_slice = ws.read(read_op(&["manifest.xml:L4-L6"]), OutputSurface::Mcp);
    assert_eq!(xml_slice.exit_code, 0);
    assert!(
        xml_slice.emitted_output.contains("line_a_payload")
            && xml_slice.emitted_output.contains("line_b_payload")
            && xml_slice.emitted_output.contains("line_c_payload"),
        "XML text slice dropped lines:\n{}",
        xml_slice.emitted_output
    );

    // 7. Negative gates: normal non-sliced HTML read & `:outline` still work cleanly!
    let small_full = ws.read(read_op(&["small.html"]), OutputSurface::Mcp);
    assert_eq!(small_full.exit_code, 0, "stderr={}", small_full.stderr_output);
    assert!(
        small_full.emitted_output.contains("Release Status")
            && small_full.emitted_output.contains("All green.")
            && !small_full.emitted_output.contains("\n  pass"),
        "normal small.html read regressed:\n{}",
        small_full.emitted_output
    );

    let html_outline = ws.read(read_op(&["DEPLOY_CHECKLIST.html:outline"]), OutputSurface::Mcp);
    assert_eq!(html_outline.exit_code, 0, "stderr={}", html_outline.stderr_output);
    assert!(
        html_outline.emitted_output.contains("section#preflight")
            && html_outline.emitted_output.contains("section#rollout"),
        "DEPLOY_CHECKLIST.html:outline regressed:\n{}",
        html_outline.emitted_output
    );

    let html_auto = ws.read(read_op(&["DEPLOY_CHECKLIST.html"]), OutputSurface::Mcp);
    assert_eq!(html_auto.exit_code, 0, "stderr={}", html_auto.stderr_output);
    assert!(
        html_auto.emitted_output.contains("Auto-outlined DEPLOY_CHECKLIST.html")
            && html_auto.emitted_output.contains("section#preflight"),
        "DEPLOY_CHECKLIST.html >300L auto-outline regressed:\n{}",
        html_auto.emitted_output
    );
}

// ───────── 3. Explicit Same-Turn Parallel Continuation Cue on Inline-Cap Footers ─────────

#[test]
fn s34_03_parallel_cap_footer_explicit_same_turn_cue_and_compat() {
    let ws = TempWs::new("parallel_same_turn");

    let make_dense = |lines: usize, prefix: &str| {
        let mut out = format!("# {prefix} Dense Specification\n");
        for i in 2..=lines {
            out.push_str(&format!(
                "SPEC-{prefix}-{i:03} | Section invariant {i}: verifies deterministic state transitions, \
                 atomic write ordering, checksum validation, replay horizon boundaries, backpressure limits, \
                 and multi-shard reconciliation digests without losing audit traceability across rolling upgrades \
                 under realistic production contention level {i:03} and telemetry verification checks.\n"
            ));
        }
        out
    };
    ws.write("docs/SPEC_DENSE.md", &make_dense(95, "D32"));
    ws.write("docs/SPEC_TWO.md", &make_dense(36, "D12"));

    let mut big_rs = String::new();
    for i in 1..=260 {
        big_rs.push_str(&format!(
            "pub fn orchestrate_stage_{i:03}(root: &str, id: u64) -> usize {{\n\
             \x20   let x = root.len() + (id as usize) + {i};\n\
             \x20   let a = x.wrapping_mul(31);\n\
             \x20   let b = a ^ 0x55aa;\n\
             \x20   let c = b + {i};\n\
             \x20   let d = c + 7;\n\
             \x20   let e = d + 11;\n\
             \x20   let f = e + 13;\n\
             \x20   let g = f + 17;\n\
             \x20   let h = g + 19;\n\
             \x20   let k = h + 23;\n\
             \x20   let m = k + 29;\n\
             \x20   let n = m + 31;\n\
             \x20   n\n\
             }}\n\n"
        ));
    }
    ws.write("src/orchestrator.rs", &big_rs);

    // 1. Multi-chunk dense markdown cap footer explicitly cues SAME turn + keeps `next:` & ` | parallel:` compat
    let dense = ws.read(read_op(&["docs/SPEC_DENSE.md"]), OutputSurface::Mcp);
    assert_eq!(dense.exit_code, 0);
    assert!(dense.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET, "len={}", dense.emitted_output.len());
    let footer = dense
        .emitted_output
        .lines()
        .rev()
        .find(|l| l.starts_with("// ... [capped at inline limit"))
        .unwrap_or_else(|| panic!("missing cap footer:\n{}", dense.emitted_output));
    assert!(
        footer.contains("SAME turn"),
        "multi-chunk cap footer missing explicit same-turn cue:\n{footer}"
    );
    assert!(
        footer.contains("next: docs/SPEC_DENSE.md:L")
            && footer.contains(" | parallel: docs/SPEC_DENSE.md:L"),
        "cap footer broke backward-compatible `next:` / ` | parallel:` substrings:\n{footer}"
    );
    assert!(!footer.contains("--full"), "MCP footer leaked --full:\n{footer}");

    let ranges = parse_cap_ranges(footer, "docs/SPEC_DENSE.md");
    assert!(ranges.len() >= 2 && ranges.len() <= 4, "ranges={ranges:?}\n{footer}");
    for &(s, e, is_ol) in &ranges {
        assert!(!is_ol);
        let sel = format!("docs/SPEC_DENSE.md:L{s}-L{e}");
        let chunk = ws.read(read_op(&[&sel]), OutputSurface::Mcp);
        assert_eq!(chunk.exit_code, 0);
        assert!(
            chunk.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET
                && !chunk.emitted_output.contains("capped at inline limit"),
            "continuation chunk {sel} spilled or cascaded ({}B)",
            chunk.emitted_output.len()
        );
    }

    // 2. Multi-chunk `:outline` cap footer also cues SAME turn + keeps `:outline` suffix
    let ol = ws.read(read_op(&["src/orchestrator.rs:outline"]), OutputSurface::Mcp);
    assert_eq!(ol.exit_code, 0);
    assert!(ol.emitted_output.len() <= DEFAULT_MCP_MULTI_BYTE_BUDGET);
    let ol_footer = ol
        .emitted_output
        .lines()
        .rev()
        .find(|l| l.starts_with("// ... [capped at inline limit"))
        .unwrap_or_else(|| panic!("missing outline cap footer:\n{}", ol.emitted_output));
    assert!(
        ol_footer.contains("SAME turn")
            && ol_footer.contains("next: src/orchestrator.rs:L")
            && ol_footer.contains(" | parallel: src/orchestrator.rs:L"),
        "outline cap footer missing same-turn cue or compat substrings:\n{ol_footer}"
    );
    let ol_ranges = parse_cap_ranges(ol_footer, "src/orchestrator.rs");
    assert!(ol_ranges.len() >= 2 && ol_ranges.iter().all(|r| r.2), "ol_ranges={ol_ranges:?}\n{ol_footer}");

    // 3. Adversarial negative gate: 1-remaining-chunk doc omits BOTH `| parallel:` and `SAME turn`!
    let two = ws.read(read_op(&["docs/SPEC_TWO.md"]), OutputSurface::Mcp);
    assert_eq!(two.exit_code, 0);
    let two_footer = two
        .emitted_output
        .lines()
        .rev()
        .find(|l| l.starts_with("// ... [capped at inline limit"))
        .unwrap_or_else(|| panic!("missing 2-chunk footer:\n{}", two.emitted_output));
    assert!(two_footer.contains("next: docs/SPEC_TWO.md:L"), "two_footer={two_footer}");
    assert!(
        !two_footer.contains("| parallel:") && !two_footer.contains("SAME turn"),
        "1-remaining-chunk footer must NOT emit parallel or SAME turn cue:\n{two_footer}"
    );
}
