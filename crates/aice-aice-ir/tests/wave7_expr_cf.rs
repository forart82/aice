use aice_aice_ir::parser::parse_aice;
use aice_aice_ir::printer::{print_aice, print_aice_with_opts};
use aice_aice_ir::{AiceTranspiler, DefaultAiceTranspiler, TranspileOpts, TranspileOutcome, ir_quality_guard};
use aice_ast_engine::EngineRegistry;
use aice_lang_registry::{AdapterLookup, LanguageId};

#[allow(dead_code)]
fn roundtrip_with_opts(lang: LanguageId, vname: &str, src: &str, opts: &TranspileOpts) -> String {
    let reg = EngineRegistry::default();
    let tr = DefaultAiceTranspiler;
    let tree = reg.adapter(lang).unwrap().parse_cst(src).unwrap();
    let TranspileOutcome::Transpiled(m) = tr.to_aice(&tree, src, opts).unwrap() else {
        panic!("expected Transpiled for {lang:?}");
    };
    let aice = print_aice_with_opts(&m, opts);
    let reparsed = parse_aice(&aice).unwrap_or_else(|e| {
        panic!("parse_aice failed for {vname}: {e}\n--- AICE ---\n{aice}")
    });
    let aice2 = print_aice_with_opts(&reparsed, opts);
    let reparsed2 = parse_aice(&aice2).unwrap_or_else(|e| {
        panic!("2nd parse_aice failed for {vname}: {e}\n--- AICE2 ---\n{aice2}")
    });
    let aice3 = print_aice_with_opts(&reparsed2, opts);
    assert_eq!(aice2, aice3, "parse->print idempotence failed for {vname}");
    let _ = ir_quality_guard(src, &aice);
    aice
}

#[allow(dead_code)]
fn roundtrip(lang: LanguageId, vname: &str, src: &str) -> String {
    roundtrip_with_opts(lang, vname, src, &TranspileOpts::default())
}

#[allow(dead_code)]
fn roundtrip_no_fw(lang: LanguageId, vname: &str, src: &str) -> String {
    roundtrip(lang, vname, src)
}

#[allow(dead_code)]
fn to_aice_str(lang: LanguageId, src: &str) -> String {
    let reg = EngineRegistry::default();
    let tr = DefaultAiceTranspiler;
    let tree = reg.adapter(lang).unwrap().parse_cst(src).unwrap();
    let TranspileOutcome::Transpiled(m) = tr.to_aice(&tree, src, &TranspileOpts::default()).unwrap() else {
        panic!("expected Transpiled for {lang:?}");
    };
    print_aice(&m)
}

#[test]
fn v7_sweep_01_cpp_and_csharp_subscripts_no_double_bracketing() {
    let cpp = "int f(int* a, int i) { return a[i] + a[0]; }\n";
    let cpp_aice = roundtrip(LanguageId::Cpp, "sub.cpp", cpp);
    assert!(cpp_aice.contains("a[i] + a[0]"), "C++ AICE:\n{cpp_aice}");
    assert!(!cpp_aice.contains("a[["), "C++ double-bracketed:\n{cpp_aice}");

    let cs = r#"public class Arr {
    public int Get(int[] a, int i) => a[i] + a[0];
    public int Grid(int[,] m, int i, int j) => m[i, j] + m[i + 1, 0];
    public int Safe(int[] a) => a?[0] ?? 0;
}
"#;
    let cs_aice = roundtrip(LanguageId::CSharp, "Arr.cs", cs);
    assert!(cs_aice.contains("a[i] + a[0]"), "C# AICE:\n{cs_aice}");
    assert!(!cs_aice.contains("a[["), "C# double-bracketed:\n{cs_aice}");
    assert!(cs_aice.contains("m[i, j] + m[i + 1, 0]"), "C# multi-arg AICE:\n{cs_aice}");
    assert!(cs_aice.contains("a?.[0] ?? 0"), "C# safe-index AICE:\n{cs_aice}");
}

