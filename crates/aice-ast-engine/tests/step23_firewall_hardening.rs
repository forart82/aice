use std::path::Path;

use aice_ast_engine::DefaultSyntaxFirewall;
use aice_lang_registry::{FirewallVerdict, LanguageId, SyntaxFirewall};

fn assert_valid(lang: LanguageId, path: &str, src: &str) {
    let v = DefaultSyntaxFirewall.verify(src, Path::new(path), lang);
    assert!(v.is_valid(), "Expected VALID {lang:?} ({path}):\n{src}\nGot: {v:?}");
}

fn assert_invalid_contains(lang: LanguageId, path: &str, src: &str, needle: &str) {
    let v = DefaultSyntaxFirewall.verify(src, Path::new(path), lang);
    match v {
        FirewallVerdict::Invalid { diagnostics } => {
            let joined = diagnostics.iter().map(|d| d.message.as_str()).collect::<Vec<_>>().join(" | ");
            assert!(
                joined.to_ascii_lowercase().contains(&needle.to_ascii_lowercase()),
                "Expected diagnostic containing '{needle}' for {lang:?} ({path}), got: {joined}"
            );
        }
        FirewallVerdict::Valid => panic!("Expected INVALID {lang:?} ({path}) to be REJECTED:\n{src}"),
    }
}

#[test]
fn plpgsql_body_with_nested_dollar_quoted_strings_passes_firewall() {
    // Valid PostgreSQL: outer $body$ containing nested $$...$$ and $q$...$q$ with SQL/PLpgSQL keywords.
    let nested_plpgsql = r#"CREATE OR REPLACE FUNCTION audit_trigger_stub()
RETURNS TRIGGER AS $body$
BEGIN
    -- Decoy statement inside $$ ... $$ block:
    -- CREATE TABLE fake_inside_dollar (id INT);
    PERFORM pg_notify('audit_events', $$CREATE TABLE fake_inside_dollar (id INT); BEGIN IF$$);
    EXECUTE $q$SELECT 'END; BEGIN'$q$;
    RETURN NEW;
END;
$body$ LANGUAGE plpgsql;
"#;
    assert_valid(LanguageId::PostgreSql, "schema.sql", nested_plpgsql);
    assert_valid(LanguageId::DbMigration, "rules_pack/migrations/V1__init.sql", nested_plpgsql);

    // Valid nested dollar-quote inside SELECT / RETURN / assignment
    let nested_select = r#"CREATE FUNCTION get_template() RETURNS TEXT LANGUAGE plpgsql AS $fn$
DECLARE
    v TEXT := $s$BEGIN IF CASE$s$;
BEGIN
    PERFORM pg_notify('ch', $$END;$$);
    SELECT $q$hello$q$ INTO v;
    RETURN $ret$ok$ret$;
END;
$fn$;
"#;
    assert_valid(LanguageId::PostgreSql, "fn.sql", nested_select);
    assert_valid(LanguageId::DbMigration, "migrations/V2__tpl.sql", nested_select);
}

#[test]
fn plpgsql_same_tag_in_comment_still_rejected_with_actionable_hint() {
    // Exact python__polyglot_rules arena snippet: PostgreSQL scan.l closes outer `$$`
    // at the first `$$` on line 4 (`-- Decoy statement inside $$ ... $$ block:`),
    // so this IS invalid PostgreSQL and MUST remain rejected with a clear $body$ hint.
    let arena_bad = r#"CREATE OR REPLACE FUNCTION audit_trigger_stub()
RETURNS TRIGGER AS $$
BEGIN
    -- Decoy statement inside $$ ... $$ block:
    -- CREATE TABLE fake_inside_dollar (id INT);
    PERFORM pg_notify('audit_events', 'CREATE TABLE fake_inside_dollar (id INT);');
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;
"#;
    assert_invalid_contains(
        LanguageId::DbMigration,
        "rules_pack/migrations/V1__init.sql",
        arena_bad,
        "$body$",
    );
}

