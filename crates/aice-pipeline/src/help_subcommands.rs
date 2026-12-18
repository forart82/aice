pub(crate) fn render_core_subcommand_help(cmd: &str) -> Option<&'static str> {
    match cmd {
        "read" => Some(READ_HELP),
        "search" => Some(SEARCH_HELP),
        "find" => Some(FIND_HELP),
        "splice" => Some(SPLICE_HELP),
        "verify" => Some(VERIFY_HELP),
        _ => None,
    }
}

const READ_HELP: &str = "\
aice read - Read files, symbols, intra-blocks, or ranges (auto-IR + 4Q context; auto-outline >300L)

USAGE:
  aice read [OPTIONS] <TARGETS>...

ALIASES:
  context, ctx

ARGS:
  <TARGETS>...           Paths, globs, or unified selectors (f:sym, f#Struct::m, f:L1-L50, f:outline)

OPTIONS:
  -s, --symbol <SEL>     Selector to slice (symbol, @first, @if/@loop, L10-L45)
  --lines, --range <R>   1-based line range applied to targets (e.g. 10-45 or file:10-45)
  --json                 Emit JSON response
  -h, --help             Show this help and exit

HUMAN / DIAGNOSTIC OVERRIDES:
  --outline | --outline-target | --full | --raw | --ir | --compact | --no-compact
  --no-types | --deps | --no-deps | --callers | --no-callers | -d/--depth <N>
  -C/--context <N> | --max-tokens <N> | --stats

SELECTORS:
  file.rs:Sym            Symbol slice (also file.rs#Struct::method)
  file.rs:Sym@first|@1   Overload disambiguation; Sym@<block> for intra-AST focus
  file.rs:L10-L45        1-based inclusive line range (always exact lines)
  'file.rs:/pat/'        Regex match inside target (quote regex args)
  file.rs:outline        File structural outline (:imports for imports only)
  f:s1,s2,L10-L20        Comma-separated multi-selectors on one file

EXAMPLES:
  aice read src/lib.rs src/util.rs
  aice read src/engine.rs#Engine::step src/engine.rs:L1-L30
";

const SEARCH_HELP: &str = "\
aice search - Density-adaptive smart-case 4-tier ranked search with 4Q context

USAGE:
  aice search [OPTIONS] <PATTERN> [TARGETS]...

ALIASES:
  grep

ARGS:
  <PATTERN>              Smart-case literal or /regex/ pattern (use -- before leading '-')
  [TARGETS]...           Files, directories, or globs to search (default: .)

OPTIONS:
  -f, --file <TARGET>    Explicit target file or directory
  -s, --symbol <SEL>     Scope search to symbol or selector
  -e, --regexp, -p, --pattern, --search <PAT>  Explicit search pattern flag
  --json                 Emit JSON response
  -h, --help             Show this help and exit

HUMAN / DIAGNOSTIC OVERRIDES:
  --full | --max-tokens <N> | --stats

AUTO-ADAPTIVE OUTPUT:
  1-5 matching files     Enclosing AST symbol / rich snippet context
  6-20 matching files    Compact ranked snippets with line numbers
  >20 matching files     Budgeted file list + hit counts

EXAMPLES:
  aice search validateToken src
  aice search -- --help docs/
";

const FIND_HELP: &str = "\
aice find - Parallel ignore-aware file discovery

USAGE:
  aice find [OPTIONS] [PATTERN] [TARGETS]...

ALIASES:
  tree

ARGS:
  [PATTERN]              Filename, glob, or fuzzy query
  [TARGETS]...           Root directories or paths to search (default: .)

OPTIONS:
  -d, --depth <N>        Maximum directory traversal depth
  -e, --ext <EXT>        Filter by file extension(s) (e.g. rs or ts,tsx)
  -type, --type, --kind <d|f>  Filter directories only (d) or files (f)
  -p, --pattern, --name, --glob <PAT>  Explicit filename/glob pattern
  --path <TARGET>        Explicit root directory or path target
  --search <PAT>         Explicit filter pattern
  --full                 Include hidden files / uncollapsed match list
  --max-tokens <N>       Token budget cap for results
  --json                 Emit JSON response
  -h, --help             Show this help and exit

EXAMPLES:
  aice find -d 2
  aice find '*.rs' crates/
";

const SPLICE_HELP: &str = "\
aice splice - Partial-commit native AST, hunk, range, and batch write engine (exit 0=ok, 1=partial, 2=none)

USAGE:
  aice splice [OPTIONS] [PATH] [SYMBOL]
  aice splice << 'EOF'

ALIASES:
  write

ARGS:
  [PATH]                 Target file path or file:selector
  [SYMBOL]               Target symbol or selector

OPTIONS:
  -f, --file <PATH>      Target file path or file:selector
  -s, --symbol <SEL>     Target symbol, L10-L25, :eof, or :overwrite
  -c, --code <CODE>      Replacement code or <<< === >>> hunk
  --from <FILE>          Read replacement payload from file
  -d, --delete [SEL]     Delete target file (with :delete), symbol, or line range
  --insert-after <SEL>   Insert payload after selector
  --insert-before <SEL>  Insert payload before selector
  --edits <JSON_OR_FILE> JSON array of edits on one file ('-' for stdin)
  --batch <JSON_OR_FILE> JSON array of multi-file edits ('-' for stdin)
  --create               Allow creating new target files
  --overwrite            Overwrite existing file content
  --force                Allow >25L full overwrite or empty truncation (never skips AST firewall)
  --dry-run              Validate through pre-write syntax firewall without writing disk
  --diff                 Show unified diff preview
  --json                 Emit JSON response
  -h, --help             Show this help and exit

HUMAN / DIAGNOSTIC OVERRIDES:
  --no-preserve-docs     Allow replacing attached doc comments (prefer @replace-docs in heredoc)

HEREDOC & HUNKS (piped stdin is auto-detected):
  === path/to/file.rs:Sym ===         Target file + selector header (native code; active $idiom(...) auto-expands)
  === path/to/file.rs:Sym:delete ===  Canonical modifiers: :delete, :overwrite, :create, :eof, @replace-docs, @clone(...), --force
  <<< ... === ... >>>                 Contextual search/replace hunk block

EXIT CODES:
  0  All target files validated and committed atomically
  1  Partial commit: valid files committed (OK), broken files untouched (ERR file:line:col)
  2  Zero files written (all failed validation/matching)

EXAMPLES:
  aice splice src/app.rs -s greet -c 'pub fn greet() -> i32 { 42 }'
  aice splice << 'EOF'
  === src/a.rs:foo ===
  <<<
    let x = 1;
  ===
    let x = 2;
  >>>
  EOF
";

const VERIFY_HELP: &str = "\
aice verify - Opt-in compact build and test runner (<=8KB priority errors + $TMPDIR spill)

USAGE:
  aice verify [--raw] [--timeout <SEC>] [--] <COMMAND> [ARGS...]
  aice verify [--raw] [--timeout <SEC>] -c \"<SHELL_CMD>\"

OPTIONS:
  --raw                  Pass child output through verbatim without compaction
  -t, --timeout <SEC>    Idle output watchdog timeout in seconds (0 disables)
  -c, --command <CMD>    Execute compound command via shell
  -h, --help             Show this help and exit

EXAMPLES:
  aice verify cargo test --workspace
  aice verify \"go vet ./... && go test -race ./...\"
";
