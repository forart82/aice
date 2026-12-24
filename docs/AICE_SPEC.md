# AICE Language & IR Specification (BPE-Tuned Pure-Rust Standard)

> **Status**: Official Normative Specification (`v0.9.67`, verified 1:1 on `47f4f28` + preserved `v0.9.62` `ba84408` live proof; honest `5 PASS / 7 PARTIAL/CAVEAT` 12-Rule Matrix in `SPEC.md` §2.1, `0` core violations)  
> **Implementation**: 100% Pure Rust (`crates/aice-aice-ir`, `crates/aice-ast-engine`, `crates/aice-idioms`, `crates/aice-batch-read`, `crates/aice-batch-write`)  
> **Supported Languages**: 32 AST-Parsed Languages & Database Dialects (23 R5 + 9 R6) + `.aice` Structural Firewall + Zero-Dep `.vue`/`.svelte`/`.astro` SFC `SyntaxFirewall` + Universal UTF-8 `PlainText` Passthrough (`[PlainText: binary/size checked; no AST grammar]`)  
> **1:1 KISS Alignment**: See [`SPEC.md`](../SPEC.md) §2.1 and [`README.md`](../README.md) for the verified **12 Rules (KISS Edition)** & **5 Main Pillars**, including all **5 Locked Decisions** and **3 Honest Physical Boundaries**.  

---

## 1. Formal AICE IR Grammar (EBNF)

AICE IR is a compact, **indentation-delimited read representation** generated on-the-fly in memory from native AST/CST trees (`crates/aice-aice-ir`) to maximize BPE token density (`cl100k_base` / `o200k_base`) without creating `.aice` files on disk. Its two-stage lexer converts layout into logical `NEWLINE`, `INDENT`, and `DEDENT` tokens.

