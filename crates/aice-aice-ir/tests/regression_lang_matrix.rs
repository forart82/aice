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
fn c1_ts_tsx_js_regressions() {
    let tsx = "export function UserCard({ title, count, active = false }: CardProps) {\n  return <button onClick={() => setLikes(likes + 1)}>{active ? \"Active\" : \"Idle\"} ({likes})</button>;\n}\n";
    let aice_tsx = roundtrip(LanguageId::Tsx, "card.tsx", tsx);
    assert!(aice_tsx.contains("Active") && aice_tsx.contains("likes"), "TSX lost children:\n{aice_tsx}");

    let ts = "export type Result<T, E = Error> = T | E;\nexport async function fetchPair<T>({ id, retry = 3 }: { id: string; retry?: number }, fnMap: (x: string) => Promise<T>): Promise<Result<T, Error>> {\n  return fnMap(id);\n}\nexport const add = (a: number = 1, b: number = 2) => a + b;\nexport class Greeter {\n  greet() {\n    return \"private key\";\n  }\n}\n";
    let aice_ts = roundtrip(LanguageId::TypeScript, "mod.ts", ts);
    assert!(aice_ts.contains("a: num = 1"), "TS arrow lost READ-02 num/default:\n{aice_ts}");
    assert!(!aice_ts.contains("priv fn greet"), "TS body string triggered priv:\n{aice_ts}");

    let js = "export class TokenScanner {\n  #pos = 0;\n  rest(input) {\n    return input.slice(this.#pos);\n  }\n}\n";
    let _ = roundtrip(LanguageId::JavaScript, "scan.js", js);

    let tsx_min = "export const El = () => <div data-id=\"1\" disabled/>;\n";
    let aice_min = roundtrip(LanguageId::Tsx, "el.tsx", tsx_min);
    assert!(!aice_min.contains("<div"), "TSX leaked raw <div into AICE:\n{aice_min}");

    let tsx_tern = "export function List({ items }: { items: string[] }) {\n  return <div>{items.length > 0 ? <span>{items.length}</span> : null}</div>;\n}\n";
    let aice_tern = roundtrip(LanguageId::Tsx, "list.tsx", tsx_tern);
    assert!(!aice_tern.contains("<span>"), "TSX ternary leaked raw JSX:\n{aice_tern}");

    let ts_try_closure = "export function f(x: number): number {\n  const g = (a: number) => {\n    try {\n      return a;\n    } catch (e) {\n      return 0;\n    }\n  };\n  return g(x);\n}\n";
    let _ = roundtrip(LanguageId::TypeScript, "try_cl.ts", ts_try_closure);
}

