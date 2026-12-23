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
        ("glob", prop_type("string")),
        ("lines", prop_type("string")),
        ("path", prop_type("string")),
        ("paths", prop_type("array")),
        ("search", prop_type("string")),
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
        ("code", prop_type("string")),
        ("delete", prop_type("boolean")),
        ("diff", prop_type("boolean")),
        ("dryRun", prop_type("boolean")),
        ("filePath", prop_type("string")),
        ("symbol", prop_type("string")),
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
- Keep each `aice_read` call to `2-4` targets (`< 8 KB`) so host caps never spill to `output.txt`.
- For `5+` targets, issue `2-4` **parallel** `aice_read` calls in the **SAME turn** (100% inline, zero paging turns).
- AICE owns output shape: `dir/` or `glob` lists files; `file` emits full AICE IR (`<=300L`) or outline+imports (`>300L`); `file:L1-L80`, `file:Symbol`, `file:outline` obey your selector; `search` adapts by hit density (`1-5` / `6-20` / `>20` files) with smart-case.
- Keys (exact): `path`, `paths` (array batch), `search` (regex), `glob` (file filter), `lines` (`\"1-80\"`), `symbol` (never `f`/`file`). Binary/outside (`../`): native read_file.

## Partial-Commit Edits (`aice_splice`)
- Batch `2-4` files in `code`: `=== file ===` + `<<<\\nold\\n===\\nnew\\n>>>` hunks, or `=== file:sym ===` / `:eof` / `:overwrite` / `:sym:delete` (`:delete --force` to truncate file).
- Keys (exact): `code` (hunks/content), `filePath` (single file), `symbol`, `delete`, `dryRun`, `diff` (never `f`/`file`/`path`).
- Write native code (active `$idiom(...)` auto-expands before the syntax firewall). Valid files commit atomically; broken files stay untouched with `ERR file:line:col` (exit `0` ok, `1` partial, `2` none).

## Gate
- Active globally by default; opt out via `aice.config.json` `{\"enabled\": false}`. Use native tools or `aice disable`/`aice enable` if disabled.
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
