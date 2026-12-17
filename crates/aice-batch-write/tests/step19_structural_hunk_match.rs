use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_batch_write::execute_batch_write;
use aice_batch_write::hunk::extract_hunk_blocks;
use aice_batch_write::hunk_match::{EnclosingContext, apply_hunk_blocks};
use aice_governance::{OutputSurface, PipelineRequest, WriteOp, authorize};
use aice_lang_registry::LanguageId;

fn splice_hunk(src: &str, hunk: &str, path: &str, lang: LanguageId) -> Result<String, String> {
    let blocks = extract_hunk_blocks(hunk)?;
    let ctx = EnclosingContext::full_file(Some(src));
    apply_hunk_blocks(src, &blocks, Path::new(path), lang, "\n", 1, &ctx)
}

#[test]
fn tier8_handles_doc_comments_and_preserves_unsearched_leading_docs() {
    let src = "\
pub struct LedgerStore {
    items: Vec<i64>,
}

impl LedgerStore {
    /// Returns posted entries up to the cutoff timestamp (`Debit - Credit`).
    /// Keeps original ordering from storage.
    pub fn list_entries(&self, cutoff: i64) -> Vec<i64> {
        self.items.iter().copied().filter(|&x| x <= cutoff).collect()
    }

    /// Computes balance across matching entries.
    pub fn balance(&self) -> i64 {
        self.items.iter().sum()
    }
}
";
    // Case A: search starts with approximate /// doc comment -> absorbs contiguous disk /// block (no duplicates).
    let with_doc_hunk = "\
<<<
    /// Lists entries up to the inclusive posted_at cutoff.
    pub fn list_entries(&self, cutoff: i64) -> Vec<i64> {
        self.items.iter().copied().filter(|&x| x <= cutoff).collect()
    }
===
    /// Lists entries strictly up to the inclusive cutoff timestamp.
    pub fn list_entries(&self, cutoff: i64) -> Vec<i64> {
        self.items.iter().copied().filter(|&x| x <= cutoff && x >= 0).collect()
    }
>>>";
    let out = splice_hunk(src, with_doc_hunk, "src/store.rs", LanguageId::Rust)
        .expect("approximate leading /// doc comment should match structurally");
    assert!(out.contains("/// Lists entries strictly up to the inclusive cutoff timestamp."));
    assert!(!out.contains("Debit - Credit"), "must absorb old /// block without leaving stale duplicates:\n{out}");
    assert!(!out.contains("Keeps original ordering"), "must absorb full contiguous /// block:\n{out}");
    assert!(out.contains("/// Computes balance across matching entries."));

    // Case B: search does NOT start with a comment -> MUST preserve disk's leading /// doc comment untouched.
    let no_doc_hunk = "\
<<<
    pub fn balance(&self) -> i64 {
        self.items.iter().sum()
    }
===
    pub fn balance(&self) -> i64 {
        self.items.iter().copied().fold(0, |a, b| a + b)
    }
>>>";
    let out2 = splice_hunk(&out, no_doc_hunk, "src/store.rs", LanguageId::Rust)
        .expect("code-only hunk should match without touching leading doc");
    assert!(
        out2.contains("/// Computes balance across matching entries.\n    pub fn balance(&self) -> i64 {"),
        "must preserve leading /// doc comment when search does not start with comment:\n{out2}"
    );
}

#[test]
fn tier8_handles_js_inline_comment_rust_multiline_closure_python_parens_wrap_and_php_trailing_comma() {
    // 1. JS inline comment drift inside block
    let js_src = "\
export function release(state, isError) {
  state.active -= 1;
  if (isError) {
    // Error release tracking incomplete in baseline.
  }
  return state.active;
}
";
    let js_hunk = "\
<<<
  if (isError) {
    // No-op in baseline; error releases are tracked in totalErrorReleases.
  }
===
  if (isError) {
    state.totalErrorReleases += 1;
  }