#[test]
fn v7_tsw_01_js_ts_tagged_templates_and_string_backslashes() {
    let ts = r#"export function buildQueries(col: string, id: number) {
  const q = sql`SELECT ${col} FROM users WHERE id = ${id}`;
  const raw = String.raw`C:\Users\dev\aice`;
  const box = styled.div`color: ${id > 0 ? "green" : "red"}; padding: 8px;`;
  const btn = styled(Button)`margin: ${id}px;`;
  const reStr = "^\\d+\\.\\d+$";
  const win = "C:\\\\Users\\\\dev";
  const esc = "a\nb\tc\"d'e\\f";
  const single = 'pat\\w+';
  return { q, raw, box, btn, reStr, win, esc, single };
}
"#;
    for (lang, name) in [
        (LanguageId::TypeScript, "tagged.ts"),
        (LanguageId::Tsx, "tagged.tsx"),
    ] {
        let aice = roundtrip(lang, name, ts);
        assert!(
            aice.contains("q := sql`SELECT ${col} FROM users WHERE id = ${id}`"),
            "{lang:?} sql tagged template corrupted:\n{aice}"
        );
        assert!(
            aice.contains(r"raw := String.raw`C:\\Users\\dev\\aice`"),
            "{lang:?} String.raw tagged template corrupted:\n{aice}"
        );
        assert!(
            aice.contains(r#"box := styled.div`color: ${id > 0 ? "green" : "red"}; padding: 8px;`"#),
            "{lang:?} styled.div tagged template corrupted:\n{aice}"
        );
        assert!(
            aice.contains("btn := styled(Button)`margin: ${id}px;`"),
            "{lang:?} call-tag template corrupted:\n{aice}"
        );
        assert!(
            aice.contains(r#"reStr := "^\\d+\\.\\d+$""#),
            "{lang:?} regular string backslash double-escaped:\n{aice}"
        );
        assert!(
            aice.contains(r#"win := "C:\\\\Users\\\\dev""#),
            "{lang:?} quad backslash corrupted:\n{aice}"
        );
        assert!(
            !aice.contains(r#"\\\\d+"#),
            "{lang:?} still double-escaping \\\\:\n{aice}"
        );
        assert!(
            aice.contains(r#"esc := "a\nb\tc\"d'e\\f""#),
            "{lang:?} standard escapes corrupted:\n{aice}"
        );
        assert!(
            aice.contains(r#"single := "pat\\w+""#),
            "{lang:?} single-quoted escape corrupted:\n{aice}"
        );
    }

    let js = r#"export function buildJs(col, id) {
  const q = sql`SELECT ${col} FROM t WHERE id = ${id}`;
  const raw = String.raw`C:\Users\dev\aice`;
  const reStr = "^\\d+\\.\\d+$";
  return [q, raw, reStr];
}
"#;
    let js_aice = roundtrip(LanguageId::JavaScript, "tagged.mjs", js);
    assert!(js_aice.contains("sql`SELECT ${col} FROM t WHERE id = ${id}`"), "{js_aice}");
    assert!(js_aice.contains(r#"reStr := "^\\d+\\.\\d+$""#), "{js_aice}");
}

#[test]
fn v7_sweep_05_python_dict_spread_except_else_raise_from() {
    let py = r#"def f(m):
    try:
        return {**m, 'k': 1}
    except ValueError as e:
        raise RuntimeError(str(e)) from e
    except (KeyError, TypeError) as ke:
        raise RuntimeError(str(ke)) from None
    except OSError:
        return {'err': 1}
    else:
        return {'ok': 0}
    finally:
        cleanup()
"#;
    let aice = roundtrip(LanguageId::Python, "py_cf.py", py);
    assert!(aice.contains("ret { ...m, k: 1 }"), "Py dict spread AICE:\n{aice}");
    assert!(aice.contains("catch e: ValueError:"), "Py except ValueError as e AICE:\n{aice}");
    assert!(!aice.contains("catch err:"), "Py renamed e -> err:\n{aice}");
    assert!(
        aice.contains("throw RuntimeError(str(e)) from e"),
        "Py raise ... from e AICE:\n{aice}"
    );
    assert!(
        aice.contains("catch ke: \"(KeyError, TypeError)\":"),
        "Py tuple except AICE:\n{aice}"
    );
    assert!(
        aice.contains("throw RuntimeError(str(ke)) from nil"),
        "Py raise ... from None AICE:\n{aice}"
    );
    assert!(aice.contains("catch (): OSError:"), "Py type-only except AICE:\n{aice}");
    assert!(aice.contains("\n  else:\n    ret { ok: 0 }"), "Py try/else AICE:\n{aice}");
    assert!(aice.contains("\n  finally:\n    cleanup()"), "Py finally AICE:\n{aice}");
}

#[test]
fn v7_sweep_06_kotlin_destructuring_val_and_var() {
    let kt = r#"fun f(p: Pair<Int, String>): String {
    val (a, b) = p
    var (x, y) = p
    val (k: Int, v: String) = p
    return b + y + v
}
"#;
    let aice = roundtrip(LanguageId::Kotlin, "destr.kt", kt);
    assert!(aice.contains("(a, b) := p"), "Kotlin val destructure AICE:\n{aice}");
    assert!(aice.contains("(x, y) ::= p"), "Kotlin var destructure AICE:\n{aice}");
    assert!(aice.contains("(k, v) := p"), "Kotlin typed destructure AICE:\n{aice}");
    assert!(!aice.contains("p := p"), "Kotlin corrupted destructure to p := p:\n{aice}");
}

#[test]
fn v7_sweep_08_php_catch_var_and_concat_operator() {
    let php = r#"<?php
class C {
    public function f(string $a, string $b, int $n): string {
        try {
            $sum = $n + 1;
            $both = $a . $b;
            return $both . ":ok:" . $b;
        } catch (\RuntimeException $e) {
            throw new \LogicException($e->getMessage());
        } catch (\InvalidArgumentException | \DomainException $e2) {
            return $e2->getMessage();
        } catch (\Throwable) {
            return "err";
        }
    }
}
"#;
    let aice = roundtrip(LanguageId::Php, "catch_concat.php", php);
    assert!(aice.contains("$sum = $n + 1"), "PHP numeric + AICE:\n{aice}");
    assert!(aice.contains("$both = $a <> $b"), "PHP var-var concat <> AICE:\n{aice}");
    assert!(aice.contains("$both <> \":ok:\" <> $b"), "PHP concat <> AICE:\n{aice}");
    assert!(!aice.contains("$a + $b"), "PHP var concat collapsed to +:\n{aice}");
    assert!(aice.contains("catch $e: \"\\\\RuntimeException\":"), "PHP catch $e AICE:\n{aice}");
    assert!(!aice.contains("catch (): \"\\\\RuntimeException\":"), "PHP dropped $e:\n{aice}");
    assert!(
        aice.contains("catch $e2: \"\\\\InvalidArgumentException | \\\\DomainException\":"),
        "PHP multi-catch AICE:\n{aice}"
    );
    assert!(aice.contains("catch (): \"\\\\Throwable\":"), "PHP non-capturing catch AICE:\n{aice}");
}

#[test]
fn v7_sweep_09_c_local_pointer_declarators() {
    let c_src = r#"int f(const int *a) {
    const int *p = &a[0];
    int *q = 0;
    int **pp = &q;
    int x = 1, *px = &x;
    return *p + *px + (pp != 0);
}
"#;
    let aice = roundtrip(LanguageId::C, "ptr.c", c_src);
    assert!(aice.contains("p:\"const int*\" := &a[0]"), "C const int* AICE:\n{aice}");
    assert!(!aice.contains("p:int := &a[0]"), "C dropped * on p:\n{aice}");
    assert!(aice.contains("q:\"int*\" ::= 0"), "C int* AICE:\n{aice}");
    assert!(aice.contains("pp:\"int**\" ::= &q"), "C int** AICE:\n{aice}");
    assert!(aice.contains("x:int ::= 1"), "C non-ptr sibling x AICE:\n{aice}");
    assert!(aice.contains("px:\"int*\" ::= &x"), "C ptr sibling px AICE:\n{aice}");

    let cpp_src = "int g(const int* a) { const int *p = &a[0]; const int &r = a[0]; return *p + r; }\n";
    let cpp_aice = roundtrip(LanguageId::Cpp, "ptr.cpp", cpp_src);
    assert!(cpp_aice.contains("p:\"const int*\" := &a[0]"), "C++ const int* AICE:\n{cpp_aice}");
    assert!(cpp_aice.contains("r:\"const int&\" := a[0]"), "C++ const int& AICE:\n{cpp_aice}");
}

#[test]
fn v7_sweep_15_ruby_safe_navigation_operator() {
    let rb = r#"class Base
  def f(cur)
    x = cur&.to_s || 'nil'
    y = cur&.fetch(:k, 1)
    z = cur&.a&.b
    w = cur&.nil?
    e = cur&.empty?
    x
  end
end
"#;
    let aice = roundtrip(LanguageId::Ruby, "safenav.rb", rb);
    assert!(aice.contains("cur?.to_s() or \"nil\""), "Ruby &. AICE:\n{aice}");
    assert!(!aice.contains("cur.to_s()"), "Ruby downgraded &. to .:\n{aice}");
    assert!(aice.contains("cur?.fetch(:k, 1)"), "Ruby &. with args AICE:\n{aice}");
    assert!(aice.contains("cur?.a()?.b()"), "Ruby chained &. AICE:\n{aice}");
    assert!(aice.contains("w = cur?.nil?()"), "Ruby &.nil? must stay safe-nav:\n{aice}");
    assert!(aice.contains("e = cur?.empty?()"), "Ruby &.empty? must stay safe-nav:\n{aice}");
}
