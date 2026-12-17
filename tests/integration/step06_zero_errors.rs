use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TestWorkspace(PathBuf);

impl TestWorkspace {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "aice_step06_zero_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self(dir)
    }

    fn write_file(&self, rel: &str, content: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }

    fn read_file(&self, rel: &str) -> String {
        fs::read_to_string(self.0.join(rel)).unwrap()
    }

    fn run(&self, args: &[&str], stdin_data: Option<&str>) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_aice"));
        cmd.args(args)
            .current_dir(&self.0)
            .env("AICE_TELEMETRY_SUPPRESS", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if stdin_data.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        let mut child = cmd.spawn().expect("spawn aice");
        if let Some(data) = stdin_data {
            child.stdin.as_mut().unwrap().write_all(data.as_bytes()).unwrap();
        }
        child.wait_with_output().expect("wait aice")
    }
}

impl Drop for TestWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stdout_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn run_mcp(tw: &TestWorkspace, reqs: &[&str]) -> String {
    let mut input = String::new();
    for r in reqs {
        input.push_str(r);
        input.push('\n');
    }
    let out = tw.run(&["mcp"], Some(&input));
    assert_eq!(
        out.status.code(),
        Some(0),
        "mcp process failed: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout_str(&out)
}

#[test]
fn mcp_read_accepts_nested_lines_arrays_and_ranges_path_fallback() {
    let tw = TestWorkspace::new();
    let mut big = String::new();
    for i in 1..=80 {
        big.push_str(&format!("pub fn f_{i}() -> usize {{ {i} }}\n"));
    }
    tw.write_file("src/table.rs", &big);

    let out = run_mcp(
        &tw,
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/table.rs"],"lines":[[1,5]]}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/table.rs"],"lines":[[2,4],[70,72]]}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/table.rs"],"lines":["10-12","75-77"]}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/table.rs"],"ranges":[{"start":20,"end":22}]}}}"#,
            // Hostile: 0-based invalid line MUST still fail
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"paths":["src/table.rs"],"lines":[[0,5]]}}}"#,
            // Hostile: ranges object with NO top-level path MUST still fail
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"aice_read","arguments":{"ranges":[{"start":1,"end":5}]}}}"#,
        ],
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 6, "unexpected mcp responses:\n{out}");
    assert!(lines[0].contains("f_1") && lines[0].contains("f_5") && !lines[0].contains("\"error\""), "id1: {}", lines[0]);
    assert!(lines[1].contains("f_2") && lines[1].contains("f_72") && !lines[1].contains("\"error\""), "id2: {}", lines[1]);
    assert!(lines[2].contains("f_10") && lines[2].contains("f_77") && !lines[2].contains("\"error\""), "id3: {}", lines[2]);
    assert!(lines[3].contains("f_20") && lines[3].contains("f_22") && !lines[3].contains("\"error\""), "id4: {}", lines[3]);
    assert!(lines[4].contains("\"error\""), "id5 must fail on 0 line: {}", lines[4]);
    assert!(lines[5].contains("must specify 'path'"), "id6 must fail without path: {}", lines[5]);
}

#[test]
fn mcp_tools_call_accepts_stringified_json_object_arguments_and_rejects_invalid() {
    let tw = TestWorkspace::new();
    tw.write_file("src/a.rs", "pub fn alpha() -> i32 { 42 }\n");

    let out = run_mcp(
        &tw,
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aice_read","arguments":"{\"paths\":[\"src/a.rs\"],\"full\":true}"}}"#,
            // Hostile: non-object JSON string MUST still return -32602
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":"[1, 2, 3]"}}"#,
            // Hostile: malformed JSON string MUST still return -32602
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":"not valid json"}}"#,
        ],
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "unexpected mcp responses:\n{out}");
    assert!(lines[0].contains("alpha") && !lines[0].contains("\"error\""), "id1 failed: {}", lines[0]);
    assert!(lines[1].contains("arguments must be an object"), "id2 must fail: {}", lines[1]);
    assert!(lines[2].contains("arguments must be an object"), "id3 must fail: {}", lines[2]);
}

#[test]
fn cli_search_accepts_file_flag_ignore_case_fixed_strings_and_context_aliases() {
    let tw = TestWorkspace::new();
    tw.write_file("codec.go", "package codec\n\nfunc DecodeHeaderBlock() int { return 1 }\n// literal a+b token\n");
    tw.write_file("other.go", "package codec\n\nfunc DecodeHeaderBlock() int { return 2 }\n");

    // Exact HO09 repro: aice search -f codec.go "DecodeHeaderBlock|EncodeHeaderBlock"
    let r1 = tw.run(&["search", "-f", "codec.go", "DecodeHeaderBlock|EncodeHeaderBlock"], None);
    let out1 = stdout_str(&r1);
    assert_eq!(r1.status.code(), Some(0), "search -f failed: stderr={}", String::from_utf8_lossy(&r1.stderr));
    assert!(out1.contains("// #1") && out1.contains("codec.go") && !out1.contains("// #2"), "expected only codec.go as search hit:\n{out1}");

    // Case-insensitive search -i
    let r2 = tw.run(&["search", "-i", "--file=codec.go", "decodeheaderblock"], None);
    let out2 = stdout_str(&r2);
    assert_eq!(r2.status.code(), Some(0), "search -i failed: stderr={}", String::from_utf8_lossy(&r2.stderr));
    assert!(out2.contains("DecodeHeaderBlock"), "expected case-insensitive match:\n{out2}");

    // Fixed-strings -F + -e + -A/-B
    let r3 = tw.run(&["search", "-F", "-e", "a+b", "-A", "1", "-B", "1", "codec.go"], None);
    let out3 = stdout_str(&r3);
    assert_eq!(r3.status.code(), Some(0), "search -F -e failed: stderr={}", String::from_utf8_lossy(&r3.stderr));
    assert!(out3.contains("a+b"), "expected literal match:\n{out3}");

    // Hostile: missing value after -f MUST fail cleanly
    let r4 = tw.run(&["search", "-f"], None);
    assert_ne!(r4.status.code(), Some(0), "search -f without arg must fail");
}