>>>";
    let js_out = splice_hunk(js_src, js_hunk, "src/backpressure.js", LanguageId::JavaScript)
        .expect("JS inline comment drift should match via Tier 8");
    assert!(js_out.contains("state.totalErrorReleases += 1;"));
    assert!(!js_out.contains("incomplete in baseline"));

    // 2. Rust multi-line closure with inline comment + { expr } collapsed to 1-line expr
    let rs_src = "\
use std::cmp::Reverse;

pub fn pick(items: &[(u32, u32, usize)]) -> Option<(u32, u32, usize)> {
    items
        .iter()
        .copied()
        .min_by_key(|e| {
            // higher priority first, then lowest seq
            (Reverse(e.0), Reverse(e.1), e.2)
        })
}
";
    let rs_hunk = "\
<<<
        .min_by_key(|e| (Reverse(e.0), Reverse(e.1), e.2))
===
        .min_by_key(|e| (Reverse(e.0), e.1, e.2))
>>>";
    let rs_out = splice_hunk(rs_src, rs_hunk, "src/scheduler.rs", LanguageId::Rust)
        .expect("Rust multi-line closure with comment + braces should match collapsed 1-line search");
    assert!(rs_out.contains(".min_by_key(|e| (Reverse(e.0), e.1, e.2))"));
    assert!(!rs_out.contains("higher priority first"));

    // 3. Python redundant parens stripped (Stage 8b) + 3-line wrapped call collapsed to 1 line (Stage 8a)
    let py_src = "\
class ProbeError(Exception):
    pass

def compute_fee(amount_minor, bps, max_bytes, used_bytes, required_bytes, label, ok):
    while (used_bytes + required_bytes) > max_bytes:
        used_bytes -= 1
    var_fee = (amount_minor * bps) // 10_000
    if not ok:
        raise ProbeError(
            \"ERR_BAD_PDF\", f\"{label}: invalid header\"
        )
    return var_fee