#[test]
fn c2_rust_go_kotlin_regressions() {
    let rs = "#[derive(Debug)]\npub enum Frame {\n  Ping,\n  Data { seq: u64 },\n}\npub struct Empty;\nimpl Empty {\n  pub fn ping(&self) -> i64 { 1 }\n}\nstruct PrivEmpty;\nimpl PrivEmpty {\n  fn pong(&mut self) -> i64 { 2 }\n}\npub struct Bag { pub items: Vec<i64> }\nimpl Bag {\n  pub fn push_it(&mut self, v: &mut i64) { *v += 1; }\n  pub fn total(&self) -> i64 {\n    let mut s = 0;\n    for x in &self.items {\n      if *x > 0 { s += *x; } else { s += 1; }\n    }\n    return s;\n  }\n}\npub trait Codec {\n  fn encode(&self) -> Vec<u8>;\n}\npub fn double_val(v: i64) -> i64 {\n  return v * 2;\n}\npub fn describe(f: Frame, xs: Vec<i64>) -> i64 {\n  let mut acc = 0;\n  for x in xs {\n    if x > 0 { acc += x; } else { acc += 1; }\n  }\n  while acc > 10 { acc -= 2; }\n  match f {\n    Frame::Ping => 1,\n    Frame::Data { seq, .. } if *seq > 0 => *seq as i64,\n    _ => acc,\n  }\n}\n";
    let _aice_rs = roundtrip(LanguageId::Rust, "lib.rs", rs);

    let rs_immut = "pub fn deref_ref(x: &i64) -> i64 {\n  let p = &*x;\n  *p\n}\n";
    let aice_immut = roundtrip(LanguageId::Rust, "immut.rs", rs_immut);
    assert!(aice_immut.contains("p :=") && !aice_immut.contains("p ::="), "Rust immutable let marked mut:\n{aice_immut}");

    let go = "package pool\ntype Empty struct{}\nfunc (e *Empty) Ping() int { return 1 }\ntype Runner interface {\n  Run(id string) error\n}\nfunc SumTo(n int) int {\n  acc := 0\n  for i := 0; i < n; i++ {\n    acc += i\n  }\n  return acc\n}\nfunc Classify(items []int, flag bool) int {\n  acc := 0\n  if flag {\n    for _, x := range items {\n      acc += x\n    }\n  } else if len(items) == 0 {\n    return 0\n  } else {\n    return 1\n  }\n  return acc\n}\nfunc (p *Pool) Next(ctx context.Context) (int, bool) {\n  select {\n  case v := <-p.jobs:\n    return v, true\n  case <-ctx.Done():\n    return 0, false\n  }\n}\n";
    let _ = roundtrip(LanguageId::Go, "pool.go", go);

    let go_cont = "package p\nfunc sumOdd(n int) int {\n  acc := 0\n  for i := 0; i < n; i++ {\n    if i%2 == 0 {\n      continue\n    }\n    acc += i\n  }\n  return acc\n}\n";
    let _ = roundtrip(LanguageId::Go, "sum_odd.go", go_cont);

    let kt = "fun describeStatus(code: Int): String {\n  return when (code) {\n    200 -> \"ok\"\n    404 -> \"missing\"\n    else -> \"error\"\n  }\n}\nfun classify(n: Int): String {\n  return when {\n    n < 0 -> \"neg\"\n    n == 0 -> \"zero\"\n    else -> \"pos\"\n  }\n}\nfun route(code: Int, x: Any): String {\n  when (code) {\n    200, 201 -> println(\"ok\")\n    else -> println(\"bad\")\n  }\n  when (x) {\n    is Int -> println(\"int\")\n    !is String -> println(\"notstr\")\n    else -> println(\"str\")\n  }\n  return when (code) {\n    in 200..299 -> \"2xx\"\n    !in 1..10 -> \"out\"\n    404 -> {\n      val msg = \"missing\"\n      msg\n    }\n    else -> \"other\"\n  }\n}\n";
    let aice_kt = roundtrip(LanguageId::Kotlin, "status.kt", kt);
    assert!(!aice_kt.contains("val msg ="), "Kotlin leaked raw val in when block:\n{aice_kt}");
}

#[test]
fn c3_c_cpp_csharp_java_regressions() {
    let c_src = "int validate_header(const PacketHeader* hdr) {\n  if (!hdr) { return -1; }\n  return 0;\n}\n";
    let aice_c = roundtrip(LanguageId::C, "hdr.c", c_src);
    assert!(!aice_c.contains("(* "), "C leaked * into param name:\n{aice_c}");

    let cpp_src = "#include <vector>\nenum class Mode { Fast, Safe };\nnamespace math {\ntemplate <typename T>\nclass Box {\npublic:\n  template <typename U>\n  U cast(T v) { return v; }\n  int sum(const std::vector<int>& items) {\n    int acc = 0;\n    try {\n      for (const auto& x : items) { acc += x; }\n    } catch (int e) {\n      return -e;\n    } catch (...) {\n      return -2;\n    }\n    return acc;\n  }\n};\n}\n";
    let _ = roundtrip(LanguageId::Cpp, "box.cpp", cpp_src);

    let cs_expr = "class A {\n  int F(int x) => x + 1;\n  int P => 42;\n}\n";
    let _ = roundtrip(LanguageId::CSharp, "expr.cs", cs_expr);

    let cs_src = "namespace App.Ledger {\npublic enum Status { Active, Pending }\npublic interface IRepo { int Count(); }\npublic record Entry(string Id, decimal Amount);\npublic class Svc {\n  public async Task<int> ComputeAsync(int raw, int[] xs) {\n    int acc = 0;\n    foreach (var x in xs) {\n      if (x > 0) { acc += x; } else { acc += 2; }\n    }\n    return acc;\n  }\n}\n}\n";
    let _ = roundtrip(LanguageId::CSharp, "ledger.cs", cs_src);

    let java_src = "package p;\npublic enum Status { ACTIVE, PENDING }\npublic interface Repo { int count(); }\npublic class Svc {\n  public int sum(int[] xs) {\n    int acc = 0;\n    for (int x : xs) {\n      if (x > 0) { acc += x; } else { acc += 2; }\n    }\n    return acc;\n  }\n}\n";
    let _ = roundtrip(LanguageId::Java, "Svc.java", java_src);
}