```ebnf
(* Top-level Module *)
Module              ::= ("module" ModulePath NEWLINE)? ModuleItem*
ModulePath          ::= IDENT ("/" IDENT)*
ModuleItem          ::= ImportDecl
                      | TypeDecl
                      | ClassDecl
                      | FunctionDecl
                      | ComponentDecl
                      | StyleDecl
                      | TokenSheetDecl
                      | DataDecl
                      | QueryDecl
                      | VarDecl

(* Imports & Dependencies *)
ImportDecl          ::= "from" STRING "import" (IDENT ("," IDENT)* | "*") NEWLINE
                      | "import" STRING NEWLINE

(* Type, Struct & Enum Declarations *)
TypeDecl            ::= "pub"? "type" IDENT TypeParams? ":" (NEWLINE INDENT FieldList DEDENT | InlineFieldList NEWLINE)
                      | "pub"? "enum" IDENT TypeParams? ":" NEWLINE INDENT EnumVariants DEDENT
TypeParams          ::= "[" IDENT ("," IDENT)* "]"
FieldList           ::= (FieldDecl NEWLINE)+
InlineFieldList     ::= FieldDecl ("," FieldDecl)*
FieldDecl           ::= IDENT (":" TypeExpr)? ("=" Expr)?
EnumVariants        ::= (IDENT ("(" (TypeExpr ("," TypeExpr)*)? ")")? NEWLINE)+

(* Class / Impl Declarations *)
ClassDecl           ::= "pub"? "class" IDENT ("extends" IDENT)? ":" NEWLINE INDENT ClassMember+ DEDENT
ClassMember         ::= PropertyDecl | MethodDecl | ConstructorDecl
PropertyDecl        ::= "prop" IDENT ("," IDENT)? (":" TypeExpr)? ("=" Expr)? NEWLINE
                      | IDENT (":" TypeExpr)? ("=" Expr)? NEWLINE
ConstructorDecl     ::= "constructor" "(" ParamList? ")" ":" NEWLINE Block
MethodDecl          ::= "pub"? "fn" IDENT "(" ParamList? ")" ("->" TypeExpr)? ":" NEWLINE Block
                      | "pub"? "fn" IDENT "(" ParamList? ")" ("->" TypeExpr)? "=" Expr NEWLINE

(* Type Expressions *)
TypeExpr            ::= PrimitiveType
                      | ArrayType
                      | RecordType
                      | ResultType
                      | OptionType
                      | RefinementType
                      | NamedType

PrimitiveType       ::= "str" | "int" | "float" | "num" | "bool" | "byte" | "char" | "void" | "nil"
ArrayType           ::= "[" TypeExpr "]"
RecordType          ::= "{" (IDENT ":" TypeExpr ("," IDENT ":" TypeExpr)*)? "}"
ResultType          ::= "Result" "[" TypeExpr "," TypeExpr "]"
OptionType          ::= TypeExpr "?" | "Option" "[" TypeExpr "]"
RefinementType      ::= "{" IDENT ":" PrimitiveType "|" Expr "}"
NamedType           ::= IDENT ("::" IDENT)* ("[" TypeExpr ("," TypeExpr)* "]")?

(* Function Declarations *)
FunctionDecl        ::= "pub"? "fn" IDENT "(" ParamList? ")" ("->" TypeExpr)? ":" NEWLINE Block
                      | "pub"? "fn" IDENT "(" ParamList? ")" ("->" TypeExpr)? "=" Expr NEWLINE
ParamList           ::= Param ("," Param)*
Param               ::= IDENT (":" TypeExpr)? ("=" Expr)?

(* Statements & Blocks *)
Block               ::= INDENT Statement+ DEDENT
Statement           ::= LetBinding
                      | MutBinding
                      | DestructureBinding
                      | AssignStmt
                      | ReturnStmt
                      | ExprStmt
                      | IfStmt
                      | MatchStmt
                      | ForStmt
                      | WhileStmt

LetBinding          ::= IDENT (":" TypeExpr)? ":=" Expr NEWLINE
                      | "let" IDENT (":" TypeExpr)? "=" Expr NEWLINE
MutBinding          ::= IDENT (":" TypeExpr)? "::=" Expr NEWLINE
                      | "let" "mut" IDENT (":" TypeExpr)? "=" Expr NEWLINE
DestructureBinding  ::= "[" IDENT ("," IDENT)* "]" (":=" | "::=") Expr NEWLINE
AssignStmt          ::= (IDENT | "[" IDENT ("," IDENT)* "]") ("=" | "+=" | "-=" | "*=" | "/=") Expr NEWLINE
ReturnStmt          ::= "ret" Expr? NEWLINE
ExprStmt            ::= Expr NEWLINE

IfStmt              ::= "if" Expr ":" NEWLINE Block ("elif" Expr ":" NEWLINE Block)* ("else" ":" NEWLINE Block)?
MatchStmt           ::= "match" Expr ":" NEWLINE INDENT (MatchCase)+ DEDENT
MatchCase           ::= Pattern "=>" (Expr NEWLINE | NEWLINE Block)
Pattern             ::= Literal | IDENT | IDENT "(" (Pattern ("," Pattern)*)? ")" | "_"

ForStmt             ::= "for" IDENT (":" (TypeExpr | STRING))? "in" Expr ":" NEWLINE Block
WhileStmt           ::= "while" Expr ":" NEWLINE Block

(* Expressions *)
Expr                ::= BinaryExpr | UnaryExpr | PostfixExpr | PrimaryExpr
PostfixExpr         ::= PrimaryExpr "?"
                      | PrimaryExpr "(" ArgList? ")"
                      | PrimaryExpr "." IDENT
                      | PrimaryExpr "::" IDENT
                      | PrimaryExpr "[" Expr "]"

BinaryExpr          ::= Expr BinaryOp Expr
BinaryOp            ::= "+" | "-" | "*" | "/" | "%"
                      | "==" | "!=" | "<" | "<=" | ">" | ">="
                      | "and" | "or" | "??"

UnaryExpr           ::= ("not" | "-") Expr

PrimaryExpr         ::= Literal
                      | IDENT
                      | "(" Expr ")"
                      | "[" (Expr ("," Expr)*)? "]"
                      | "{" (RecordEntry ("," RecordEntry)*)? "}"
                      | IDENT "(" (Expr ("," Expr)*)? ")"

RecordEntry         ::= "..." Expr | IDENT (":" Expr)?
Literal             ::= NUMBER | STRING | BOOLEAN | NIL | HEX_COLOR

(* Declarative UI, Markup, Style, Data & Query Forms *)
ComponentDecl       ::= "pub"? "component" IDENT ("(" ParamList? ")")? ":" NEWLINE INDENT LayoutNode+ DEDENT
LayoutNode          ::= IDENT ("(" AttrList? ")")? (":" (NEWLINE INDENT LayoutNode+ DEDENT | STRING))? NEWLINE
AttrList            ::= Attr ("," Attr)*
Attr                ::= IDENT ("=" Expr)?

TokenSheetDecl      ::= "tokens" IDENT ("[" IDENT "]")? ":" NEWLINE INDENT (IDENT ":" TokenValue NEWLINE)+ DEDENT
StyleDecl           ::= "style" StyleSelector ":" (NEWLINE INDENT StylePropList DEDENT | InlineStylePropList NEWLINE)
StyleSelector       ::= IDENT | CLASS_NAME | ID_NAME | PSEUDO_CLASS | STRING
StylePropList       ::= (StyleProperty NEWLINE)+
InlineStylePropList ::= StyleProperty (";" StyleProperty)*
StyleProperty       ::= StylePropName ":" StylePropValue | LayoutMacro NEWLINE
LayoutMacro         ::= "fl-row" | "fl-col" | "fl-center"
StylePropName       ::= PropertyAlias | IDENT | CSS_VAR | STRING
PropertyAlias       ::= "bg" | "bgc" | "bkg" | "rad" | "sh" | "disp" | "pos" | "p" | "m"
                      | "w" | "h" | "min-w" | "max-w" | "min-h" | "max-h"
                      | "f" | "fz" | "fw" | "lh" | "ls" | "ta" | "td" | "tt"
                      | "c" | "cur" | "op" | "trans" | "anim" | "b" | "bb" | "bt" | "bl" | "br"
                      | "fl" | "fld" | "flw" | "fls" | "flg" | "jc" | "ai" | "ac" | "gap" | "z"
StylePropValue      ::= HEX_COLOR | NUMBER | IDENT | DIMENSION | COMPOUND_CSS | STRING

DataDecl            ::= "data" ("json" | "yaml" | "toml") ":" NEWLINE Block
QueryDecl           ::= ("table" | "proc" | "query" | "migration" | "model" | "gql" | "cypher") STRING* ":" NEWLINE Block
```

