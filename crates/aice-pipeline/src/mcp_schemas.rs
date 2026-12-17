use std::collections::BTreeMap;

use aice_governance::JsonValue;

fn obj(entries: Vec<(&str, JsonValue)>) -> JsonValue {
    let mut map = BTreeMap::new();
    for (k, v) in entries {
        map.insert(k.to_string(), v);
    }
    JsonValue::Object(map)
}

fn jstr(s: &str) -> JsonValue {
    JsonValue::String(s.to_string())
}

fn prop_type(ty: &str) -> JsonValue {
    obj(vec![("type", jstr(ty))])
}

fn read_input_schema() -> JsonValue {
    let read_props = obj(vec![
        ("contextLines", prop_type("integer")),
        ("depth", prop_type("integer")),
        ("ext", prop_type("string")),
        ("filesOnly", prop_type("boolean")),
        ("filesWithMatches", prop_type("boolean")),
        ("full", prop_type("boolean")),
        ("glob", prop_type("string")),
        ("json", prop_type("boolean")),
        ("lines", prop_type("string")),
        ("maxTokens", prop_type("integer")),
        ("outline", prop_type("boolean")),
        ("path", prop_type("string")),
        ("paths", prop_type("array")),
        ("raw", prop_type("boolean")),
        ("search", prop_type("string")),
        ("stats", prop_type("boolean")),
        ("symbol", prop_type("string")),
    ]);
    obj(vec![
        ("type", jstr("object")),
        ("properties", read_props),
        ("required", JsonValue::Array(Vec::new())),
    ])
}

fn splice_input_schema() -> JsonValue {
    let splice_props = obj(vec![
        ("batch", prop_type("array")),
        ("code", prop_type("string")),
        ("delete", prop_type("boolean")),
        ("diff", prop_type("boolean")),
        ("dryRun", prop_type("boolean")),
        ("edits", prop_type("array")),
        ("filePath", prop_type("string")),
        ("force", prop_type("boolean")),
        ("json", prop_type("boolean")),
        ("preserveDocs", prop_type("boolean")),
    ]);
    obj(vec![
        ("type", jstr("object")),
        ("properties", splice_props),
        ("required", JsonValue::Array(Vec::new())),
    ])
}

const AICE_READ_DESCRIPTION: &str = "Read/outline/search/find (2-4 <8KB or parallel SAME turn).";
const AICE_SPLICE_DESCRIPTION: &str = "Edit/create/delete via === file === (2-4/call): <<<>>> hunks,:sym,:eof,:overwrite.";

const MCP_INSTRUCTIONS_MD: &str = "\
# AICE MCP Server Instructions

AICE exposes strictly 2 stdio tools: `aice_read` (read/outline/search/find) and `aice_splice` (partial-commit edit/create/delete).

## Turn-First Inline Batching (`aice_read`)
- Keep EACH `aice_read` call to `2-4` targets (`<= 200` lines / `< 8 KB`) so host caps (`~10 KB`) never spill to `output.txt`.
- For `5+` files/slices, issue `2-4` **parallel** `aice_read` calls in the **SAME turn** (`~2 ms` each on persistent `aice mcp`, 100% inline, zero paging turns).
- Reads default to compact AICE IR + 4Q context (`// git:`, `// uses:`, `// used-by:`, `// also-in:`); pass `raw: true` for verbatim native lines.
- Prefer `file:Symbol`, `outline: true`, or `search` over `200+` line `:L` dumps; use `full: true` only on 1-2 files `< 8 KB`.
- Inputs: `path` (single or space-separated targets like `\"a.rs:foo b.rs:bar\"`), `paths` (array), `lines`, `search`, `outline`, `filesOnly`, `full`, `raw`.
- Binary (.png/.pdf) or outside-repo (../) paths: use native read_file.

## Partial-Commit Edits (`aice_splice`)
- Batch `2-4` files per `aice_splice` call using `=== file ===` + minimal `<<<\\nold\\n===\\nnew\\n>>>` hunks, or `=== file:sym ===` / `:eof` / `:overwrite`.
- Write native code (active `$idiom(...)` calls auto-expand before the syntax firewall). Valid files commit atomically; broken files stay untouched with `ERR file:line:col` context (exit `0` ok, `1` partial, `2` none).

## Gate
- Enforced via `aice.config.json` (do not read it first); use native tools or `aice disable`/`aice enable` if disabled.
";

pub fn build_tools_list_result() -> JsonValue {
    let read_tool = obj(vec![
        ("name", jstr("aice_read")),
        ("description", jstr(AICE_READ_DESCRIPTION)),
        ("inputSchema", read_input_schema()),
    ]);
    let splice_tool = obj(vec![
        ("name", jstr("aice_splice")),
        ("description", jstr(AICE_SPLICE_DESCRIPTION)),
        ("inputSchema", splice_input_schema()),
    ]);
    obj(vec![("tools", JsonValue::Array(vec![read_tool, splice_tool]))])
}

fn schema_doc(name: &str, description: &str, schema: JsonValue) -> JsonValue {
    obj(vec![
        ("name", jstr(name)),
        ("description", jstr(description)),
        ("inputSchema", schema.clone()),
        ("parameters", schema),
        ("version", jstr(env!("CARGO_PKG_VERSION"))),
    ])
}

pub fn render_mcp_schema_files() -> Vec<(&'static str, String)> {
    let read_doc = schema_doc("aice_read", AICE_READ_DESCRIPTION, read_input_schema());
    let splice_doc = schema_doc("aice_splice", AICE_SPLICE_DESCRIPTION, splice_input_schema());
    let tools_doc = obj(vec![
        ("server", jstr("aice")),
        ("version", jstr(env!("CARGO_PKG_VERSION"))),
        ("tools", JsonValue::Array(vec![read_doc.clone(), splice_doc.clone()])),
    ]);
    vec![
        ("aice_read.json", format!("{}\n", read_doc.to_pretty_string())),
        ("aice_splice.json", format!("{}\n", splice_doc.to_pretty_string())),
        ("tools.json", format!("{}\n", tools_doc.to_pretty_string())),
        ("instructions.md", MCP_INSTRUCTIONS_MD.to_string()),
    ]
}