#[test]
fn c4_dart_ruby_php_toml_twig_graphql_regressions() {
    let dart_src = "int add(int a, [int b = 1]) { return a + b; }\nint add2(int a, int b = 1) { return a + b; }\nvoid greet({required String name, int count = 0}) { print(name); }\nint demo(int x) {\n  var g = (int b) => b + 1;\n  return g(x);\n}\nvoid bind({required void Function(int) onTap, List<int> xs = const []}) { onTap(0); }\nclass Config {\n  final String host;\n  final int port;\n  const Config({required this.host, this.port = 8080});\n}\nclass Foo {\n  final int x;\n  Foo(this.x);\n  int getX() { return x; }\n}\n";
    let _ = roundtrip(LanguageId::Dart, "foo.dart", dart_src);

    let rb_src = "def send_alert(user, msg)\n  unless user.nil?\n    puts \"Alert for #{user}: #{msg}\"\n  end\nend\ndef classify(n)\n  case\n  when n < 0\n    \"neg\"\n  when n == 0\n    \"zero\"\n  else\n    \"pos\"\n  end\nend\nclass Job\n  def total\n    @amount + @tax\n  end\n  def run(items, n)\n    @n = n\n    @amount = 10\n    @tax = 2\n    items.each { |x| puts x }\n    for x in items\n      puts x\n    end\n    begin\n      while @n > 0\n        @n -= 1\n      end\n    rescue ArgumentError, TypeError => e\n      return -1\n    ensure\n      puts \"done\"\n    end\n    case n\n    when 0\n      return @amount + @tax\n    else\n      return @n\n    end\n  end\nend\n";
    let aice_rb = roundtrip(LanguageId::Ruby, "alert.rb", rb_src);
    assert!(!aice_rb.contains("in in items"), "Ruby doubled 'in':\n{aice_rb}");

    let php_src = "<?php\ndeclare(strict_types=1);\nnamespace App\\Billing;\nclass OrderService {\n  public function total(array $items): int {\n    $acc = 0;\n    foreach ($items as $x) { $acc += $x; }\n    return count($items) + $acc;\n  }\n}\n";
    let _ = roundtrip(LanguageId::Php, "order.php", php_src);

    let toml_src = "[package]\nname = \"demo\"\n\n[dependencies]\nserde = { version = \"1.0\", features = [\"derive\"] }\n";
    let _ = roundtrip(LanguageId::Toml, "Cargo.toml", toml_src);

    let twig_src = "{# multi\nline comment #}\n{% if ok %}Hello{% else %}Bye{% endif %}";
    let _ = roundtrip(LanguageId::Twig, "msg.twig", twig_src);

    let gql_src = "scalar DateTime\nenum Status { OPEN CLOSED }\ninterface Node { id: ID! }\ninterface Entity { createdAt: DateTime! }\ntype User implements Node & Entity { id: ID! createdAt: DateTime! name: String! }\ninput CreateTicketInput { title: String! }\n";
    let _aice_gql = roundtrip(LanguageId::GraphQl, "schema.graphql", gql_src);

    let pg_trig = "CREATE TRIGGER tr_audit AFTER UPDATE ON ledger FOR EACH ROW EXECUTE FUNCTION audit_balance_change();\n";
    let aice_pg = roundtrip(LanguageId::PostgreSql, "trig.sql", pg_trig);
    assert!(!aice_pg.contains("proc \"postgresql\" fn"), "PG trigger misclassified as fn:\n{aice_pg}");

    let tsql_proc = "CREATE PROCEDURE dbo.usp_SyncLedger AS BEGIN SELECT TOP (10) id FROM ledger; END\n";
    let aice_tsql = roundtrip(LanguageId::TSql, "proc.sql", tsql_proc);
    assert!(!aice_tsql.contains("(\"10\")"), "TSQL extracted TOP(10) as param:\n{aice_tsql}");

    let mysql_proc = "DELIMITER //\nCREATE PROCEDURE p(IN p_total DECIMAL(10,2), OUT p_ok INT)\nBEGIN\n  SET p_ok = 1;\nEND //\nDELIMITER ;\n";
    let aice_mysql = roundtrip(LanguageId::MySql, "proc.sql", mysql_proc);
    assert!(aice_mysql.contains("DECIMAL(10,2)"), "MySQL truncated DECIMAL(10,2):\n{aice_mysql}");

    let mysql_no_delim = "CREATE PROCEDURE add_item(IN p_id INT, IN p_amt DECIMAL(10,2))\nBEGIN\n  INSERT INTO items(id, amt) VALUES (p_id, p_amt);\nEND;\n";
    let aice_nd = roundtrip(LanguageId::MySql, "proc2.sql", mysql_no_delim);
    assert!(!aice_nd.contains("ddl: \"END\""), "MySQL split BEGIN..END without DELIMITER:\n{aice_nd}");

    let mysql_trig = "CREATE TRIGGER audit_ins AFTER INSERT ON items\nFOR EACH ROW\nBEGIN\n  INSERT INTO audit_log(item_id) VALUES (NEW.id);\nEND;\n";
    let _ = roundtrip(LanguageId::MySql, "trig.sql", mysql_trig);
}

