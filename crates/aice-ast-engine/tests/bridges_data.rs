use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use aice_ast_engine::EngineRegistry;
use aice_ast_engine::dep_graph::{FileDepInput, find_workspace_callers, find_workspace_uses};
use aice_ast_engine::dep_resolve::{ResolveOutcome, WorkspaceIndex, resolve_dep_edge};
use aice_lang_registry::{AdapterLookup, DepKind, detect_language};

fn temp_dir(tag: &str) -> PathBuf {
    let ns = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let dir = std::env::temp_dir().join(format!("aice_data_br_{tag}_{}_{ns}", std::process::id()));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn write_file(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, content).unwrap();
}

fn parse_workspace(root: &Path, rels: &[&str]) -> Vec<FileDepInput> {
    let reg = EngineRegistry::new();
    rels.iter()
        .map(|rel| {
            let abs = root.join(rel);
            let src = fs::read_to_string(&abs).unwrap();
            let lang = detect_language(&abs, &src);
            let adapter = reg.adapter(lang).expect("adapter");
            let tree = adapter.parse_cst(&src).expect("parse_cst");
            FileDepInput {
                path: (*rel).to_string(),
                lang,
                symbols: adapter.extract_symbols(&tree, &src),
                edges: adapter.extract_dependencies(&tree, &src),
            }
        })
        .collect()
}

#[test]
fn prisma_sql_graphql_bridges_and_relaxed_type_ref_with_imports() {
    let dir = temp_dir("data");

    write_file(
        &dir,
        "prisma/schema.prisma",
        r#"datasource db {
  provider = "postgresql"
  url      = env("DATABASE_URL")
}

model OrderItem {
  id    Int @id
  total Int
  @@map("order_items")
}
"#,
    );

    write_file(
        &dir,
        "db/schema.sql",
        r#"CREATE TABLE invoices (
  id INT PRIMARY KEY,
  amount INT NOT NULL
);
"#,
    );

    write_file(
        &dir,
        "db/report.sql",
        "SELECT i.id, i.amount FROM invoices i;\n",
    );

    write_file(
        &dir,
        "graphql/schema.graphql",
        r#"type Invoice {
  id: ID!
  amount: Int!
}

input CreateInvoiceInput {
  amount: Int!
}