---

## 2. Canonical Intent Primitives & BPE Compression Rules

AICE IR normalizes verbose target syntax into single-token BPE primitives (`docs/RESEARCH_SYNTHESIS.md` Pillar 1):
- **Single-token keywords & types**: `fn`, `pub`, `type`, `class`, `enum`, `if`, `elif`, `else`, `match`, `for`, `in`, `while`, `ret`, `str`, `int`, `float`, `num`, `bool`, `void`, `nil`.
- **Colon compaction**: `x:str`, `id:int` avoid whitespace between identifier, colon, and type token.
- **Zero-token dedent**: Off-side indentation replaces closing brace cascades (`}\n`) while preserving line-range anchors (`[Lstart-Lend]`).
- **Scope resolution (`::`)**: Preserves native namespaces across Rust (`std::cmp::min`), C++ (`std::string`), and PHP (`Enum::Case`).
- **Edit-transparent C++ qualifiers (Step 22)**: Range-for bindings (`decompile/iter_stmt_fin.rs`, `parser_iter.rs`) preserve `const`/`volatile`/`&`/`&&`/`*` qualifiers as `for item:"const auto&" in items:`, and non-pointer C/C++ variable declarations (`decompile/stmt_vars.rs`) preserve `const` qualifiers so agents writing native `<<< old >>>` hunks do not suffer qualifier drift.
- **Header elision**: When the read frame already declares `// file: <path> (<lang>)`, `emit_module_header: false` avoids duplicating a redundant `module` header.

---

## 3. Asymmetric Codec & Doc-Preserving AST Splice Lens