#[test]
fn batch_splice_handles_spurious_close_before_sep_multiline_inline_and_reports_file() {
    let tw = TestWorkspace::new();
    tw.write_file(
        "codec.go",
        "package codec\n\nfunc decode(x int) int {\n\tif x > 0 {\n\t\treturn x\n\t} else {\n\t\treturn 0\n\t}\n}\n",
    );
    tw.write_file(
        "ring.hpp",
        "struct Ring {\n    int head_;\n    int cap_;\n    int get() const {\n        int oldest = (head_ + 1) % cap_;\n        return oldest;\n    }\n};\n",
    );
    tw.write_file(
        "dup.cpp",
        "int a() {\n    int x = (v + 1) % n;\n    return x;\n}\nint b() {\n    int y = (v + 1) % n;\n    return y;\n}\n",
    );

    // 1. Exact HO09/HO13 repro: spurious `>>>` immediately before `===`
    let stream1 = concat!(
        "=== codec.go ===\n",
        "<<<\n",
        "\tif x > 0 {\n",
        "\t\treturn x\n",
        "\t} else {\n",
        ">>>\n",
        "===\n",
        "\tif x > 0 {\n",
        "\t\treturn x + 1\n",
        "\t} else {\n",
        ">>>\n",
    );
    let r1 = tw.run(&["splice", "--stdin"], Some(stream1));
    assert_eq!(r1.status.code(), Some(0), "spurious >>> before === failed: {}", String::from_utf8_lossy(&r1.stderr));
    assert!(tw.read_file("codec.go").contains("return x + 1"));

    // 2. Exact Claude HO16 repro: unique multi-line mid-line substring hunk
    let stream2 = concat!(
        "=== ring.hpp ===\n",
        "<<<\n",
        "(head_ + 1) % cap_;\n",
        "        return oldest\n",
        "===\n",
        "head_;\n",
        "        return oldest\n",
        ">>>\n",
    );
    let r2 = tw.run(&["splice", "--stdin"], Some(stream2));
    assert_eq!(r2.status.code(), Some(0), "multi-line inline hunk failed: {}", String::from_utf8_lossy(&r2.stderr));
    assert!(tw.read_file("ring.hpp").contains("int oldest = head_;"));

    // 3. Hostile: ambiguous multi-line mid-line substring MUST still fail with Ambiguous hunk + file name
    let stream3 = concat!(
        "=== dup.cpp ===\n",
        "<<<\n",
        "(v + 1) % n;\n",
        "    return\n",
        "===\n",
        "v;\n",
        "    return\n",
        ">>>\n",
    );
    let r3 = tw.run(&["splice", "--stdin"], Some(stream3));
    let err3 = String::from_utf8_lossy(&r3.stderr);
    assert_ne!(r3.status.code(), Some(0), "ambiguous multi-line inline hunk must fail");
    assert!(err3.contains("Ambiguous hunk matched 2 locations"), "err3={err3}");
    assert!(err3.contains("dup.cpp"), "missing file name in ambiguous error: {err3}");

    // 4. Hostile: multi-file batch mismatch MUST report the exact failing file name (`ring.hpp`)
    let stream4 = concat!(
        "=== codec.go ===\n",
        "<<<\n",
        "\t\treturn x + 1\n",
        "===\n",
        "\t\treturn x + 2\n",
        ">>>\n",
        "=== ring.hpp ===\n",
        "<<<\n",
        "        int nonexistent = 999;\n",
        "===\n",
        "        int nonexistent = 1000;\n",
        ">>>\n",
    );
    let r4 = tw.run(&["splice", "--stdin"], Some(stream4));
    let out4 = stdout_str(&r4);
    assert_eq!(r4.status.code(), Some(1), "partial commit must exit 1");
    assert!(out4.contains("PARTIAL 1/2 written"), "out4={out4}");
    assert!(out4.contains("OK codec.go"), "out4={out4}");
    assert!(out4.contains("Hunk search block did not match target scope"), "out4={out4}");
    assert!(out4.contains("ERR ring.hpp:"), "batch mismatch must identify failing file ring.hpp: {out4}");
    // Partial commit: valid codec.go commits cleanly while failing ring.hpp stays untouched
    assert!(tw.read_file("codec.go").contains("return x + 2"), "valid sibling should commit");
    assert!(tw.read_file("ring.hpp").contains("int oldest = head_;"), "failing file must stay untouched");

    // 5. Hostile: empty search block with spurious >>> (`<<<\n>>>\n===\nnew\n>>>`) MUST still fail
    let stream5 = "=== codec.go ===\n<<<\n>>>\n===\n// bad\n>>>\n";
    let r5 = tw.run(&["splice", "--stdin"], Some(stream5));
    assert_ne!(r5.status.code(), Some(0), "empty search block with >>> must still fail");
}