fragment InvoiceFields on Invoice {
  id
  amount
}
"#,
    );

    write_file(
        &dir,
        "src/util.ts",
        "export function fmt(n: number): string { return String(n); }\n",
    );

    // Note: this TS file HAS an `import` edge AND references Prisma/SQL/GraphQL + TypeRef `OrderItem`!
    write_file(
        &dir,
        "src/orders.ts",
        r#"import { fmt } from './util';

// prisma.fakeModel.findMany() must be ignored in comments
export async function loadAll(prisma: any, db: any, item: OrderItem) {
  const rows = await prisma.orderItem.findMany();
  const raw = await prisma.$queryRaw`SELECT id FROM order_items WHERE total > 0`;
  const inv = await db.query("SELECT id FROM invoices WHERE amount > 0");
  const q = gql`query GetInv($input: CreateInvoiceInput!) { ...InvoiceFields }`;
  return fmt(rows.length + raw.length + inv.length + q.length + item.id);
}
"#,
    );

    write_file(
        &dir,
        "public/index.html",
        "<!doctype html><html><head><script src=\"../src/util.ts\"></script></head><body></body></html>\n",
    );

    let ws = parse_workspace(
        &dir,
        &[
            "prisma/schema.prisma",
            "db/schema.sql",
            "db/report.sql",
            "graphql/schema.graphql",
            "src/util.ts",
            "src/orders.ts",
            "public/index.html",
        ],
    );
    let idx = WorkspaceIndex::build(&ws, &dir);
    let orders = &ws[5];

    // 1. Prisma client call detected & resolved (commented fakeModel ignored)
    assert!(
        !orders.edges.iter().any(|e| e.target.eq_ignore_ascii_case("fakeModel")),
        "commented prisma call leaked into edges: {:?}",
        orders.edges
    );
    let p_edge = orders
        .edges
        .iter()
        .find(|e| e.kind == DepKind::SchemaQuery && e.bridge_tool == Some("prisma-client") && e.target == "orderItem")
        .expect("prisma.orderItem.findMany edge");
    assert_eq!(
        resolve_dep_edge(5, orders, p_edge, &idx, &dir),
        ResolveOutcome::WorkspaceFile("prisma/schema.prisma".into())
    );

    // 2. Prisma @@map("order_items") links $queryRaw SQL directly to prisma/schema.prisma
    let raw_edge = orders
        .edges
        .iter()
        .find(|e| e.kind == DepKind::SchemaQuery && e.bridge_tool == Some("sql-query") && e.target == "order_items")
        .expect("sql order_items edge");
    assert_eq!(
        resolve_dep_edge(5, orders, raw_edge, &idx, &dir),
        ResolveOutcome::WorkspaceFile("prisma/schema.prisma".into())
    );

    // 3. db.query("SELECT ... FROM invoices") links to db/schema.sql
    let sql_edge = orders
        .edges
        .iter()
        .find(|e| e.kind == DepKind::SchemaQuery && e.bridge_tool == Some("sql-query") && e.target == "invoices")
        .expect("sql invoices edge");
    assert_eq!(
        resolve_dep_edge(5, orders, sql_edge, &idx, &dir),
        ResolveOutcome::WorkspaceFile("db/schema.sql".into())
    );

    // 4. gql`...` links to graphql/schema.graphql
    let gql_edge = orders
        .edges
        .iter()
        .find(|e| e.kind == DepKind::SchemaQuery && e.bridge_tool == Some("graphql") && e.target == "CreateInvoiceInput")
        .expect("gql CreateInvoiceInput edge");
    assert_eq!(
        resolve_dep_edge(5, orders, gql_edge, &idx, &dir),
        ResolveOutcome::WorkspaceFile("graphql/schema.graphql".into())
    );

    // 5. Relaxed resolve_type_ref: src/orders.ts HAS Import edges, yet OrderItem TypeRef resolves to prisma/schema.prisma!
    let type_edge = orders
        .edges
        .iter()
        .find(|e| e.kind == DepKind::TypeRef && e.target == "OrderItem")
        .expect("OrderItem TypeRef edge");
    assert_eq!(
        resolve_dep_edge(5, orders, type_edge, &idx, &dir),
        ResolveOutcome::WorkspaceFile("prisma/schema.prisma".into())
    );

    // 6. Callers for Prisma, SQL, GraphQL, and HTML
    let prisma_callers = find_workspace_callers("prisma/schema.prisma", Some("OrderItem"), &ws, &dir);
    assert!(
        prisma_callers.iter().any(|c| c.caller_path == "src/orders.ts" && c.bridge_tool == Some("prisma-client")),
        "missing prisma caller: {prisma_callers:?}"
    );
    let sql_callers = find_workspace_callers("db/schema.sql", Some("invoices"), &ws, &dir);
    assert!(
        sql_callers.iter().any(|c| c.caller_path == "src/orders.ts" && c.bridge_tool == Some("sql-query")),
        "missing TS sql caller: {sql_callers:?}"
    );
    assert!(
        sql_callers.iter().any(|c| c.caller_path == "db/report.sql" && c.call_lines.contains(&1)),
        "missing SQL->SQL caller: {sql_callers:?}"
    );
    let gql_callers = find_workspace_callers("graphql/schema.graphql", None, &ws, &dir);
    assert!(
        gql_callers.iter().any(|c| c.caller_path == "src/orders.ts" && c.bridge_tool == Some("graphql")),
        "missing gql caller: {gql_callers:?}"
    );
    let html_callers = find_workspace_callers("src/util.ts", None, &ws, &dir);
    assert!(
        html_callers.iter().any(|c| c.caller_path == "public/index.html" && c.call_lines.contains(&1)),
        "missing HTML script caller: {html_callers:?}"
    );

    // 7. Forward uses check
    let uses = find_workspace_uses("src/orders.ts", &ws, &dir);
    assert!(uses.iter().any(|u| u.target_path == "prisma/schema.prisma"));
    assert!(uses.iter().any(|u| u.target_path == "db/schema.sql"));
    assert!(uses.iter().any(|u| u.target_path == "graphql/schema.graphql"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn data_bridges_adversarial_ambiguous_schema_and_non_sql_strings() {
    let dir = temp_dir("adv_data");
    write_file(&dir, "db/a.sql", "CREATE TABLE dup_tbl (id INT PRIMARY KEY);\n");
    write_file(&dir, "db/b.sql", "CREATE TABLE dup_tbl (id INT PRIMARY KEY);\n");
    write_file(
        &dir,
        "src/app.ts",
        r#"import { x } from './other';

export function check(log: any, refVal: dup_tbl) {
  // db.query("SELECT * FROM dup_tbl")
  log.info("SELECT * FROM dup_tbl");
  return [x, refVal];
}
"#,
    );
    write_file(&dir, "src/other.ts", "export const x = 1;\n");

    let ws = parse_workspace(&dir, &["db/a.sql", "db/b.sql", "src/app.ts", "src/other.ts"]);
    let idx = WorkspaceIndex::build(&ws, &dir);
    let app = &ws[2];

    // log.info("SELECT ...") is NOT a SQL query call -> must NOT emit SchemaQuery
    assert!(
        app.edges.iter().all(|e| e.kind != DepKind::SchemaQuery),
        "non-SQL log.info falsely emitted SchemaQuery: {:?}",
        app.edges
    );

    // Ambiguous schema definer across 2 files -> relaxed resolve_type_ref must NOT guess arbitrarily
    let ty = app
        .edges
        .iter()
        .find(|e| e.kind == DepKind::TypeRef && e.target == "dup_tbl")
        .expect("dup_tbl TypeRef");
    assert_eq!(
        resolve_dep_edge(2, app, ty, &idx, &dir),
        ResolveOutcome::ExternalPackage
    );

    let _ = fs::remove_dir_all(&dir);
}
