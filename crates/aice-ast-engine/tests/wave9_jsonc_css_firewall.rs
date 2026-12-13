use std::path::Path;

use aice_ast_engine::DefaultSyntaxFirewall;
use aice_lang_registry::{LanguageId, SyntaxFirewall};

fn assert_valid(lang: LanguageId, path: &str, src: &str) {
    let fw = DefaultSyntaxFirewall;
    let v = fw.verify(src, Path::new(path), lang);
    assert!(v.is_valid(), "Expected VALID {lang:?} ({path}):\n{src}\nGot: {v:?}");
}

fn assert_invalid(lang: LanguageId, path: &str, src: &str) {
    let fw = DefaultSyntaxFirewall;
    let v = fw.verify(src, Path::new(path), lang);
    assert!(!v.is_valid(), "Expected INVALID {lang:?} ({path}) to be REJECTED:\n{src}");
}

#[test]
fn jsonc_trailing_commas_accepted_while_real_errors_and_strict_json_rejected() {
    for path in [
        "a.jsonc",
        "tsconfig.json",
        "tsconfig.app.json",
        "jsconfig.json",
        "jsconfig.base.json",
        ".vscode/settings.json",
        "devcontainer.json",
    ] {
        assert_valid(LanguageId::Json, path, "{\"a\": 1,}");
        assert_valid(LanguageId::Json, path, "[1, 2, ]");
        assert_valid(
            LanguageId::Json,
            path,
            "{\n  // comment\n  \"arr\": [1, 2,],\n  \"obj\": {\"k\": \"v\", /* c */ },\n}",
        );
        assert_valid(
            LanguageId::Json,
            path,
            "{\"url\": \"https://x.com?a=1,}\", \"esc\": \"a\\\\\", \"utf8\": \"🦀\",}",
        );

        // Real syntax errors MUST still be rejected in JSONC
        for bad in [
            "[1,,2]",
            "[1, ,]",
            "{\"a\": 1, ,}",
            "[,]",
            "{,}",
            "[, 1]",
            "{\"a\": ,}",
            "{a: 1,}",
            "{\"a\": 1,",
            "{\"a\": \"unclosed,}",
            "{\"a\":}",
            "[\"a\": 1,]",
            "{\"a\": 1,}{\"b\": 2,}",
        ] {
            assert_invalid(LanguageId::Json, path, bad);
        }
    }

    // Strict JSON still rejects trailing commas and comments
    for path in ["a.json", "package.json", "config.json"] {
        assert_invalid(LanguageId::Json, path, "{\"a\": 1,}");
        assert_invalid(LanguageId::Json, path, "[1, 2,]");
        assert_invalid(LanguageId::Json, path, "// comment\n{\"a\": 1}");
    }

    // Incremental >2KB JSONC edit with trailing commas stays valid & catches introduced errors
    let mut big_base = String::from("{\n  \"items\": [\n");
    for i in 0..150 {
        big_base.push_str(&format!("    \"item_{i}\",\n"));
    }
    big_base.push_str("  ],\n  \"flag\": true,\n}\n");
    let big_valid = big_base.replace("\"flag\": true,", "\"flag\": false,\n  \"extra\": [1,],");
    let big_bad = big_base.replace("\"flag\": true,", "\"flag\": ,");
    let fw = DefaultSyntaxFirewall;
    assert!(fw.verify_incremental(Some(&big_base), &big_valid, Path::new("tsconfig.json"), LanguageId::Json).is_valid());
    assert!(!fw.verify_incremental(Some(&big_base), &big_bad, Path::new("tsconfig.json"), LanguageId::Json).is_valid());
}

#[test]
fn css_url_colons_custom_props_media_and_attrs_accepted_while_missing_semis_rejected() {
    let valid_cases = [
        ".a { background: url(https://example.com/a.png); }",
        ".a { background-image: url(\"https://example.com/a:b.png\"), url('http://cdn.example.com/x'); }",
        ".a { background: url(\"data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg'><text>:)</text></svg>\"); }",
        ".a { background: url(data:image/png;base64,iVBORw0KGgo=); }",
        ".a { background: url(data:image/svg+xml;utf8,%3Csvg%3E); }",
        ".a { background: url(https://example.com/a/*not-a-comment*/b); }",
        ".a { --api-url: https://example.com:8443/v1; --ratio: 16:9; --multi: a:b:c; }",
        "@media (min-width: 768px) and (max-width: 1200px) { .card { color: red; } }",
        "@supports (display: grid) { .grid { display: grid; } }",
        "[data-state=\"a:b\"] { color: blue; }",
        ".a { &[data-state=\"a:b\"]:hover { color: green; } }",
        ".a { grid-template-columns: [col:start] 1fr [col:end]; }",
        ".a { content: \"a: b; c: d\"; }",
    ];
    let mut errs = Vec::new();
    let fw = DefaultSyntaxFirewall;
    for src in valid_cases {
        let v = fw.verify(src, Path::new("styles.css"), LanguageId::Css);
        if !v.is_valid() {
            errs.push(format!("{src}\n  -> {v:?}"));
        }
    }
    assert!(errs.is_empty(), "CSS valid failures:\n{}", errs.join("\n"));

    let invalid_cases = [
        ".a {\n  color: red\n  margin: 0;\n}",
        ".a { color: red margin: 0; }",
        ".a { background: url(https://example.com/a.png) color: red; }",
        ".a {\n  --url: https://example.com\n  color: red;\n}",
        ".a { color: ; }",
        ".a { color: red; /* open",
    ];
    for src in invalid_cases {
        assert_invalid(LanguageId::Css, "styles.css", src);
    }
}