#[test]
fn c5_iter5_blocking_and_polish_regressions() {
    // Item 1b: Go switch + 3-part for + continue
    let go_sw = "package p\nfunc f(mode int) int {\n  acc := 0\n  switch mode {\n  case 1:\n    for i := 0; i < 3; i++ {\n      if i == 1 {\n        continue\n      }\n      acc += i\n    }\n  }\n  return acc\n}\n";
    let _ = roundtrip(LanguageId::Go, "sw.go", go_sw);

    // Item 3 & 8: Kotlin until range, collection in/!in, and if_expression inside when
    let kt_adv = "fun routeAdv(code: Int, ok: Boolean, validSet: Set<Int>): String {\n  when (code) {\n    !in 1 until 10 -> println(\"a\")\n    in validSet -> println(\"b\")\n    else -> println(\"c\")\n  }\n  return when (code) {\n    200, 201 -> if (ok) \"ok\" else \"wait\"\n    else -> \"err\"\n  }\n}\n";
    let aice_kt_adv = roundtrip(LanguageId::Kotlin, "adv.kt", kt_adv);
    assert!(aice_kt_adv.contains("!in 1..10"), "Kotlin !in until lost exclusive bound:\n{aice_kt_adv}");
    assert!(aice_kt_adv.contains("code in validSet"), "Kotlin collection in lost:\n{aice_kt_adv}");
    assert!(aice_kt_adv.contains("ok ? \"ok\" : \"wait\""), "Kotlin if_expression leaked raw:\n{aice_kt_adv}");

    // Re-parse Kotlin collection `in` + `is List<String>` AICE IR
    let reparsed_kt = parse_aice(&aice_kt_adv).unwrap();
    assert!(!print_aice(&reparsed_kt).is_empty());

    // Item 4: Ruby 1..5 vs 6...10, multi-cond subjectless when, rescue Foo::Bar => e, indented do..end
    let rb_adv = "def rng(x, n, items)\n  case x\n  when 1..5\n    \"low\"\n  when 6...10\n    \"mid\"\n  else\n    \"high\"\n  end\n  case\n  when n < 0, n > 100\n    \"out\"\n  else\n    \"ok\"\n  end\n  items.each do |it|\n    puts it\n    y = it + 1\n  end\n  begin\n    raise \"boom\"\n  rescue Foo::Bar => e\n    return -1\n  end\nend\n";
    let aice_rb_adv = roundtrip(LanguageId::Ruby, "adv.rb", rb_adv);
    assert!(aice_rb_adv.contains("in 1..=5") && aice_rb_adv.contains("in 6..10"), "Ruby ranges mis-mapped:\n{aice_rb_adv}");

    // Item 7: Dart typed list_literal const <int>[] & <int>[1, 2]
    let dart_adv = "class Calc {\n  void bind({List<int> ys = const <int>[]}) {\n    var xs = <int>[1, 2];\n  }\n}\n";
    let aice_dart_adv = roundtrip(LanguageId::Dart, "calc.dart", dart_adv);
    assert!(!aice_dart_adv.contains("<int>"), "Dart typed list leaked <int>:\n{aice_dart_adv}");

    // Minor polish: C# void & constructor => expressions
    let cs_void = "class Logger {\n  int _x;\n  public Logger(int x) => _x = x;\n  public void Log(string s) => Console.WriteLine(s);\n}\n";
    let _ = roundtrip(LanguageId::CSharp, "log.cs", cs_void);
}
