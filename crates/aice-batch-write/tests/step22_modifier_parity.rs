//! Step 22_04 cross-crate lockstep proof: the governance heredoc header parser
//! (`aice_governance::heredoc_targets::parse_heredoc_header_line`, used for access control)
//! and the batch-write stream parser (`stream_header::strip_mods` via the public
//! `parse_heredoc_stream_in_dir`) MUST resolve every `:` / `::` modifier header to the SAME
//! file + selector. A drift would let governance authorize one target while batch-write
//! edits another. Real temp files, real parsers, no mocks.
use std::fs;
use std::path::{Path, PathBuf};

use aice_batch_write::stream_parse::parse_heredoc_stream_in_dir;
use aice_governance::heredoc_targets::parse_heredoc_header_line;
use aice_governance::{WriteOp, split_target_selector_in_dir};

fn ws(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("aice_s22_parity_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for rel in ["src/store.cpp", "src/buf.rs", "src/cfg.rs", "src/f.rs", "file.py", "new.py", "src/a.rs"] {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "// seed\n").unwrap();
    }
    dir
}

fn op() -> WriteOp {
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

/// Returns (governance file, governance selector, batch-write item) for one header.
fn both(dir: &Path, hdr: &str) -> (String, Option<String>, aice_batch_write::types::BatchSpliceItem) {
    let gov_target = parse_heredoc_header_line(hdr).unwrap_or_else(|| panic!("gov rejected {hdr}"));
    let (gf, gs) = split_target_selector_in_dir(gov_target, dir);
    let stream = format!("{hdr}\nfn body() {{}}\n");
    let mut items = parse_heredoc_stream_in_dir(&stream, &op(), dir).unwrap_or_else(|e| panic!("bw rejected {hdr}: {e}"));
    assert_eq!(items.len(), 1, "hdr={hdr}");
    (gf.to_string(), gs.filter(|s| !s.is_empty()).map(str::to_string), items.remove(0))
}

#[test]
fn double_colon_qualified_symbols_resolve_identically_in_both_crates() {
    let dir = ws("dcolon");
    for (hdr, file, sym) in [
        ("=== src/store.cpp:Store::delete ===", "src/store.cpp", "Store::delete"),
        ("=== src/buf.rs:Buf::eof ===", "src/buf.rs", "Buf::eof"),
        ("=== src/cfg.rs:Config::overwrite ===", "src/cfg.rs", "Config::overwrite"),
        ("=== src/f.rs:Factory::create ===", "src/f.rs", "Factory::create"),
        ("=== src/store.cpp:Store::DELETE ===", "src/store.cpp", "Store::DELETE"),
        ("=== src/store.cpp:ns::Store::Eof ===", "src/store.cpp", "ns::Store::Eof"),
        ("=== src/store.cpp:Store::delete --force ===", "src/store.cpp", "Store::delete"),
    ] {
        let (gf, gs, item) = both(&dir, hdr);
        assert_eq!(gf, file, "gov file hdr={hdr}");
        assert_eq!(gs.as_deref(), Some(sym), "gov selector hdr={hdr}");
        assert_eq!(item.file_path, PathBuf::from(file), "bw file hdr={hdr}");
        assert_eq!(item.symbol.as_deref(), Some(sym), "bw selector hdr={hdr}");
        // Hostile: a qualified `::delete` name must NEVER turn into a file-level modifier.
        assert!(!item.delete && !item.overwrite && item.kw_symbol.is_none(), "bw modifier leak hdr={hdr}");
    }
}

#[test]
fn single_colon_modifiers_strip_identically_in_both_crates() {
    let dir = ws("scolon");
    // (header, file, selector both crates agree on, which modifier batch-write must set)
    for (hdr, file, sel, kind) in [
        ("=== file.py:delete ===", "file.py", None, "delete"),
        ("=== file.py:old_fn :delete ===", "file.py", Some("old_fn"), "delete"),
        ("=== src/a.rs:a:delete ===", "src/a.rs", Some("a"), "delete"),
        ("=== src/buf.rs:Buf::eof:delete ===", "src/buf.rs", Some("Buf::eof"), "delete"),
        ("=== src/store.cpp:Store::delete :delete ===", "src/store.cpp", Some("Store::delete"), "delete"),
        ("=== file.py:overwrite ===", "file.py", None, "overwrite"),
        ("=== src/a.rs:overwrite --force ===", "src/a.rs", None, "overwrite"),
        ("=== file.py:EOF ===", "file.py", None, "eof"),
        ("=== new.py:create ===", "new.py", None, "create"),
    ] {
        let (gf, gs, item) = both(&dir, hdr);
        assert_eq!(gf, file, "gov file hdr={hdr}");
        assert_eq!(gs.as_deref(), sel, "gov selector hdr={hdr}");
        assert_eq!(item.file_path, PathBuf::from(file), "bw file hdr={hdr}");
        match kind {
            "delete" => {
                assert!(item.delete, "bw delete flag hdr={hdr}");
                assert_eq!(item.symbol.as_deref(), sel, "bw selector hdr={hdr}");
            }
            "overwrite" => assert!(item.overwrite, "bw overwrite flag hdr={hdr}"),
            "eof" => assert_eq!(item.symbol.as_deref(), Some("eof"), "bw eof pseudo-symbol hdr={hdr}"),
            _ => assert!(item.explicit_create_flag, "bw create flag hdr={hdr}"),
        }
        // Governance never sees a selector batch-write does not use (no authorize/edit drift).
        if let Some(s) = gs.as_deref() {
            assert_eq!(item.symbol.as_deref(), Some(s), "selector drift hdr={hdr}");
        }
    }
}