#[test]
fn plpgsql_hostile_unclosed_begin_and_bad_blocks_still_fail_loudly() {
    // Unclosed BEGIN in $body$, $$, and DO LANGUAGE 'plpgsql' $body$
    assert_invalid_contains(
        LanguageId::DbMigration,
        "migrations/V1__bad.sql",
        "CREATE FUNCTION f() RETURNS void AS $body$\nBEGIN\n  PERFORM 1;\n$body$ LANGUAGE plpgsql;\n",
        "Unclosed PL/pgSQL 'BEGIN'",
    );
    assert_invalid_contains(
        LanguageId::PostgreSql,
        "bad.sql",
        "CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $$\nBEGIN\n  PERFORM 1;\n$$;\n",
        "Unclosed PL/pgSQL 'BEGIN'",
    );
    assert_invalid_contains(
        LanguageId::PostgreSql,
        "bad_do.sql",
        "DO LANGUAGE 'plpgsql' $body$\nBEGIN\n  PERFORM 1;\n$body$;\n",
        "Unclosed PL/pgSQL 'BEGIN'",
    );
    // Unterminated nested dollar quote inside $body$
    assert_invalid_contains(
        LanguageId::PostgreSql,
        "bad_nested.sql",
        "CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $body$\nBEGIN\n  PERFORM $q$unterminated;\nEND;\n$body$;\n",
        "Unterminated dollar-quoted",
    );
    // Mismatched outer dollar tags
    assert_invalid_contains(
        LanguageId::PostgreSql,
        "bad_tag.sql",
        "CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $a$\nBEGIN RETURN; END;\n$b$;\n",
        "Unterminated dollar-quoted",
    );
}

#[test]
fn php_incremental_slot_switch_to_empty_whitespace_comment_does_not_return_none() {
    // Exact reproduction of php_twig_web__issue_portal:
    // Baseline >= 2048B with `<?php` (GrammarSlot::Php), candidate without `<?` (GrammarSlot::PhpOnly).
    let mut big_php = String::from("<?php\n\ndeclare(strict_types=1);\n\nnamespace IssuePortal;\n\nfinal class IssueStore\n{\n");
    for i in 0..40 {
        big_php.push_str(&format!(
            "    public function item{i}(int $x): int {{ return $x + {i}; }}\n"
        ));
    }
    big_php.push_str("}\n");
    assert!(big_php.len() >= 2048, "baseline must trigger incremental edit path");

    let fw = DefaultSyntaxFirewall;
    let p = Path::new("src/IssueStore.php");

    for (label, cand) in [
        ("empty", ""),
        ("whitespace", "   \n\n\t\n"),
        ("line_comment", "// emptied file\n"),
        ("block_comment", "/* removed */\n"),
        ("php_only_stmt", "$x = 1;\n"),
    ] {
        let v = fw.verify_incremental(Some(&big_php), cand, p, LanguageId::Php);
        assert!(v.is_valid(), "Expected VALID on incremental {label}, got: {v:?}");
        let v_direct = fw.verify(cand, p, LanguageId::Php);
        assert!(v_direct.is_valid(), "Expected VALID on direct {label}, got: {v_direct:?}");
    }

    // Reverse direction: >= 2048B php_only baseline -> candidate WITH `<?php`
    let mut big_php_only = String::new();
    for i in 0..50 {
        big_php_only.push_str(&format!("function f{i}(int $x): int {{ return $x + {i}; }}\n"));
    }
    assert!(big_php_only.len() >= 2048);
    let v_rev = fw.verify_incremental(Some(&big_php_only), "<?php\n$ok = 1;\n", p, LanguageId::Php);
    assert!(v_rev.is_valid(), "Expected VALID on php_only -> php slot switch, got: {v_rev:?}");

    // Hostile negative checks: genuinely broken PHP MUST still fail loudly (and never with `returned None`)
    for (label, bad) in [
        ("broken_php_only", "function ("),
        ("broken_php_tag", "<?php\nclass Broken { function ( }\n"),
    ] {
        let v = fw.verify_incremental(Some(&big_php), bad, p, LanguageId::Php);
        match v {
            FirewallVerdict::Invalid { diagnostics } => {
                let joined = diagnostics.iter().map(|d| d.message.as_str()).collect::<Vec<_>>().join(" | ");
                assert!(!joined.contains("returned None"), "{label} must report real syntax error, not None: {joined}");
            }
            FirewallVerdict::Valid => panic!("Expected INVALID for {label}"),
        }
    }
}
