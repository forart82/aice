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

fn prop_array(item_ty: &str) -> JsonValue {
    obj(vec![("type", jstr("array")), ("items", prop_type(item_ty))])
}

fn read_input_schema() -> JsonValue {
    let read_props = obj(vec![
        ("path", prop_type("string")),
        ("paths", prop_array("string")),
        ("search", prop_type("string")),
        ("filesOnly", prop_type("boolean")),
        ("outline", prop_type("boolean")),
        ("full", prop_type("boolean")),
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
        ("filePath", prop_type("string")),
        ("force", prop_type("boolean")),
    ]);
    obj(vec![
        ("type", jstr("object")),
        ("properties", splice_props),
        ("required", JsonValue::Array(Vec::new())),
    ])
}

const AICE_READ_DESCRIPTION: &str = "Read files/symbols/:L, outline, search, or file list. Batch 2-4 targets (<8KB) in path/paths; for 5+, call parallel aice_read in the SAME turn.";
const AICE_SPLICE_DESCRIPTION: &str = "Atomic multi-file create/edit/delete via one === file === code stream. Prefer minimal <<<\\nold\\n===\\nnew\\n>>> hunks for partial edits; use === file:sym === or :eof for full symbol/append; --force if >25L overwrite.";

const MCP_INSTRUCTIONS_MD: &str = "\
# AICE MCP Server Instructions

AICE exposes strictly 2 stdio tools: `aice_read` (read/outline/search/find) and `aice_splice` (atomic create/edit/delete).

## Zero-Turn Inline Batching (`aice_read`)
- Keep EACH `aice_read` call to `2-4` targets (`<= 200` lines / `< 8 KB`) so host tool-output caps (`~10 KB`) never spill to `output.txt`.
- For `5+` files/slices, issue `2-4` **parallel** `aice_read` calls in the **SAME turn** (`~2 ms` each on persistent `aice mcp`, 100% inline, zero paging turns). Never loop 1-by-1 across turns or cram 5+ slices into one `> 10 KB` call.
- Prefer `file:Symbol`, `outline: true`, or `search` over `200+` line `:L` dumps; use `full: true` only on 1-2 files `< 8 KB`.
- Inputs: `path` (single or space-separated targets like `\"a.rs:foo b.rs:bar\"`), `paths` (array), `symbol`, `search`, `outline`, `filesOnly`, `depth`, `maxTokens`.

## Atomic Multi-File Edits (`aice_splice`)
- Batch multi-file edits into ONE `aice_splice` call using `=== file ===` + minimal `<<<\\nold\\n===\\nnew\\n>>>` hunks for partial edits, `=== file:sym ===` / `:eof` for full symbols/appends, or `=== file --force ===` (`>25L` overwrite). Reads return native disk lines with `[L1-LN]` headers.

## Gate
- Enforced automatically via project `aice.config.json` (do not read it first); use native tools or `aice disable`/`aice enable` if disabled.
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
