use crate::help_subcommands::render_core_subcommand_help;

const ALL_COMMANDS_FOOTER: &str =
    "\nALL COMMANDS: read | search | find | splice | verify | doctor | enable | disable | config | agents | gain | analyze | mcp | benchmark\n";

pub(crate) fn render_help() -> String {
    concat!(
        "aice ",
        env!("CARGO_PKG_VERSION"),
        " - AI Co-Engine\n\n",
        "USAGE:\n",
        "  aice <COMMAND> [OPTIONS]\n\n",
        "GLOBAL FLAGS:\n",
        "  -V, --version  Print version and exit\n",
        "  -h, --help     Print help and exit\n\n",
        "COMMANDS:\n",
        "  read       (context, ctx)          Read files, symbols, or ranges in compact AICE IR + 4Q context (--raw for verbatim)\n",
        "  search     (grep)                  4-tier ranked search with 4Q context (symbol, git, relations, also-in, IR)\n",
        "  find       (tree)                  Parallel file discovery\n",
        "  splice     (write)                 Partial-commit native AST/hunk/range splice (exit 0=ok, 1=partial, 2=none)\n",
        "  verify                             Opt-in compact build/test runner (2 MiB RAM cap, lossless on failure)\n",
        "  doctor                             Run fast (<50ms) in-process pre-flight diagnostics (--json)\n",
        "  enable                             Enable AICE, sync AGENTS.md (+ Tier-A pinned idioms if present)\n",
        "  disable                            Disable AICE in aice.config.json\n",
        "  config     (status)                Inspect or update project configuration\n",
        "  agents                             Configure MCP and agent integration rules\n",
        "  gain       (gains, stats, telemetry)  Show honest Turn-First BPE tokenomics ledger\n",
        "  analyze                            Cross-verify telemetry, transcripts, and boilerplate idiom candidates\n",
        "  mcp                                Start strict 2-tool stdio MCP server\n",
        "  benchmark  (bench)                 Run multi-language tokenomics benchmark\n\n",
        "SELECTORS:\n",
        "  file:Sym | file#Struct::method | Sym@first|@1 | Sym@<block> | file:L10-L45\n",
        "  'file:/regex/' | :outline | :imports | :eof | :overwrite | f:s1,s2,L1-L20\n\n",
        "BATCH STREAM:\n",
        "  aice splice --stdin << 'EOF'  (=== file:sel ===, --delete, <<< ... === ... >>>)\n\n",
        "Run 'aice <COMMAND> --help' for command options and examples.\n",
    )
    .to_string()
}

pub(crate) fn render_subcommand_help(cmd: &str) -> String {
    if let Some(body) = render_core_subcommand_help(cmd) {
        return format!("{body}{ALL_COMMANDS_FOOTER}");
    }
    let body = match cmd {
        "doctor" => DOCTOR_HELP,
        "enable" => ENABLE_HELP,
        "disable" => DISABLE_HELP,
        "config" => CONFIG_HELP,
        "agents" => AGENTS_HELP,
        "gain" => GAIN_HELP,
        "analyze" => ANALYZE_HELP,
        "mcp" => MCP_HELP,
        "benchmark" => BENCHMARK_HELP,
        _ => return render_help(),
    };
    format!("{body}{ALL_COMMANDS_FOOTER}")
}

const ENABLE_HELP: &str = "\
aice enable - Enable AICE in aice.config.json and sync AGENTS.md (+ Tier-A pinned idioms)

USAGE:
  aice enable [OPTIONS] [DIR]

ARGS:
  [DIR]                  Target project directory (default: .)

OPTIONS:
  --mode <MODE>          Single-surface rule mode: cli, mcp, both (default: cli)
  -f, --force            Inject AICE directive into AGENTS.md even if > 22 KB cap
  --claude-md            Also create CLAUDE.md if absent (default updates existing CLAUDE.md only)
  --json                 Emit JSON status report
  -h, --help             Show this help and exit