AICE operates strictly as an **Asymmetric Codec** — **100% on-the-fly in memory with zero `.aice` files or sidecars on disk**:
- **Read path (`Native -> AICE IR`)**: `crates/aice-aice-ir` decompiles native CSTs to compact, edit-transparent AICE IR, guarded universally per top-level `AiceItem` block (including `MergedClass`) and on final assembled output by dep-free `ir_emit_gate_with` / `ir_emit_gate_assembled_with` (`IR_EMIT_PCT = 85`, `IR_CEILING_PCT = 110`, honestly charging `IR_READ_ONLY_TAG = " [ir:read-only]"`) + `printer_guard.rs` / `printer_guard_span.rs` (`print_aice_guarded_items`, `print_aice_guarded_detailed`) supplied with exact `cl100k_base` BPE token counting from `crates/aice-batch-read/src/transpile_guard.rs` (**Locked Decision #1 + Steps 22–29**, keeping `aice-aice-ir` dep-free and closing the `mid_slice_comparable_body` fallback loophole). Markdown slices fall back 100% verbatim (`---`, `##`, `* ` preserved byte-identically on CLI & MCP with `0` `# -` / `# #` / `// aice L` corruption). Any block or assembled output that fails to genuinely compress to `<= 0.85x` native `cl100k_base` tokens (inside the hard `<= 1.10x` ceiling) automatically falls back to clean `1.00x` verbatim native code with `// [Lstart-Lend]` line anchors while genuinely compact sibling blocks stay in AICE IR; files with CST parse errors (such as JSONC trailing commas/comments) fall back losslessly to native source. The `// file:` header emits `[ir:read-only]` ONLY when IR was actually emitted, and `--raw` provides an explicit verbatim native (zero-IR, zero-git) escape hatch.
- **Write path (`Native -> Native`, 100% Native-Only + Scoped Tier-9 RAM-Only IR Search Bridge)**: `crates/aice-batch-write` accepts **native target syntax only** in replacements (rejecting full AICE IR payloads in `=== new >>>` at `aice_lower.rs:77` with native-only guidance while expanding opt-in `$idiom(...)` macros before `SyntaxFirewall`). When native Tiers 1–8 fail to match a `<<< old >>>` search block, **Tier-9** (`crates/aice-batch-write/src/hunk_ir.rs`, strictly RAM-only) projects the target file to IR in memory, filters candidate IR matches strictly to any explicit `:Lstart-Lend` native window (`Projection::in_scope`, with `line_splice.rs` returning scoped errors directly without `±40L` widening), aligns IR lines to native spans via monotone token DP (`>= 50%` token overlap + `canon_tok` normalizing `ret`/`return` & `nil`/`null`/`none`/`nullptr`, `8M`-cell cap), accepts ONLY strictly unique matches mapping to exact native spans (rejecting ambiguous matches loudly), applies the strictly native replacement, and gates the result through unbypassable `SyntaxFirewall`. Unclosed `<<< ... ===` hunks are rejected before `SyntaxFirewall`, and single malformed batch headers (`stream_parse.rs`) preserve Rule 07 partial-commit (`PARTIAL K/N written`, exit `1`). Heredoc/CLI/JSON target parsing protects `::delete`/`::eof`/`::overwrite`/`::create` in lockstep (`heredoc_targets.rs` & `stream_header.rs`), aligns `:sym:delete` / `:delete --force` guidance across CLI/MCP/docs, and routes attached `:delete`/`:eof`/`:overwrite`/`:create` (including PascalCase Go/C# symbols) to matching AST symbols when a replacement body is present (space-separated ` :eof` / empty delete retain file-mode). All pre-tx & tx splice errors (CLI & MCP) emit uniformly as `ERR <file>:<line>:<col> - <reason>`.
- **Doc-Preserving Surgical AST Lens**: Rather than regenerating entire files from an abstract tree (which risks wiping comments, SPDX license banners, or local indentation), `aice splice` performs **byte-span surgical replacement** on only the targeted AST declaration, line range, or contextual hunk (`<<< === >>>`), preserving 100% of surrounding comments, blank lines, and formatting byte-for-byte. When an agent splices a declaration and omits its leading doc comment (JSDoc `/** ... */`, Rust `///` / `//!`, C# XML docs, or Python docstrings), `ast_splice.rs` automatically extracts and re-attaches the original doc comment with matching indentation; if the replacement supplies updated documentation or specifies `@replace-docs`, the old doc block is replaced cleanly without duplication.

---

## 4. Universal Language Coverage, Binary Guard & Pre-Write `SyntaxFirewall`

- **32 AST-Parsed Targets (`crates/aice-lang-registry`, `crates/aice-ast-engine`)**:
  - **23 R5 languages, markup, data & shell**: TypeScript (`.ts`, `.tsx`, `.d.ts`), JavaScript (`.js`, `.jsx`, `.mjs`, `.cjs`), Rust, Go, Python, C, C++, C#, Java, Kotlin, Dart, PHP, Ruby, HTML, CSS, XML/SVG, Twig, Markdown, JSON/JSONC, YAML, TOML, Shell/Bash.
  - **9 R6 database & query dialects**: ANSI SQL, PostgreSQL/PL/pgSQL, MySQL/MariaDB, SQLite, T-SQL/SQL Server, DB Migrations (Flyway, Goose, dbmate, Alembic), Prisma, GraphQL, Cypher.
- **Zero-Dep SFC `SyntaxFirewall` (`.vue`, `.svelte`, `.astro`) & Universal UTF-8 `PlainText` Disclosure *(Honest Physical Boundary #2)*:**
  - `crates/aice-ast-engine/src/{firewall_sfc,firewall_sfc_scan}.rs` validates `.vue`, `.svelte`, and `.astro` Single-File Components with zero new Cargo dependencies using bundled `ParserPool` grammars: `<script>` (`ts`/`tsx`/`js`), plain `<style>` (`css`), Vue `<template>` (`html`, with nested template tracking & length-preserving `{{ ... }}` masking), and Astro `--- ... ---` frontmatter (`ts`), remapping `(line, col)` accurately back to the original file while failing closed on unclosed tags/frontmatter/NUL bytes. Preprocessor dialects (`lang="scss"`/`"sass"`/`"less"`/`"pug"`) and Svelte/Astro template control flow (`{#each}`, `{#if}`, JSX template expressions) are skipped safely to avoid false positives.
  - Any valid UTF-8 text file outside the 32 AST grammars and SFCs (`.txt`, `.env`, `.ini`, `.csv`, `.log`, `.tf`, `.rst`, `.mdx`, `.aipl`, `Makefile`, dotfiles) traverses full governance, line/range/search slicing, batch framing, and honest BPE metering, and emits explicit `[PlainText: binary/size checked; no AST grammar]` disclosure on commit (`tx_report.rs`).
- **Fail-Closed Binary Guard (`crates/aice-governance/src/binary_probe.rs`)**: Binary extensions plus an `8,192 B` NUL-byte / UTF-8 boundary probe and `2 MiB` max text cap skip binaries safely on read (`// [binary file skipped: ...]`) and reject binary mutations before touching disk.
- **Unbypassable `SyntaxFirewall`**: Every write target is parsed in memory against native `tree-sitter` grammars, strict Rust RD parsers (Twig, T-SQL, PL/pgSQL, Cypher, DB Migrations), the zero-dep SFC block validator (`.vue`/`.svelte`/`.astro`), or the `.aice` structural validator (`firewall_aice.rs`) prior to commit. `--force` authorizes overwriting `> 25L` files or empty truncation only and **never** bypasses `SyntaxFirewall` or binary guards.

---

## 5. Turn-First 4Q Context Frame, Project Idioms & Partial-Commit

### 5.1 Unified 4-Question Context Frame (`crates/aice-batch-read`)
Every `aice search` and `aice read` answers all four Turn-First questions in one call:
- **Q1 (Location & History)**: Ranked match/symbol location, enclosing AST symbol, qualified-path exact-basename + ordered segment-subsequence fuzzy path resolution (`fuzzy_rank.rs` / `fuzzy_score.rs`), and (inside git repos) automatic read-only Hybrid Git metadata (`// git:` 1-line blame+churn on BOTH `read` and `search` ONLY for high-churn `>= 2`-commit or dirty/untracked/staged code files via cached `is_file_dirty` with `:(literal)` & `.git/index` stamp; `>= 3` commits expands 3–5 line history on focused single-symbol reads; omitted on `PlainText` reads, `--raw`, minimal `:L` slices, and non-git workspaces). Workspace enrichment (`git_meta` + `dep_graph` + `also_in`) enforces a hard `<= 200ms` wall-time deadline (`READ_ENRICH_WALL_BUDGET_MS`) on BOTH `read` and `search`, skipping workspace AST indexing on non-code hits so enrichment never stalls.
- **Q2 (Cross-Language Bridges)**: `// uses:` / `used-by:` edges including Symfony PHP<->Twig (`[symfony-twig:$var]`, `[symfony-render]`, `[twig-extends]`), Prisma (`[prisma-client]`), inline SQL (`[sql-query]`), and GraphQL (`[graphql]`), with tiny non-identifier relation trimming on search hits (`trim_tiny_search_rels`).
- **Q3 (Compact Context, Verbatim Markdown & Minimal `:L` Slice Framing & Dual `8,800 B` Caps)**: Selective edit-transparent AICE IR emitted per block ONLY when exact `cl100k_base` BPE compression reaches `<= 0.85x` inside the hard `<= 1.10x` ceiling (`ir_emit_gate_with` / `ir_emit_gate_assembled_with`), verbatim Markdown slice preservation, **`> 300L` auto-outline** (`<= 300L` delivered in full with `<= 80L` short-file `:outline` compaction guard across single & multi-file reads; multi-line signatures joined cleanly up to 12 lines / 72 chars) with exact-source `file:Lstart-Lend` & `file:Symbol` escape hatches, CLI bare-directory & `<dir>/:files` discovery (`files_only = true` in `< 500ms`), non-empty 0-match MCP/CLI diagnostics, and `--glob`/`--path` CLI-MCP parity with case-insensitive glob fallback on `0` exact matches. Single verbatim `:Lstart-Lend` slices bypass workspace enrichment and emit minimal 1-line `// file: <path> [Ls-Le] (<lang>)` framing (omitting `// uses:`/`used-by:`/`also-in:`/`git:`, redundant `// slice: L`, and bloating `// imports (`; keeping `// imports (` on `:outline`/`:Symbol` and `// slice:` on multi-slice/PlainText reads). MCP `aice_read` enforces an unconditional **`8,800 B`** cap across ALL paths; agent CLI (`OutputSurface::Cli` under coding-agent env or non-TTY stdout) and small-batch CLI reads enforce an **`8,800 B`** cap (`DEFAULT_CLI_AGENT_BYTE_BUDGET` & `DEFAULT_CLI_SMALL_BATCH_BYTE_BUDGET = 8_800`, providing `>= 800 B` PTY/CRLF headroom, suppressing `--full` spill bait under coding-agent envs while preserving uncapped explicit `--full`, `--raw`, `--json`, `--max-tokens`, and interactive TTY), shedding optional metadata (`// git:` -> `// also-in:` -> `// uses:`/`// used-by:`) before code truncation and emitting exact parallel `<= quota` continuation chunks (`next: <file>:Lx-Ly | parallel: ...`).
- **Q4 (Workspace Siblings, Pure-Rust `(?i)`/`(?m)` Regex & Compact Search Parity)**: `// also-in (N):` sibling index (`ElementIndex`, capped top-5 + `(+N more)`). Pure-Rust regex search supports inline `(?i)`/`(?m)` (plus `-i`/`-m` and scoped `(?i:...)`) flags in `regex_parse.rs`/`regex_compile.rs` with `0` fallback warnings on CLI & MCP. In `Compact` (`6–20` files) search (`search_adapt.rs`), top `5` ranked hits also receive compact 1-line `// git:`, `// uses:`/`used-by:`, and `// also-in:` metadata inside `8,800 B` / `5,000` tokens with 5-stage metadata-first shedding (zero git spawns outside git repos). `search_validate.rs` strips trailing `:Lstart-Lend` and `:outline` selectors on search targets when the base file exists.

### 5.2 Opt-In Cost-Reducing Project Idioms (`.aice-idioms.json`, `crates/aice-idioms`) *(Locked Decision #2)*
Project idioms are **opt-in by default** (`idiomsEnabled: false` unless `.aice-idioms.json` or config enables them). Pure-Rust (`std` + `bpe-openai`) project idioms enforce 4 invariants:
1. Exact & fuzzy `file:Symbol` target lines (`&[(slice.start_line, slice.end_line)]` in `render_selector.rs`) and matched search targets are **never** folded; surrounding repeated boilerplate folds with `# [Lstart-Lend]` anchors.
2. Real `cl100k_base` BPE break-even rejects non-saving folds ($k \cdot (R - c) \le D$).
3. Tier-A `pinned` idioms sync into `AGENTS.md` (`aice enable`) and MCP `InitializeResult.instructions` (`<= 150` BPE tokens); Tier-B `local` idioms track `McpSessionState.seen_idioms` (emit legend once, re-emit on hash change or compaction).
4. `$idiom(...)` calls inside `aice splice` auto-expand to exact native code before `SyntaxFirewall`. Discover candidates via `aice analyze --json` (`"idiomCandidates"`).

### 5.3 Per-File Atomic Partial-Commit (`0`/`1`/`2`) & Universal `ERR` Format
Multi-file `aice splice` batches commit valid files independently via mode-preserving `.tmp -> rename` under per-UID `0700` locks and leave invalid files untouched on disk. ALL pre-tx & tx splice errors (CLI & MCP) emit `ERR <file>:<line>:<col> - <reason>`:
- Exit `0`: All files written (`[PlainText: binary/size checked; no AST grammar]` appended on unparsed PlainText commits).
- Exit `1`: Partial commit (`PARTIAL K/N written`, `OK` / `ERR <file>:<line>:<col> - <reason>`, JSON `writtenFiles`/`failedFiles`, MCP `isError: true`).
- Exit `2`: Zero files written.

---

## 6. Intent-First CLI, Slim 2-Tool MCP & Verification

### 6.1 Primary CLI & MCP Surface
```bash
# Intent-First Read, Discovery, Write & Verify
aice find [pattern] [targets...]                # Parallel ignore-aware file & symbol discovery (alias: tree)
aice search <pattern> [targets...]              # Density-adaptive smart-case 4-tier search (alias: grep)
aice read <targets...> [--full] [--raw]         # Turn-First 4Q read (bare-dir, --glob, minimal :L, 8.8KB cap, <=200ms)
aice splice << 'EOF'                            # Auto-stdin native-only AST/hunk/line batch splicer (alias: write)
aice verify [--raw] [--timeout <S>] [--] <cmd>  # 3-tier priority errors (<=8KB, 2 MiB RAM cap, 60s idle kill) + $TMPDIR spill

# Lifecycle, Diagnostics, Telemetry & MCP (Zero-Config Global Default; aice.config.json Opt-Out Only)
aice disable [dir]                              # Opt out per project ({"enabled": false}); no config needed to use AICE
aice enable [dir] [--mode cli|mcp|both]         # Optional explicit override & <=300-token AGENTS.md sync
aice config [dir] [--json]                      # Read-only effective config inspection
aice agents <status|setup|remove|hook> [--hook=active|off]  # Rule 10 --hook=off default; opt-in self-teaching denials + <=80L passthrough
aice doctor [--json]                            # <50ms read-only 6-check health & rule-collision diagnostics
aice gain [project] / aice analyze [project]    # Honest bpe-openai distribution stats, centralized triage & transcripts
aice mcp [--generate-schemas [DIR]]             # Strict slim 2-tool MCP server (aice_read, aice_splice)
aice benchmark [--markdown | --json]            # In-process multi-language guarded IR & BPE benchmark
```

- **Optional Standalone Companion Dashboard (`tools/aice-monitor/`, Outside `crates/*`):** Pure-Rust HTTP/1.1 service on `127.0.0.1:3131` (blocking `accept()` `0.0000%` idle CPU, detached instant-`SIGTERM` warmup + finite full-history transcript backfill via `transcript_index.v1.jsonl` `v:6` with O(1)-RAM lazy `transcript_full.jsonl` hydration, `CHECKPOINT`/error-gate/disk-mutation/timeout-snippet precision, 6-hop nested worktree resolution & Codex v2 parity reaching `100%` real session coverage, `SharedTelemetryCache` + `OnceLock<Arc<ProjectEventIndex>>` hot-path indexing delivering `< 9ms` live `/api/projects/detail`, 3/3 mutating-endpoint same-origin CSRF parity, 3-tab zero-hiding UI [`Problems & Patterns` with explicit `Regressed (Subset of Open)` & open-only KPI clarity, `Complete Log` with filter-stable badge, 100% HTTP `200` problem cluster links, `/api/logs` + NDJSON/JSON/CSV exports & formula-injection neutralization, and uncapped `Telemetry & Gain`], scoped `benignErrors` parity, drawer occurrence search/sort/pagination + `legacyTruncated` disclosure, precision-hardened AICE-gated detectors [`CLI_SPILL_BYTE_LIMIT = 8,800 B`], exact `0`-diff CLI-vs-Web additive economics with separated measured vs modeled `0.1×` replay tax and `SUM(projects) == GLOBAL`, canonical `.git`/workspace root rollup, WAL-aware SQLite B-tree reader for `conversation_summaries.db`, `VersionTimeline` inference, full `project`/`version`/`window`/`since_ms`/`category` filter parity, safe scoped bulk-solve archival with global active-issue & cross-project guard + auto-reopen on regression, unified verdicts, actionable vs expected-bypass routing, `HonestDistributionStats` 1:1 with `aice gain --json`, vivid violet ECG pulse `/favicon.svg` + `/favicon.ico` [zero blue `A`], and System Health & History Coverage banners).

### 6.2 Quality Gates & Benchmark Verification (`47f4f28` + `ba84408`, `v0.9.67`)
```bash
python3 tools/check_line_limits.py
cargo clippy --workspace --all-targets -- -D warnings -W dead_code -W unused_imports -W unreachable_pub
cargo test --workspace --release
cargo test --manifest-path tools/aice-monitor/Cargo.toml --release
python3 tests/e2e/run_e2e.py --bin target/release/aice --tier all
LC_ALL=C sha256sum -c benchmarks/HOLDOUT_LOCK.sha256
python3 benchmarks/runner/run_bench.py --validate
```

- **Verified on `47f4f28` / `a78f0a7` (`v0.9.67`, `v0967-auditor VERDICT: PASS #69` + Live `v:6` Rollout `34_06`) + Preserved Frozen `v0.9.62` Live Benchmark Commit `ba84408`:** Honest **`5 PASS / 7 PARTIAL/CAVEAT`** 12-Rule Matrix (`0` core violations), `15/15` deterministic gates GREEN on `a78f0a7` + post-`47f4f28` fresh gates (`690/690 <= 300L`, `13/13` monitor files max `300L` [`1,908L` total], `0` strict Clippy warnings, `0` `unsafe`, **`1,111`** distinct workspace `--release` + **`28/28`** debug & release monitor Rust tests, `8/8` `anti_bypass_audit`, `2/2` `modularity_gate`, `1/1` `golden_parity`, `7/7` `step22_gov_rules`, `step34_governance_fixes` `3/3`, `step34_batch_read_fixes` `3/3`, `step34_hardlink_and_tx` `3/3`, `step34_splice_exit_and_mcp_ops` `4/4`, `step34_telemetry_fixes` `6/6`, `step34_e2e_integration` `4/4`, **`262/262` E2E**, `156/156` `HOLDOUT_LOCK.sha256`, `42/42` validate, `12/12` `aice benchmark` `+0.0%`, `verify_parity.py` `4/4` phases `A/B1/B2/C`), Step 34 isolated Red-Team (`76/76` live probes, `12/12` hostile CSRF rejections) & live host `v0.9.67` verification (live `transcript_index.v1.jsonl` rebuilt cleanly `v:6` `4,669/4,669` `0` stale `v:5`/`v:4` in `24.83s` with `4,668/4,668` real sessions `100% indexed`, BOTH `pat:duplicate_file_read` [`901d6202`] AND `pat:cli_command_timeout_bg` [`e24e348c`] vanished automatically [`18 -> 16` open] + `16/16` pre-rollout sweep -> `0` open / `0` regressed / `67` solved, `100%` zero-hiding Complete Log row parity `75,379/75,379`, `0`-diff CLI-vs-Web `67/67` scalars + `15/15` dist, warm `/api/projects/detail?root=aice` **`6.66–8.60ms` [med `8.31ms`]**, `/api/problems` `13.07–17.68ms`, `/api/logs?limit=100` `25.13–30.81ms`, `/api/stats?project=aice` `25.85–30.40ms`, `0.0000%` idle CPU, `167.2 MiB` RSS, vivid violet ECG pulse `/favicon.svg` + `/favicon.ico`, Playwright VP `0` errors across isolated `#69` & live `11` read-only PNGs), plus preserved `152/152` live LLM sessions on `v0.9.62` `ba84408` (`0/430` MCP spills, `0/434` CLI spills, `0` AICE `output.txt`, `HO33–HO34` `60/60`, `HO30–HO32` `45/45`, Stress Arena `21/21` Pass CLI & MCP).
- **Disproof & Limitations (see [`SPEC.md`](../SPEC.md) §2.1 & §4 Steps 29–34 verbatim):** The `152` live LLM runs executed on `v0.9.62` `ba84408` and were **NOT re-run** on `v0.9.67` `47f4f28`; `5` active pre-rollout `aice mcp` processes (`PIDs 31764, 72575, 171696, 178611, 249517`) remain running in other terminals (intentionally not killed); honest `5 PASS / 7 PARTIAL/CAVEAT` caveats (`~90–100ms` CLI cold start from `bpe-openai`, `idiomsEnabled: false`, `<=0.85x` IR gate vs `~0.70x` ideal, `:overwrite` verbatim BOM/CRLF, Svelte/Astro template body, `tx_hardlink.rs` crash-atomicity tradeoff, bare `CliParseError` `rc=1`, `tail -n >80` `--full`, 40+ compat flags & hidden MCP aliases, `Linger=no`); preserved `ba84408` caveats (`HO34` CLI `-11.2%`, `HO32` MCP `-1.1%`, Arena CLI `20/21`) plus `HO16–HO26`, `5/19` Wave 2 Stress Arena targets, non-Gemini models, `gemini_aice_both`, and non-Linux hosts remain `NOT RUN` / `UNVERIFIED`.

See [`docs/RUST_ARCHITECTURE.md`](RUST_ARCHITECTURE.md) for the exact 11-crate DAG, parser routing table, and wire schemas, and [`docs/RESEARCH_SYNTHESIS.md`](RESEARCH_SYNTHESIS.md) for BPE pre-tokenization theory and the §5.4 Symmetric Billable Quota Equation.
