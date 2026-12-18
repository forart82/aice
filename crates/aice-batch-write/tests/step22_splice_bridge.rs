//! Step 22_03 (Tier-9 asymmetric RAM-only IR-assisted `<<< old >>>` matching) and
//! Step 22_04 (`:delete` / `:eof` / `:overwrite` / `:create` symbol-name collisions).
//! Real files, real tree-sitter parsers, real `DefaultAiceTranspiler`, real `SyntaxFirewall`.
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_batch_write::{BatchWriteReport, execute_batch_write};
use aice_governance::{OutputSurface, PipelineRequest, WriteOp, authorize};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct Ws(PathBuf);

impl Ws {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aice_s22_bridge_{tag}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self(dir)
    }
    fn write(&self, rel: &str, content: &str) {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }
    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.0.join(rel)).unwrap()
    }
    fn run(&self, op: WriteOp) -> BatchWriteReport {
        let gov = authorize(PipelineRequest::new(op.clone(), self.0.clone(), OutputSurface::Cli)).expect("authorize");
        execute_batch_write(gov.state(), &op).expect("execute_batch_write")
    }
    fn stream(&self, s: &str) -> BatchWriteReport {
        self.run(WriteOp { code: Some(s.to_string()), ..base_op() })
    }
    fn single(&self, rel: &str, sym: &str, code: &str) -> BatchWriteReport {
        let p = PathBuf::from(rel);
        self.run(WriteOp {
            path: Some(p.clone()),
            symbol: Some(sym.into()),
            code: Some(code.into()),
            target_paths: vec![p],
            ..base_op()
        })
    }
    fn has_aice_files(&self) -> bool {
        fs::read_dir(&self.0).unwrap().flatten().any(|e| e.path().extension().is_some_and(|x| x == "aice"))
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn base_op() -> WriteOp {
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

// HO16 pattern (`benchmarks/cases/HO16_*` src/store.cpp `for (const auto& rule : rules_)`).
const STORE_CPP: &str = "#include <memory>
#include <string>
#include <vector>

namespace tsdb {

std::vector<AlertEvent> TimeSeriesStore::evaluate_alerts(TimestampMs now_ms) const {
    std::vector<AlertEvent> triggered;
    for (const auto& rule : rules_) {
        const TimestampMs start_ms = now_ms - rule->window_ms();
        const auto window_samples = query_range(rule->target_series(), start_ms, now_ms);
        auto event = rule->evaluate(window_samples, now_ms);
        if (event.has_value()) {
            triggered.push_back(std::move(*event));
        }
    }
    return triggered;
}

std::vector<std::string> TimeSeriesStore::series_names() const {
    std::vector<std::string> names;
    names.reserve(series_.size());
    for (const auto& kv : series_) {
        names.push_back(kv.first);
    }
    return names;
}

}  // namespace tsdb
";

// HO19 pattern (`benchmarks/cases/HO19_*` shard.py `def evict_to_fit(` multi-line signature).
const SHARD_PY: &str = "class Shard:
    def __init__(self, shard_id, max_bytes):
        self.shard_id = shard_id
        self.max_bytes = max_bytes
        self._entries = {}
        self._used_bytes = 0

    def evict_to_fit(
        self,
        required_bytes: int,
        incoming_key: str | None = None,
    ) -> int:
        \"\"\"Evict least-recently-used entries until `required_bytes` fit in budget.\"\"\"
        freed = 0
        while (self._used_bytes + required_bytes) > self.max_bytes:
            candidate_key = next(iter(self._entries), None)
            if candidate_key is None:
                raise RuntimeError(f\"Shard {self.shard_id} cannot fit {required_bytes} bytes\")
            removed = self._entries.pop(candidate_key)
            self._used_bytes -= removed
            freed += removed
        return freed
";

// HO20 pattern (`benchmarks/cases/HO20_*` JS streaming query engine window operator).
const WINDOW_JS: &str = "'use strict';

class TumblingWindow {
  constructor(sizeMs) {
    this.sizeMs = sizeMs;
    this.buckets = new Map();
  }

  bucketFor(ts) {
    const start = Math.floor(ts / this.sizeMs) * this.sizeMs;
    return start;
  }

  flush(nowMs) {
    const out = [];
    for (const [start, rows] of this.buckets) {
      if (start + this.sizeMs <= nowMs) {
        out.push({ start, count: rows.length });
        this.buckets.delete(start);
      }
    }
    return out;
  }
}

module.exports = { TumblingWindow };
";

const TOTAL_GO: &str = "package agg\n\nfunc Total(xs []int) int {\n\tacc := 0\n\tfor _, x := range xs {\n\t\tacc += x\n\t}\n\treturn acc\n}\n";

fn assert_ok(rep: &BatchWriteReport) {
    assert_eq!(rep.exit_code, 0, "expected exit 0, out={}", rep.emitted_output);
}

fn assert_rejected(rep: &BatchWriteReport, needle: &str) {
    assert_eq!(rep.exit_code, 2, "expected exit 2, out={}", rep.emitted_output);
    assert!(rep.emitted_output.contains(needle), "missing '{needle}' in: {}", rep.emitted_output);
}

// ───────────────────────────── 22_03 Tier-9 ─────────────────────────────

#[test]
fn ho16_cpp_const_auto_ref_ir_search_resolves_native_span() {
    let ws = Ws::new("ho16");
    ws.write("src/store.cpp", STORE_CPP);
    // `<<< old` copied from the Step 22_02 edit-transparent IR projection (preserves `const auto&` / `const`, no braces, `?.` for `->`).
    let rep = ws.stream(concat!(
        "=== src/store.cpp ===\n<<<\n",
        "  for rule:\"const auto&\" in rules_:\n",
        "    start_ms:\"const TimestampMs\" := now_ms - rule?.window_ms()\n",
        "===\n",
        "    for (const auto& rule : rules_) {\n",
        "        if (!rule) { continue; }\n",
        "        const TimestampMs start_ms = now_ms - rule->window_ms();\n",
        ">>>\n",
    ));
    assert_ok(&rep);
    let want = STORE_CPP.replace(
        "    for (const auto& rule : rules_) {\n        const TimestampMs",
        "    for (const auto& rule : rules_) {\n        if (!rule) { continue; }\n        const TimestampMs",
    );
    assert_eq!(ws.read("src/store.cpp"), want, "only the 2 native lines may change");
    assert!(!ws.has_aice_files(), "Tier-9 must stay RAM-only (no .aice on disk)");
}

#[test]
fn ho16_cpp_whole_loop_ir_search_includes_native_closing_braces() {
    let ws = Ws::new("ho16b");
    ws.write("src/store.cpp", STORE_CPP);
    let rep = ws.stream(concat!(
        "=== src/store.cpp ===\n<<<\n",
        "  for kv:\"const auto&\" in series_:\n",
        "    names.push_back(kv.first)\n",
        "===\n",
        "    for (const auto& kv : series_) {\n",
        "        if (!kv.first.empty()) {\n",
        "            names.push_back(kv.first);\n",
        "        }\n",
        "    }\n",
        ">>>\n",
    ));
    assert_ok(&rep);
    let want = STORE_CPP.replace(
        "        names.push_back(kv.first);\n    }\n",
        "        if (!kv.first.empty()) {\n            names.push_back(kv.first);\n        }\n    }\n",
    );
    assert_eq!(ws.read("src/store.cpp"), want);
}

#[test]
fn ho19_python_ir_signature_and_ret_resolve_multiline_native_def() {
    let ws = Ws::new("ho19");
    ws.write("cache/shard.py", SHARD_PY);
    let rep = ws.stream(concat!(
        "=== cache/shard.py ===\n<<<\n",
        "  fn evict_to_fit(self, required_bytes:int, incoming_key:\"str | None\" = nil) -> int:\n",
        "===\n",
        "    def evict_to_fit(\n",
        "        self,\n",
        "        required_bytes: int,\n",
        "        incoming_key: str | None = None,\n",
        "        dry_run: bool = False,\n",
        "    ) -> int:\n",
        ">>>\n<<<\n",
        "    ret freed\n",
        "===\n",
        "        return 0 if dry_run else freed\n",
        ">>>\n",
    ));
    assert_ok(&rep);
    let want = SHARD_PY
        .replace("        incoming_key: str | None = None,\n    ) -> int:", "        incoming_key: str | None = None,\n        dry_run: bool = False,\n    ) -> int:")
        .replace("        return freed\n", "        return 0 if dry_run else freed\n");
    assert_eq!(ws.read("cache/shard.py"), want);
}

#[test]
fn ho20_js_ret_in_search_maps_to_native_return() {
    let ws = Ws::new("ho20");
    ws.write("src/window.js", WINDOW_JS);
    let rep = ws.stream(concat!(
        "=== src/window.js ===\n<<<\n    ret out\n===\n",
        "    return out.sort((a, b) => a.start - b.start);\n>>>\n",
    ));
    assert_ok(&rep);
    assert_eq!(
        ws.read("src/window.js"),
        WINDOW_JS.replace("    return out;\n", "    return out.sort((a, b) => a.start - b.start);\n")
    );
}

#[test]
fn ho20_go_ret_and_binding_ir_block_maps_to_native() {
    let ws = Ws::new("ho20go");
    ws.write("agg/total.go", TOTAL_GO);
    let rep = ws.stream(concat!(
        "=== agg/total.go ===\n<<<\n  acc ::= 0\n  for x in xs:\n    acc += x\n  ret acc\n===\n",
        "\tacc := 0\n\tfor _, x := range xs {\n\t\tif x > 0 {\n\t\t\tacc += x\n\t\t}\n\t}\n\treturn acc\n>>>\n",
    ));
    assert_ok(&rep);
    assert_eq!(
        ws.read("agg/total.go"),
        TOTAL_GO.replace("\t\tacc += x\n", "\t\tif x > 0 {\n\t\t\tacc += x\n\t\t}\n")
    );
}

#[test]
fn adversarial_ambiguous_ir_match_is_rejected_loudly_and_disk_untouched() {
    let ws = Ws::new("amb");
    let src = "function a(rows) {
  let total = 0;
  for (const r of rows) { total += r; }
  return total;
}

function b(rows) {
  let total = 1;
  for (const r of rows) { total *= r; }
  return total;
}
";
    ws.write("src/agg.js", src);
    let rep = ws.stream("=== src/agg.js ===\n<<<\n  ret total\n===\n  return total + 0;\n>>>\n");
    assert_rejected(&rep, "Ambiguous");
    assert_eq!(ws.read("src/agg.js"), src, "ambiguous IR match must never guess");
}

#[test]
fn adversarial_ir_in_replacement_is_still_hard_rejected() {
    let ws = Ws::new("irrepl");
    ws.write("src/window.js", WINDOW_JS);
    // `::=` in `=== new` is rejected up front by `aice_lower.rs:77` (before any matching).
    let rep = ws.stream("=== src/window.js ===\n<<<\n    ret out\n===\n    res ::= out.reverse()\n    return res;\n>>>\n");
    assert_rejected(&rep, "Native-only write rejected AICE IR");
    assert!(rep.emitted_output.contains("'::=' binding"), "{}", rep.emitted_output);
    // `ret` in `=== new` after a Tier-9 IR match: syntax fails, so it is named as IR, never written.
    let rep = ws.stream("=== src/window.js ===\n<<<\n    ret out\n===\n    ret out.reverse()\n>>>\n");
    assert_rejected(&rep, "Native-only write rejected AICE IR");
    assert!(rep.emitted_output.contains("'ret ' statement"), "{}", rep.emitted_output);
    assert_eq!(ws.read("src/window.js"), WINDOW_JS);
    assert!(!ws.has_aice_files());
}

#[test]
fn adversarial_tier9_syntax_break_blocked_by_firewall_even_with_force() {
    let ws = Ws::new("fw");
    ws.write("src/window.js", WINDOW_JS);
    let stream = "=== src/window.js ===\n<<<\n    ret out\n===\n    return out.sort((a, b) => ;\n>>>\n";
    let rep = ws.run(WriteOp { code: Some(stream.into()), force: true, ..base_op() });
    assert_rejected(&rep, "ERR src/window.js:");
    assert!(!rep.emitted_output.contains("did not match"), "must be a firewall verdict: {}", rep.emitted_output);
    assert_eq!(ws.read("src/window.js"), WINDOW_JS, "broken syntax must never touch disk");
}

#[test]
fn adversarial_unmappable_ir_header_line_is_declined_not_spliced() {
    let ws = Ws::new("hdr");
    ws.write("cache/shard.py", SHARD_PY);
    // `module python` exists only in the IR projection and maps to no native line.
    let rep = ws.stream("=== cache/shard.py ===\n<<<\nmodule python\n===\nimport os\n>>>\n");
    assert_eq!(rep.exit_code, 2, "out={}", rep.emitted_output);
    assert_eq!(ws.read("cache/shard.py"), SHARD_PY);
}

#[test]
fn adversarial_tier9_partial_commit_exit_semantics_0_1_2() {
    let ws = Ws::new("partial");
    ws.write("src/window.js", WINDOW_JS);
    ws.write("agg/total.go", TOTAL_GO);
    let amb = "function a() {\n  return 1;\n}\n\nfunction b() {\n  return 1;\n}\n";
    ws.write("src/amb.js", amb);
    let good_js = "=== src/window.js ===\n<<<\n    ret out\n===\n    return out.slice();\n>>>\n";
    let good_go = "=== agg/total.go ===\n<<<\n  ret acc\n===\n\treturn acc * 2\n>>>\n";
    let bad = "=== src/amb.js ===\n<<<\n  ret 1\n===\n  return 2;\n>>>\n";
    let rep1 = ws.stream(&format!("{good_js}{bad}"));
    assert_eq!(rep1.exit_code, 1, "partial must exit 1: {}", rep1.emitted_output);
    assert!(rep1.emitted_output.contains("PARTIAL 1/2 written"), "{}", rep1.emitted_output);
    assert!(ws.read("src/window.js").contains("return out.slice();"));
    assert_eq!(ws.read("src/amb.js"), amb);
    let rep0 = ws.stream(good_go);
    assert_ok(&rep0);
    assert!(ws.read("agg/total.go").contains("\treturn acc * 2\n"));
    let rep2 = ws.stream(bad);
    assert_eq!(rep2.exit_code, 2, "0 written must exit 2: {}", rep2.emitted_output);
    assert_eq!(ws.read("src/amb.js"), amb);
}

#[test]
fn native_exact_match_still_wins_before_tier9() {
    let ws = Ws::new("native");
    ws.write("src/window.js", WINDOW_JS);
    let rep = ws.stream("=== src/window.js ===\n<<<\n    return start;\n===\n    return start + 0;\n>>>\n");
    assert_ok(&rep);
    assert_eq!(ws.read("src/window.js"), WINDOW_JS.replace("return start;", "return start + 0;"));
}

// ───────────────────────────── 22_04 modifiers ─────────────────────────────

const COORD_PY: &str = "class QuorumCoordinator:
    def __init__(self, shards):
        self._shards = shards

    def put(self, key, value):
        self._shards[0][key] = value

    def delete(self, key):
        self._shards[0].pop(key, None)

    def get(self, key):
        return self._shards[0].get(key)
";

#[test]
fn ho19_r2_attached_delete_with_body_splices_the_delete_method() {
    let ws = Ws::new("ho19r2");
    ws.write("src/cachemesh/coordinator.py", COORD_PY);
    let rep = ws.stream(concat!(
        "=== src/cachemesh/coordinator.py:delete ===\n",
        "    def delete(self, key):\n",
        "        for shard in self._shards:\n",
        "            shard.pop(key, None)\n",
    ));
    assert_ok(&rep);
    let want = COORD_PY.replace(
        "        self._shards[0].pop(key, None)\n",
        "        for shard in self._shards:\n            shard.pop(key, None)\n",
    );
    assert_eq!(ws.read("src/cachemesh/coordinator.py"), want);
}

#[test]
fn genuine_delete_modifiers_still_delete() {
    let ws = Ws::new("realdel");
    ws.write("c.py", COORD_PY);
    let rep = ws.stream("=== c.py:put :delete ===\n");
    assert_ok(&rep);
    assert!(!ws.read("c.py").contains("def put"), "{}", ws.read("c.py"));
    let rep = ws.stream("=== c.py:get:delete ===\n");
    assert_ok(&rep);
    let after = ws.read("c.py");
    assert!(!after.contains("def get") && after.contains("def delete"), "{after}");
    // Attached `:delete` with a DELETE marker body is still a delete command (needs a target).
    let rep = ws.stream("=== c.py:delete ===\nDELETE\n");
    assert_eq!(rep.exit_code, 2, "{}", rep.emitted_output);
    assert!(ws.read("c.py").contains("def delete"));
}

const STORE_RS: &str = "pub struct Store {
    items: Vec<u32>,
}

impl Store {
    pub fn delete(&mut self, k: u32) {
        self.items.retain(|x| *x != k);
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }
}

pub struct Buf {
    pos: usize,
    data: Vec<u8>,
}

impl Buf {
    pub fn eof(&self) -> bool {
        self.pos >= self.data.len()
    }
}
";

#[test]
fn double_colon_qualified_delete_and_eof_are_symbols_not_modifiers() {
    let ws = Ws::new("dcolon");
    ws.write("src/store.rs", STORE_RS);
    let rep = ws.stream(concat!(
        "=== src/store.rs:Store::delete ===\n",
        "    pub fn delete(&mut self, k: u32) {\n        self.items.retain(|x| *x != k && *x != 0);\n    }\n",
        "=== src/store.rs:Buf::eof ===\n",
        "    pub fn eof(&self) -> bool {\n        self.pos == self.data.len()\n    }\n",
    ));
    assert_ok(&rep);
    let want = STORE_RS
        .replace("*x != k);", "*x != k && *x != 0);")
        .replace("self.pos >= self.data.len()", "self.pos == self.data.len()");
    assert_eq!(ws.read("src/store.rs"), want);
}

#[test]
fn double_colon_symbol_with_space_separated_delete_still_deletes_it() {
    let ws = Ws::new("dcolondel");
    ws.write("src/store.rs", STORE_RS);
    let rep = ws.stream("=== src/store.rs:Store::delete :delete ===\n");
    assert_ok(&rep);
    let after = ws.read("src/store.rs");
    assert!(!after.contains("fn delete") && after.contains("fn len") && after.contains("fn eof"), "{after}");
}

const KW_PY: &str = "def create(name):\n    return {\"name\": name}\n\n\ndef overwrite(path, data):\n    return (path, data)\n\n\ndef eof(buf, pos):\n    return pos >= len(buf)\n";

#[test]
fn attached_eof_with_existing_eof_symbol_targets_the_symbol_but_spaced_form_appends() {
    let ws = Ws::new("eofsym");
    ws.write("kw.py", KW_PY);
    let rep = ws.stream("=== kw.py:eof ===\ndef eof(buf, pos):\n    return pos == len(buf)\n");
    assert_ok(&rep);
    let after = ws.read("kw.py");
    assert_eq!(after, KW_PY.replace("return pos >= len(buf)", "return pos == len(buf)"));
    let rep = ws.stream("=== kw.py :eof ===\nTAIL = 1\n");
    assert_ok(&rep);
    assert_eq!(ws.read("kw.py"), format!("{after}TAIL = 1\n"));
}

#[test]
fn eof_overwrite_create_without_matching_symbol_keep_file_semantics() {
    let ws = Ws::new("kwmode");
    let plain = "def other():\n    return 1\n";
    ws.write("a.py", plain);
    assert_ok(&ws.stream("=== a.py:eof ===\nX = 2\n"));
    assert_eq!(ws.read("a.py"), format!("{plain}X = 2\n"));
    assert_ok(&ws.stream("=== a.py:overwrite ===\nY = 3\n"));
    assert_eq!(ws.read("a.py"), "Y = 3\n");
    assert_ok(&ws.stream("=== brand_new.py:create ===\nZ = 4\n"));
    assert_eq!(ws.read("brand_new.py"), "Z = 4\n");
}

#[test]
fn single_target_symbol_create_overwrite_eof_route_to_existing_ast_symbols() {
    let ws = Ws::new("single");
    ws.write("kw.py", KW_PY);
    assert_ok(&ws.single("kw.py", "create", "def create(name):\n    return {\"name\": name, \"v\": 1}\n"));
    assert_ok(&ws.single("kw.py", "overwrite", "def overwrite(path, data):\n    return (data, path)\n"));
    assert_ok(&ws.single("kw.py", "eof", "def eof(buf, pos):\n    return pos > len(buf)\n"));
    let want = KW_PY
        .replace("{\"name\": name}", "{\"name\": name, \"v\": 1}")
        .replace("return (path, data)", "return (data, path)")
        .replace("return pos >= len(buf)", "return pos > len(buf)");
    assert_eq!(ws.read("kw.py"), want);
}

#[test]
fn single_target_colon_prefixed_keyword_keeps_file_mode() {
    let ws = Ws::new("singlekw");
    ws.write("kw.py", KW_PY);
    assert_ok(&ws.single("kw.py", ":eof", "TAIL = 9\n"));
    assert_eq!(ws.read("kw.py"), format!("{KW_PY}TAIL = 9\n"));
}

#[test]
fn symbol_scoped_ir_hunk_resolves_inside_scope_even_if_ir_line_repeats_elsewhere() {
    let ws = Ws::new("scoped");
    let src = "function a(rows) {\n  let total = 0;\n  for (const r of rows) { total += r; }\n  return total;\n}\n\nfunction b(rows) {\n  let total = 1;\n  for (const r of rows) { total *= r; }\n  return total;\n}\n";
    ws.write("src/agg.js", src);
    let rep = ws.stream("=== src/agg.js:b ===\n<<<\n  ret total\n===\n  return total || 1;\n>>>\n");
    assert_ok(&rep);
    let cut = src.rfind("  return total;").unwrap();
    let want = format!("{}  return total || 1;\n}}\n", &src[..cut]);
    assert_eq!(ws.read("src/agg.js"), want, "only b() may change");
}

#[test]
fn adversarial_large_file_tier9_stays_fast_and_exact() {
    let ws = Ws::new("perf");
    let mut src = String::from("class Big:\n");
    for i in 0..700 {
        src.push_str(&format!("    def m{i}(self, x):\n        y = x + {i}\n        return y * {i}\n\n"));
    }
    ws.write("big.py", &src);
    let t0 = std::time::Instant::now();
    let rep = ws.stream("=== big.py ===\n<<<\n    ret y * 377\n===\n        return y * 378\n>>>\n");
    let dt = t0.elapsed();
    assert_ok(&rep);
    assert_eq!(ws.read("big.py"), src.replace("        return y * 377\n", "        return y * 378\n"));
    assert!(dt.as_millis() < 3000, "Tier-9 on a {}-line file took {dt:?}", src.lines().count());
    // A search that matches nothing (native or IR) must still fail cleanly, file untouched.
    let rep = ws.stream("=== big.py ===\n<<<\n    ret y * 99999\n===\n        return 0\n>>>\n");
    assert_eq!(rep.exit_code, 2, "{}", rep.emitted_output);
}

#[test]
fn attached_create_and_overwrite_with_matching_symbols_edit_only_that_symbol() {
    let ws = Ws::new("kwattach");
    ws.write("kw.py", KW_PY);
    assert_ok(&ws.stream("=== kw.py:create ===\ndef create(name):\n    return {\"name\": name.strip()}\n"));
    assert_ok(&ws.stream("=== kw.py:overwrite ===\ndef overwrite(path, data):\n    return (str(path), data)\n"));
    let want = KW_PY
        .replace("{\"name\": name}", "{\"name\": name.strip()}")
        .replace("return (path, data)", "return (str(path), data)");
    assert_eq!(ws.read("kw.py"), want, "must not create/overwrite the whole file");
}

#[test]
fn adversarial_attached_delete_with_body_but_no_such_symbol_stays_a_rejected_delete() {
    let ws = Ws::new("nodelsym");
    ws.write("kw.py", KW_PY);
    let rep = ws.stream("=== kw.py:delete ===\ndef helper():\n    return 1\n");
    assert_eq!(rep.exit_code, 2, "{}", rep.emitted_output);
    assert!(rep.emitted_output.contains("Cannot delete without a target"), "{}", rep.emitted_output);
    assert_eq!(ws.read("kw.py"), KW_PY);
}

#[test]
fn adversarial_double_colon_target_cannot_escape_workspace() {
    let ws = Ws::new("escape");
    ws.write("src/store.rs", STORE_RS);
    let op = WriteOp { code: Some("=== ../escape.rs:Store::delete ===\npub fn delete() {}\n".into()), ..base_op() };
    let res = authorize(PipelineRequest::new(op.clone(), ws.0.clone(), OutputSurface::Cli));
    if let Ok(gov) = res {
        let rep = execute_batch_write(gov.state(), &op);
        assert!(rep.is_err() || rep.as_ref().unwrap().exit_code == 2, "{rep:?}");
    }
    assert!(!ws.0.parent().unwrap().join("escape.rs").exists(), "write escaped the workspace");
}

#[test]
fn adversarial_crlf_file_tier9_preserves_crlf() {
    let ws = Ws::new("crlf");
    let crlf = TOTAL_GO.replace('\n', "\r\n");
    ws.write("agg/total.go", &crlf);
    assert_ok(&ws.stream("=== agg/total.go ===\n<<<\n  ret acc\n===\n\treturn acc + 1\n>>>\n"));
    assert_eq!(ws.read("agg/total.go"), crlf.replace("\treturn acc\r\n", "\treturn acc + 1\r\n"));
}

// ─────────────────────── Audit B1 & NB2 regressions ─────────────────────

#[test]
fn b1_pascal_case_go_and_csharp_overwrite_delete_eof_create_do_not_wipe_files() {
    let ws = Ws::new("b1_pascal");
    let mut go = String::from("package ops\n\n");
    for i in 0..35 {
        go.push_str(&format!("func Helper{i}() int {{ return {i} }}\n"));
    }
    go.push_str("func Overwrite(x int) int {\n\treturn x + 1\n}\n");
    go.push_str("func Delete(x int) int {\n\treturn x - 1\n}\n");
    go.push_str("func Eof(x int) bool {\n\treturn x == 0\n}\n");
    go.push_str("func Create(x int) int {\n\treturn x * 2\n}\n");
    ws.write("ops.go", &go);

    // 1. Heredoc `=== ops.go:Overwrite ===` must splice ONLY `func Overwrite`, never wipe the file!
    let rep = ws.stream("=== ops.go:Overwrite ===\nfunc Overwrite(x int) int {\n\treturn x + 10\n}\n");
    assert_ok(&rep);
    let after = ws.read("ops.go");
    assert!(after.contains("package ops") && after.contains("Helper34") && after.contains("return x + 10"), "{after}");

    // 2. Single-target `--symbol Overwrite` must splice ONLY `func Overwrite`, never wipe the file!
    let rep = ws.single("ops.go", "Overwrite", "func Overwrite(x int) int {\n\treturn x + 20\n}");
    assert_ok(&rep);
    let after = ws.read("ops.go");
    assert!(after.contains("package ops") && after.contains("Helper0") && after.contains("return x + 20"), "{after}");

    // 3. Heredoc `=== ops.go:Eof ===` must replace `func Eof` in place (not append a 2nd copy at EOF).
    let rep = ws.stream("=== ops.go:Eof ===\nfunc Eof(x int) bool {\n\treturn x <= 0\n}\n");
    assert_ok(&rep);
    let after = ws.read("ops.go");
    assert_eq!(after.matches("func Eof(").count(), 1, "duplicated Eof:\n{after}");
    assert!(after.contains("return x <= 0"), "{after}");

    // 4. Heredoc `=== ops.go:Delete ===` and `:Create` must splice their AST symbols.
    let rep = ws.stream(concat!(
        "=== ops.go:Delete ===\nfunc Delete(x int) int {\n\treturn x - 10\n}\n",
        "=== ops.go:Create ===\nfunc Create(x int) int {\n\treturn x * 3\n}\n",
    ));
    assert_ok(&rep);
    let after = ws.read("ops.go");
    assert!(after.contains("return x - 10") && after.contains("return x * 3") && after.contains("Helper34"), "{after}");

    // 5. JSON `--edits` with PascalCase `"symbol":"Overwrite"` must also target the AST symbol.
    let mut jop = base_op();
    jop.path = Some(PathBuf::from("ops.go"));
    jop.target_paths = vec![PathBuf::from("ops.go")];
    jop.edits = Some(r#"[{"symbol":"Overwrite","code":"func Overwrite(x int) int {\n\treturn x + 30\n}"}]"#.into());
    let rep = ws.run(jop);
    assert_ok(&rep);
    let after = ws.read("ops.go");
    assert!(after.contains("package ops") && after.contains("return x + 30"), "{after}");

    // 6. C# PascalCase `Delete` method.
    let cs = "public class Ops {\n    public int Keep() { return 1; }\n    public int Delete(int k) { return k; }\n}\n";
    ws.write("Ops.cs", cs);
    let rep = ws.stream("=== Ops.cs:Delete ===\n    public int Delete(int k) { return k + 9; }\n");
    assert_ok(&rep);
    assert!(ws.read("Ops.cs").contains("Keep()") && ws.read("Ops.cs").contains("return k + 9;"));

    // 7. Negative guard: colon-prefixed `--symbol :Overwrite` still forces file-mode overwrite.
    ws.write("tiny.go", "package tiny\nfunc Overwrite() {}\n");
    let rep = ws.single("tiny.go", ":Overwrite", "package tiny\nfunc Replaced() {}\n");
    assert_ok(&rep);
    assert_eq!(ws.read("tiny.go"), "package tiny\nfunc Replaced() {}\n");
}

#[test]
fn nb2_tier9_ir_ret_true_false_nil_boundary_lines_resolve() {
    let ws = Ws::new("nb2_kw");
    ws.write("src/check.py", "def is_valid(x):\n    if x < 0:\n        return False\n    if x == 0:\n        return None\n    return True\n");
    let rep = ws.stream("=== src/check.py ===\n<<<\n    ret true\n===\n    return x > 0\n>>>\n");
    assert_ok(&rep);
    assert!(ws.read("src/check.py").contains("return x > 0") && ws.read("src/check.py").contains("return False"));

    let rep = ws.stream("=== src/check.py ===\n<<<\n        ret nil\n===\n        return 0\n>>>\n");
    assert_ok(&rep);
    assert!(ws.read("src/check.py").contains("return 0"));
}
