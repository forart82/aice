# AICE Language & IR Specification (BPE-Tuned Pure-Rust Standard)

> **Status**: Official Normative Specification (`v0.9.61`, verified 1:1 on `55e036f`, `12/12` Rules audited `PASS`)  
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
- **Read path (`Native -> AICE IR`)**: `crates/aice-aice-ir` decompiles native CSTs to compact, edit-transparent AICE IR, guarded universally per top-level `AiceItem` block (including `MergedClass`) and on final assembled output by dep-free `ir_emit_gate_with` / `ir_emit_gate_assembled_with` (`IR_EMIT_PCT = 85`, `IR_CEILING_PCT = 110`, honestly charging `IR_READ_ONLY_TAG = " [ir:read-only]"`) + `printer_guard.rs` / `printer_guard_span.rs` (`print_aice_guarded_items`, `print_aice_guarded_detailed`) supplied with exact `cl100k_base` BPE token counting from `crates/aice-batch-read/src/transpile_guard.rs` (**Locked Decision #1 + Step 22**, keeping `aice-aice-ir` dep-free and closing the `mid_slice_comparable_body` fallback loophole). Any block or assembled output that fails to genuinely compress to `<= 0.85x` native `cl100k_base` tokens (inside the hard `<= 1.10x` ceiling) automatically falls back to clean `1.00x` verbatim native code with `// [Lstart-Lend]` line anchors while genuinely compact sibling blocks stay in AICE IR; files with CST parse errors (such as JSONC trailing commas/comments) fall back losslessly to native source. The `// file:` header emits `[ir:read-only]` ONLY when IR was actually emitted, and `--raw` provides an explicit verbatim native (zero-IR, zero-git) escape hatch.
- **Write path (`Native -> Native`, 100% Native-Only + Tier-9 RAM-Only IR Search Bridge)**: `crates/aice-batch-write` accepts **native target syntax only** in replacements (rejecting full AICE IR payloads in `=== new >>>` at `aice_lower.rs:77` with native-only guidance while expanding opt-in `$idiom(...)` macros before `SyntaxFirewall`). When native Tiers 1–8 fail to match a `<<< old >>>` search block, **Tier-9** (`crates/aice-batch-write/src/hunk_ir.rs`, strictly RAM-only) projects the target file to IR in memory, aligns IR lines to native spans via monotone token DP (`>= 50%` token overlap + `canon_tok` normalizing `ret`/`return` & `nil`/`null`/`none`/`nullptr`, `8M`-cell cap), accepts ONLY strictly unique matches mapping to exact native spans (rejecting ambiguous matches loudly), applies the strictly native replacement, and gates the result through unbypassable `SyntaxFirewall`. Heredoc/CLI/JSON target parsing protects `::delete`/`::eof`/`::overwrite`/`::create` in lockstep (`heredoc_targets.rs` & `stream_header.rs`) and routes attached `:delete`/`:eof`/`:overwrite`/`:create` (including PascalCase Go/C# symbols) to matching AST symbols when a replacement body is present (space-separated ` :eof` / empty delete retain file-mode). All pre-tx & tx splice errors (CLI & MCP) emit uniformly as `ERR <file>:<line>:<col> - <reason>`.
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
- **Q1 (Location & History)**: Ranked match/symbol location, enclosing AST symbol, and (inside git repos) automatic read-only Hybrid Git metadata (`// git:` 1-line blame+churn always on `search`, and on `read` ONLY for high-churn `>= 2`-commit or dirty/untracked/staged files via cached `is_file_dirty` with `:(literal)` & `.git/index` stamp; `>= 3` commits expands 3–5 line history on focused single-symbol reads; omitted on `--raw`, minimal `:L` slices, and non-git workspaces). Read workspace enrichment (`git_meta` + `dep_graph` + `also_in`) enforces a hard `<= 200ms` wall-time deadline (`READ_ENRICH_WALL_BUDGET_MS`), degrading cleanly without stalling.
- **Q2 (Cross-Language Bridges)**: `// uses:` / `used-by:` edges including Symfony PHP<->Twig (`[symfony-twig:$var]`, `[symfony-render]`, `[twig-extends]`), Prisma (`[prisma-client]`), inline SQL (`[sql-query]`), and GraphQL (`[graphql]`).
- **Q3 (Compact Context, Minimal `:L` Slice Framing & Dual Surface Caps)**: Selective edit-transparent AICE IR emitted per block ONLY when exact `cl100k_base` BPE compression reaches `<= 0.85x` inside the hard `<= 1.10x` ceiling (`ir_emit_gate_with` / `ir_emit_gate_assembled_with`), **`> 300L` auto-outline** (`<= 300L` delivered in full; multi-line signatures joined cleanly up to 12 lines / 72 chars) with exact-source `file:Lstart-Lend` & `file:Symbol` escape hatches. Explicit `:Lstart-Lend` slices emit minimal framing (`// file: <path> [Ls-Le] (<lang>)` + `// slice: Ls-Le` only, omitting `// uses:`/`used-by:`/`also-in:`/`git:` and bypassing workspace enrichment, adding `<= 120 B` compact `// imports` ONLY on non-`L1` slices when top imports are hidden). MCP `aice_read` enforces an unconditional **`8,800 B`** cap across ALL paths (file reads, `:L`/`:Symbol` slices, search, and directory discovery); agent CLI (`OutputSurface::Cli` under coding-agent env or non-TTY stdout) enforces a **`9,600 B`** cap (`DEFAULT_CLI_AGENT_BYTE_BUDGET`, preserving uncapped `--full`, `--raw`, `--json`, `--max-tokens`, and interactive TTY), shedding optional metadata (`// git:` -> `// also-in:` -> `// uses:`/`// used-by:`) before code truncation with exact disk-line continuation cursors (`next: <file>:Lx-Ly`).
- **Q4 (Workspace Siblings & Compact Search Parity)**: `// also-in (N):` sibling index (`ElementIndex`, capped top-5 + `(+N more)`). In `Compact` (`6–20` files) search (`search_adapt.rs`), top `5` ranked hits also receive compact 1-line `// git:`, `// uses:`/`used-by:`, and `// also-in:` metadata inside `8,800 B` / `5,000` tokens with 5-stage metadata-first shedding (zero git spawns outside git repos). `search_validate.rs` strips trailing `:Lstart-Lend` selectors on search targets when the base file exists.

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
aice read <targets...> [--full] [--raw]         # Turn-First 4Q read (minimal :L slices, 9.6KB agent cap, <=200ms enrich)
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

- **Optional Standalone Companion Dashboard (`tools/aice-monitor/`, Outside `crates/*`):** Pure-Rust HTTP/1.1 service on `127.0.0.1:3131` (blocking `accept()` `0%` idle CPU, WAL-aware SQLite B-tree reader for `conversation_summaries.db`, `500`-session fair quotas, 8 centralized failure detectors, `HonestDistributionStats` 1:1 with `aice gain --json`, paginated detail API, System Health & History Coverage banners).

### 6.2 Quality Gates & Benchmark Verification (`55e036f`, `v0.9.61`)
```bash
python3 tools/check_line_limits.py
cargo clippy --workspace --all-targets -- -D warnings -W dead_code -W unused_imports -W unreachable_pub
cargo test --workspace --release
cargo test --manifest-path tools/aice-monitor/Cargo.toml --release
python3 tests/e2e/run_e2e.py --bin target/release/aice --tier all
LC_ALL=C sha256sum -c benchmarks/HOLDOUT_LOCK.sha256
python3 benchmarks/runner/run_bench.py --validate
```

- **Verified on Single Frozen Audited Commit `55e036f` (`v0.9.61`, binary SHA-256 `c12ce3fc185a...`, `v0961-auditor VERDICT: PASS #82`):** `12/12` Rules `PASS`, `15/15` deterministic gates GREEN (`654/654 <= 300L`, `10` monitor files max `298L`, `0` strict Clippy warnings, `0` `unsafe`, `988/988` workspace + `11/11` monitor Rust tests, `8/8` `anti_bypass_audit`, `2/2` `modularity_gate`, `262/262` E2E incl. `T4-S28-01..05`, `156/156` `HOLDOUT_LOCK.sha256`, `42/42` validate, `verify_parity.py` Phases `A/B1/B2/C`, `3/3` Tier A PASS), plus `319` live LLM sessions (`0/867` MCP spills max `8,799 B`; `HO16–HO26` `N=3` CLI `+29.1%` vs Nat `p=0.0010` `11/11` wins / `+10.6%` vs Coach `p=0.0166`, MCP `+22.5%` `p=0.0127`; `HO33–HO34` `N=5` `60/60` PASS MCP `+10.5%` / CLI `+8.5%`; `HO30–HO32` `N=3` `45/45` PASS `0` err/`0` spills CLI `+32.8%` / MCP `+23.6%`; Stress Arena `21/21` Pass AND `21/21` Parity BOTH CLI & MCP, `0` FW, `0` spills, read max `202.8ms`/`201.8ms`) and live `v0.9.61` `aice-monitor` (`3.32s` warmup, `0.000%` idle CPU, `176.6 MiB` steady-state RSS / `7.5–37.5 ms` warm latency under `MALLOC_ARENA_MAX=2`, `14/14` Honest Distribution parity, all 8 detectors live).
- **Disproof & Limitations (see [`SPEC.md`](../SPEC.md) §4 Step 28 verbatim):** `DEFAULT_CLI_AGENT_BYTE_BUDGET = 9,600 B` has zero wrapper/CRLF headroom (`63/932` wrapped CLI spills `9,630–10,074 B`, `0` `output.txt` disk spills); CLI `aice read crates/` times out `>60s` (use `aice find crates/`, `50ms`); without `MALLOC_ARENA_MAX=2` under concurrent telemetry writes `aice-monitor` RSS reached `472.6 MiB`; `HO16–HO26` had `64/66` parity, `HO18` CLI `r2` `FAIL_ORACLE`, Claims 1/3/6 `NOT PROVEN`, and worst negative holdouts `HO25` MCP `-10.4%`, `HO26` MCP `-6.1%`, `HO34` MCP `-8.0%` / CLI `-4.1%`; `5/19` Wave 2 Stress Arena targets, non-Gemini models, `gemini_aice_both`, non-Linux hosts, and `Linger=no` pre-login cold boot remain `NOT RUN` / `UNVERIFIED`.

See [`docs/RUST_ARCHITECTURE.md`](RUST_ARCHITECTURE.md) for the exact 11-crate DAG, parser routing table, and wire schemas, and [`docs/RESEARCH_SYNTHESIS.md`](RESEARCH_SYNTHESIS.md) for BPE pre-tokenization theory and the §5.4 Symmetric Billable Quota Equation.