";
    let py_hunk = "\
<<<
    while used_bytes + required_bytes > max_bytes:
        used_bytes -= 1
    var_fee = amount_minor * bps // 10_000
    if not ok:
        raise ProbeError(\"ERR_BAD_PDF\", f\"{label}: invalid header\")
===
    while (used_bytes + required_bytes) > max_bytes:
        used_bytes -= 2
    var_fee = (amount_minor * bps + 5_000) // 10_000
    if not ok:
        raise ProbeError(\"ERR_BAD_PDF\", f\"{label}: malformed pdf\")
>>>";
    let py_out = splice_hunk(py_src, py_hunk, "src/pricing.py", LanguageId::Python)
        .expect("Python paren-stripped + 3-line wrapped call should match via Tier 8");
    assert!(py_out.contains("used_bytes -= 2"));
    assert!(py_out.contains("(amount_minor * bps + 5_000) // 10_000"));
    assert!(py_out.contains("malformed pdf"));

    // 4. PHP trailing comma stripped by IR
    let php_src = "\
<?php
function formatOrder(string $code, string $reverseCharge): string {
    return sprintf(
        '%s (%s)',
        $code,
        $reverseCharge,
    );
}
";
    let php_hunk = "\
<<<
    return sprintf('%s (%s)', $code, $reverseCharge);
===
    return sprintf('%s [%s]', $code, $reverseCharge);
>>>";
    let php_out = splice_hunk(php_src, php_hunk, "src/OrderController.php", LanguageId::Php)
        .expect("PHP trailing comma + multiline sprintf should match via Tier 8");
    assert!(php_out.contains("return sprintf('%s [%s]', $code, $reverseCharge);"));
}

#[test]
fn tier8_adversarial_negative_gates_fail_closed() {
    // 1. Duplicate structural spans MUST fail closed (never guess)
    let dup_py = "\
def calc_a(amount, bps):
    fee = (amount * bps) // 10_000
    return fee

def calc_b(amount, bps):
    fee = (amount * bps) // 10_000
    return fee
";
    let dup_hunk = "\
<<<
    fee = amount * bps // 10_000
===
    fee = (amount * bps) // 100
>>>";
    let dup_err = splice_hunk(dup_py, dup_hunk, "src/dup.py", LanguageId::Python)
        .expect_err("duplicate structural matches must fail closed");
    assert!(
        dup_err.contains("Ambiguous hunk matched 2 locations"),
        "expected ambiguity rejection, got: {dup_err}"
    );

    // 2. Wrong operator or identifier MUST fail closed
    let op_py = "\
def compute(amount_minor, bps):
    var_fee = (amount_minor * bps) // 10_000
    return var_fee
";
    let wrong_op = "\
<<<
    var_fee = amount_minor + bps // 10_000
===
    var_fee = 0
>>>";
    assert!(
        splice_hunk(op_py, wrong_op, "src/op.py", LanguageId::Python).is_err(),
        "wrong operator (+ vs *) must never match"
    );
    let wrong_ident = "\
<<<
    var_fee = amount_major * bps // 10_000
===
    var_fee = 0
>>>";
    assert!(
        splice_hunk(op_py, wrong_ident, "src/op.py", LanguageId::Python).is_err(),
        "wrong identifier (amount_major vs amount_minor) must never match"
    );

    // 3. String literal contents (URLs with //, #tags, commas, parens) MUST be preserved verbatim
    let str_py = "\
def urls():
    endpoint = \"https://api.example.com/v1#tag,(x,)\"
    return endpoint
";
    let corrupted_url = "\
<<<
    endpoint = \"https:\"
===
    endpoint = \"https://other.example.com\"
>>>";
    assert!(
        splice_hunk(str_py, corrupted_url, "src/urls.py", LanguageId::Python).is_err(),
        "string literal containing // and # must never be truncated as a comment"
    );
    let altered_inner = "\
<<<
    endpoint = \"https://api.example.com/v1#tag,x\"
===
    endpoint = \"https://other.example.com\"
>>>";
    assert!(
        splice_hunk(str_py, altered_inner, "src/urls.py", LanguageId::Python).is_err(),
        "parens/commas inside string literals must never be stripped"
    );

    // 4. Broken syntax replacement MUST be rejected by SyntaxFirewall
    let broken_rs = "\
pub fn pick(items: &[(u32, u32)]) -> Option<(u32, u32)> {
    items
        .iter()
        .copied()
        .min_by_key(|e| {
            // note
            (e.0, e.1)
        })
}
";
    let broken_hunk = "\
<<<
        .min_by_key(|e| (e.0, e.1))
===
        .min_by_key(|e| (e.0, e.1
>>>";
    let fw_err = splice_hunk(broken_rs, broken_hunk, "src/broken.rs", LanguageId::Rust)
        .expect_err("broken syntax replacement on Tier 8 match must be rejected by SyntaxFirewall");
    assert!(
        fw_err.contains("SyntaxFirewall"),
        "expected explicit SyntaxFirewall rejection, got: {fw_err}"
    );

    // 5. Non-triviality floor: tiny search (<12 structural chars or <2 ident/lit tokens) refused
    let tiny_js = "\
function f(x) {
  if (x) {
    // comment
  }
}
";
    let tiny_hunk = "\
<<<
  if (x) {
    // different
  }
===
  if (x) { return 1; }
>>>";
    assert!(
        splice_hunk(tiny_js, tiny_hunk, "src/tiny.js", LanguageId::JavaScript).is_err(),
        "tiny <12-char search block must be refused by Tier 8 non-triviality floor"
    );

    // 6. Rust lifetimes ('a) must not swallow trailing // comments; raw strings r#"..."# must stay verbatim
    let lt_rs = "\
pub fn borrow_url<'a>(input: &'a str) -> &'a str { // keep lifetime
    let _url = r#\"https://example.com//path\"#;
    input
}
";
    let lt_hunk = "\
<<<
pub fn borrow_url<'a>(input: &'a str) -> &'a str {
    let _url = r#\"https://example.com//path\"#;
    input
}
===
pub fn borrow_url<'a>(input: &'a str) -> &'a str {
    let _url = r#\"https://example.com//v2\"#;
    input.trim()
}
>>>";
    let lt_out = splice_hunk(lt_rs, lt_hunk, "src/lt.rs", LanguageId::Rust)
        .expect("Rust lifetime line with trailing // comment + raw string should match");
    assert!(lt_out.contains("input.trim()"));

    let bad_raw = "\
<<<
pub fn borrow_url<'a>(input: &'a str) -> &'a str {
    let _url = r#\"https:\"
    input
}
===
pub fn borrow_url<'a>(input: &'a str) -> &'a str { input }
>>>";
    assert!(
        splice_hunk(lt_rs, bad_raw, "src/lt.rs", LanguageId::Rust).is_err(),
        "raw string literal containing // must never be truncated as a comment"
    );
}

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_ws(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "aice_step19_struct_{tag}_{}_{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("src")).unwrap();
    root
}

