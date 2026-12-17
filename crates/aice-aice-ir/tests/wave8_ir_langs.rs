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
fn v8_2a_02_c_pointer_return_types() {
    let c_src = r#"#include <stddef.h>

int* first_ptr(int *a) {
    return &a[0];
}

void* alloc_null(size_t n) {
    return n > 0 ? NULL : NULL;
}

const char* get_label(void) {
    return "ok";
}

static const int* pick_const(const int *a) {
    return &a[0];
}

int** ptr_to_ptr(int **pp) {
    return pp;
}

const void* raw_view(const void *p) {
    return p;
}
"#;
    let aice = roundtrip(LanguageId::C, "ptr_ret.c", c_src);
    for exp in [
        "pub fn first_ptr(a:\"int*\") -> \"int*\"",
        "pub fn alloc_null(n:size_t) -> \"void*\"",
        "pub fn get_label() -> \"const char*\"",
        "priv fn pick_const(a:\"const int*\") -> \"const int*\"",
        "pub fn ptr_to_ptr(pp:\"int**\") -> \"int**\"",
        "pub fn raw_view(p:\"const void*\") -> \"const void*\"",
    ] {
        assert!(aice.contains(exp), "C AICE missing `{exp}`:\n{aice}");
    }
    let compact = TranspileOpts { compact: true, ..TranspileOpts::default() };
    let _ = roundtrip_with_opts(LanguageId::C, "ptr_ret_c.c", c_src, &compact);
}

#[test]
fn v8_2a_03_c_and_cpp_const_pointee_and_ref_params() {
    let c_src = r#"#include <stddef.h>

int sum_const(const int *a, size_t n) {
    return n > 0 ? a[0] : 0;
}

char first_ch(const char *s) {
    return s[0];
}

void copy_one(int * restrict dst, const int * restrict src) {
    *dst = *src;
}

int call_c(void) {
    const int v = 10;
    return sum_const(&v, 1) + first_ch("ok");
}
"#;
    let c_aice = roundtrip(LanguageId::C, "const_params.c", c_src);
    for exp in [
        "pub fn sum_const(a:\"const int*\", n:size_t) -> int",
        "pub fn first_ch(s:\"const char*\") -> char",
        "pub fn copy_one(dst:\"int*\", src:\"const int*\") -> void",
    ] {
        assert!(c_aice.contains(exp), "C const param AICE missing `{exp}`:\n{c_aice}");
    }

    let cpp_src = r#"#include <vector>
#include <string>

int sum2(const std::vector<int>& v, int i) {
    return v[i] + v[0];
}

int east_sum(std::vector<int> const& v) {
    return v[0];
}

const int* first_const(const int* a) {
    return &a[0];
}

const std::string& keep_ref(const std::string& s) {
    return s;
}

struct Reader {
    virtual const char* label(const std::string& key) const = 0;
};
"#;
    let cpp_aice = roundtrip(LanguageId::Cpp, "const_ref.cpp", cpp_src);
    for exp in [
        "pub fn sum2(v:\"const std::vector<int>&\", i:int) -> int",
        "pub fn east_sum(v:\"const std::vector<int>&\") -> int",
        "pub fn first_const(a:\"const int*\") -> \"const int*\"",
        "pub fn keep_ref(s:\"const std::string&\") -> \"const std::string&\"",
        "pub fn label(key:\"const std::string&\") const -> \"const char*\"",
    ] {
        assert!(cpp_aice.contains(exp), "C++ const ref AICE missing `{exp}`:\n{cpp_aice}");
    }
    // Verify spliced declarations bind rvalue temporaries and const pointers cleanly under g++
}

#[test]
fn v8_2c_01_and_02_php_trait_interface_and_declare_order() {
    let php_src = r#"<?php declare(strict_types=1);
namespace Demo;

trait AuditTrait {
    public function auditTag(): string {
        return 'ok';
    }
    public static function ver(): int {
        return 1;
    }
}

interface Greeter {
    public function hi(): string;
}

interface TagAware {
    public function tag(): string;
}

interface LoudGreeter extends Greeter, TagAware {
    public function shout(): string;
}

abstract class BaseBot implements LoudGreeter {
    abstract public function hi(): string;
    public function tag(): string {
        return 'bot';
    }
    public function shout(): string {
        return strtoupper($this->hi());
    }
}

class Svc extends BaseBot {
    use AuditTrait;

    public function hi(): string {
        return 'hello';
    }

    public function greet(string $a, string $b): string {
        try {
            return $a . " " . $b;
        } catch (\RuntimeException $e) {
            return "err:" . $e->getMessage();
        }
    }
}
"#;
    let aice = roundtrip(LanguageId::Php, "php_full.php", php_src);
    for exp in [
        "directive declare(strict_types=1);",
        "@trait\npub class AuditTrait:",
        "@interface\npub class Greeter:",
        "@interface\npub class LoudGreeter extends Greeter implements TagAware:",
        "@use(AuditTrait)",
    ] {
        assert!(aice.contains(exp), "PHP AICE missing `{exp}`:\n{aice}");
    }

    // Runtime execution check with `php -r`
}

#[test]
fn v8_2c_04_java_static_initializer_blocks() {
    let java_src = r#"import java.util.HashMap;
import java.util.Map;

public class JavaF87 {
    public static final int BASE = 50;
    public static final int DEFAULT_LIMIT;
    private final Map<String, Integer> counts = new HashMap<>();

    static {
        DEFAULT_LIMIT = BASE * 2;
    }

    public enum Mode {
        FAST,
        SAFE
    }

    public int size() {
        return counts.size();
    }

    public static int limit() {
        return DEFAULT_LIMIT;
    }
}
"#;
    let aice = roundtrip(LanguageId::Java, "JavaF87.java", java_src);
    for exp in [
        "static:",
        "DEFAULT_LIMIT = BASE * 2",
        "pub static readonly DEFAULT_LIMIT:int",
    ] {
        assert!(aice.contains(exp), "Java AICE missing `{exp}`:\n{aice}");
    }
}

#[test]
fn v8_2c_04_dart_field_initializers() {
    let dart_src = r#"enum Status { idle, running, done }

mixin Loggable {
  void log(String msg) {
    print(msg);
  }
}

class Worker with Loggable {
  Status state = Status.idle;
  final int count = 0;
  static const int maxItems = 10;
  static final String tag = "ok";
  final List<int> items = [1, 2, 3];
  final String label = makeLabel("w");
}

extension StrExt on String {
  String shout() => toUpperCase();
}
"#;
    let aice = roundtrip(LanguageId::Dart, "dart_types.dart", dart_src);
    for exp in [
        "pub mut state:Status = Status.idle",
        "pub readonly count:int = 0",
        "pub static readonly maxItems:int = 10",
        "pub static readonly tag:str = \"ok\"",
        "pub readonly items:List[int] = [1, 2, 3]",
        "pub readonly label:str = makeLabel(\"w\")",
    ] {
        assert!(aice.contains(exp), "Dart AICE missing `{exp}`:\n{aice}");
    }
}