";

const DISABLE_HELP: &str = "\
aice disable - Disable AICE in aice.config.json

USAGE:
  aice disable [OPTIONS] [DIR]

ARGS:
  [DIR]                  Target project directory (default: .)

OPTIONS:
  --json                 Emit JSON status report
  -h, --help             Show this help and exit
";

const CONFIG_HELP: &str = "\
aice config - Inspect or update project configuration

USAGE:
  aice config [OPTIONS] [DIR]

ALIASES:
  status

ARGS:
  [DIR]                  Target project directory (default: .)

OPTIONS:
  --enable               Set \"enabled\": true and sync AGENTS.md
  --disable              Set \"enabled\": false
  -f, --force            Force AGENTS.md sync when combined with --enable
  --json                 Emit JSON status report
  -h, --help             Show this help and exit
";

const AGENTS_HELP: &str = "\
aice agents - Configure MCP and agent integration rules

USAGE:
  aice agents [ACTION] [OPTIONS]

ARGS:
  [ACTION]               status (list), setup (install), or remove (uninstall) [default: status]

OPTIONS:
  -a, --agent <NAME>     Target one agent (claude, agy, gemini, codex, opencode, aider, goose, cursor)
  --all                  Apply to all supported agents
  --global-rules         Install global agent markdown rules
  --no-global-rules      Remove global agent markdown rules
  --hook <MODE>          Opt-in PreToolUse hook mode: off, active (default: off)
  --json                 Emit JSON status report
  -h, --help             Show this help and exit
";

const GAIN_HELP: &str = "\
aice gain - Show honest signed BPE tokenomics ledger

USAGE:
  aice gain [OPTIONS] [PROJECT]

ALIASES:
  gains, stats, telemetry

ARGS:
  [PROJECT]              Optional project name or path filter

OPTIONS:
  -p, --project <VAL>    Filter by project path or name
  --unique               Count unique files only
  --all                  Include full per-project breakdown
  -i, --interactive      Enable interactive formatting
  --json                 Emit JSON telemetry report
  --reset                Reset telemetry history (requires -y/--yes)
  -y, --yes              Confirm telemetry reset
  -h, --help             Show this help and exit
";

const ANALYZE_HELP: &str = "\
aice analyze - Cross-verify telemetry, transcripts, and boilerplate idiom candidates

USAGE:
  aice analyze [OPTIONS] [PROJECT]

ARGS:
  [PROJECT]              Optional project name or path filter

OPTIONS:
  -p, --project <VAL>    Filter by project path or name
  --transcripts-dir <D>  Explicit directory containing session transcripts
  --json                 Emit JSON analysis report
  -h, --help             Show this help and exit
";

const MCP_HELP: &str = "\
aice mcp - Start strict 2-tool stdio JSON-RPC 2.0 MCP server

USAGE:
  aice mcp [OPTIONS]

OPTIONS:
  --generate-schemas [DIR]  Write aice_read.json, aice_splice.json, tools.json, instructions.md
                            (default: ${AICE_AGENT_HOME:-$HOME}/.gemini/antigravity-cli/mcp/aice)
  -h, --help                Show this help and exit

MCP TOOLS:
  aice_read, aice_splice
";

const BENCHMARK_HELP: &str = "\
aice benchmark - Run in-process multi-language AICE IR & BPE benchmark suite

USAGE:
  aice benchmark [OPTIONS]

ALIASES:
  bench

OPTIONS:
  --json                 Emit JSON benchmark report
  --markdown             Emit GitHub-flavored Markdown report
  -h, --help             Show this help and exit
";

const DOCTOR_HELP: &str = "\
aice doctor - Run fast in-process pre-flight diagnostics

USAGE:
  aice doctor [OPTIONS]

OPTIONS:
  --json                 Emit structured JSON diagnostic report
  -h, --help             Show this help and exit
";