fn write_op_code(path: &str, code: &str) -> WriteOp {
    WriteOp {
        path: Some(PathBuf::from(path)),
        symbol: None,
        code: Some(code.into()),
        from_file: None,
        from_stdin: false,
        delete: None,
        insert_after: None,
        insert_before: None,
        edits: None,
        batch: None,
        create: false,
        overwrite: false,
        force: false,
        dry_run: false,
        diff: false,
        json: false,
        preserve_docs: true,
        target_paths: vec![],
    }
}

#[test]
fn tier8_end_to_end_execute_batch_write_commits_valid_and_preserves_disk_on_firewall_failure() {
    let root = temp_ws("e2e");
    let orig = "\
def calc_total(amount_minor, bps):
    # baseline calculation
    fee = (amount_minor * bps) // 10_000
    return amount_minor + fee
";
    fs::write(root.join("src/billing.py"), orig).unwrap();

    // 1. Broken syntax replacement on Tier 8 match -> exit_code 2, disk untouched
    let bad_hunk = "\
<<<
    fee = amount_minor * bps // 10_000
===
    fee = (amount_minor * bps // 10_000
>>>";
    let bad_gov = authorize(PipelineRequest::new(
        write_op_code("src/billing.py", bad_hunk),
        root.clone(),
        OutputSurface::Cli,
    ))
    .unwrap();
    let bad_rep = execute_batch_write(bad_gov.state(), bad_gov.op()).unwrap();
    assert_eq!(bad_rep.exit_code, 2, "broken Tier 8 splice must exit 2: {}", bad_rep.emitted_output);
    assert!(bad_rep.emitted_output.contains("SyntaxFirewall"), "got: {}", bad_rep.emitted_output);
    assert_eq!(fs::read_to_string(root.join("src/billing.py")).unwrap(), orig);

    // 2. Valid replacement on Tier 8 match -> exit_code 0, disk updated cleanly
    let ok_hunk = "\
<<<
    fee = amount_minor * bps // 10_000
===
    fee = (amount_minor * bps + 5_000) // 10_000
>>>";
    let ok_gov = authorize(PipelineRequest::new(
        write_op_code("src/billing.py", ok_hunk),
        root.clone(),
        OutputSurface::Cli,
    ))
    .unwrap();
    let ok_rep = execute_batch_write(ok_gov.state(), ok_gov.op()).unwrap();
    assert_eq!(ok_rep.exit_code, 0, "valid Tier 8 splice must exit 0: {}", ok_rep.emitted_output);
    let updated = fs::read_to_string(root.join("src/billing.py")).unwrap();
    assert!(updated.contains("# baseline calculation"), "unrelated leading comment must remain untouched:\n{updated}");
    assert!(updated.contains("fee = (amount_minor * bps + 5_000) // 10_000"));

    let _ = fs::remove_dir_all(&root);
}
