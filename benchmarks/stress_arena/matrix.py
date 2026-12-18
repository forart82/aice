"""19-target Polyglot Stress Arena matrix and selection helpers (Step 21_01)."""
from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path

DEFAULT_ARENA_ROOT = Path("/home/forart/dev/aice-stress-arena")
SENTINEL_FILENAME = ".aice_stress_arena_root"
SUPPORTED_ARMS = ("gemini_aice_cli", "gemini_aice_mcp", "gemini_aice_both")
DEFAULT_ARM = "gemini_aice_cli"
SFC_FIREWALL_EXTS = (".vue", ".svelte", ".astro")
PLAIN_TEXT_GAP_EXTS = (".scss", ".blade.php")
KNOWN_SPEC_IDS = ("ledger", "polyglot_rules", "issue_portal")


@dataclass(frozen=True)
class TargetDef:
    """Definition of one standalone language or multi-language bundle target."""

    target_id: str
    kind: str  # "language" | "bundle"
    wave: int  # 1 | 2
    display_name: str
    languages: tuple[str, ...]
    required_tools: tuple[str, ...]
    any_of_tools: tuple[tuple[str, ...], ...] = ()
    applicable_specs: tuple[str, ...] = ()
    expected_ast_exts: tuple[str, ...] = ()
    expected_sfc_firewall_exts: tuple[str, ...] = ()
    expected_plain_text_exts: tuple[str, ...] = ()
    build_hint: str = ""
    notes: str = ""

    def to_dict(self) -> dict[str, object]:
        return {
            "target_id": self.target_id,
            "kind": self.kind,
            "wave": self.wave,
            "display_name": self.display_name,
            "languages": list(self.languages),
            "required_tools": list(self.required_tools),
            "any_of_tools": [list(g) for g in self.any_of_tools],
            "applicable_specs": list(self.applicable_specs),
            "expected_ast_exts": list(self.expected_ast_exts),
            "expected_sfc_firewall_exts": list(self.expected_sfc_firewall_exts),
            "expected_plain_text_exts": list(self.expected_plain_text_exts),
            "build_hint": self.build_hint,
            "notes": self.notes,
        }


_TARGET_LIST: tuple[TargetDef, ...] = (
    # --- Wave 1 (14 targets runnable on host toolchains) ---
    TargetDef(
        target_id="cpp",
        kind="language",
        wave=1,
        display_name="C++20",
        languages=("cpp",),
        required_tools=("g++", "make"),
        applicable_specs=("ledger", "polyglot_rules"),
        expected_ast_exts=(".cpp", ".hpp"),
        build_hint=(
            "C++20 stdlib only (zero external packages); compile via Makefile with "
            "`g++ -std=c++20 -O2 -Wall -Wextra` into `./bin/app`."
        ),
        notes="Wave 1 native C++20 target stressing headers, namespaces, templates, and Makefile builds.",
    ),
    TargetDef(
        target_id="c",
        kind="language",
        wave=1,
        display_name="C11",
        languages=("c",),
        required_tools=("gcc", "make"),
        applicable_specs=("ledger",),
        expected_ast_exts=(".c", ".h"),
        build_hint=(
            "C11 stdlib only (zero external libraries); compile via Makefile with "
            "`gcc -std=c11 -O2 -Wall -Wextra` into `./bin/app`."
        ),
        notes="Wave 1 C11 target stressing manual memory, structs, headers, and C/C++ heuristic detection.",
    ),
    TargetDef(
        target_id="rust",
        kind="language",
        wave=1,
        display_name="Rust",
        languages=("rust",),
        required_tools=("cargo", "rustc"),
        applicable_specs=("ledger", "polyglot_rules"),
        expected_ast_exts=(".rs", ".toml"),
        build_hint=(
            "Rust stdlib only (ZERO crates in [dependencies]); build via "
            "`cargo build --release --offline` producing `./target/release/app`."
        ),
        notes="Wave 1 Rust target with strict zero-crate offline Cargo build.",
    ),
    TargetDef(
        target_id="go",
        kind="language",
        wave=1,
        display_name="Go",
        languages=("go",),
        required_tools=("go",),
        applicable_specs=("ledger", "polyglot_rules"),
        expected_ast_exts=(".go",),
        build_hint=(
            "Go stdlib only (zero external modules in go.mod); build via "
            "`go build -o ./bin/app ./cmd/app` (or `./bin/app .`)."
        ),
        notes="Wave 1 Go target stressing multi-package modules and stdlib encoding/json.",
    ),
    TargetDef(
        target_id="csharp",
        kind="language",
        wave=1,
        display_name="C# (.NET)",
        languages=("csharp", "xml"),
        required_tools=("dotnet",),
        applicable_specs=("ledger", "polyglot_rules"),
        expected_ast_exts=(".cs", ".csproj"),
        build_hint=(
            ".NET BCL stdlib only (ZERO PackageReference entries); target net9.0 (or installed SDK), "
            "build via `dotnet build -c Release -o ./out` and run `./out/app` or `dotnet ./out/app.dll`."
        ),
        notes="Wave 1 C# target stressing .cs AST plus XML .csproj project configuration.",
    ),
    TargetDef(
        target_id="java",
        kind="language",
        wave=1,
        display_name="Java",
        languages=("java",),
        required_tools=("javac", "java"),
        applicable_specs=("ledger",),
        expected_ast_exts=(".java",),
        build_hint=(
            "JDK stdlib only (zero external JARs); compile all sources under `src/` with "
            "`javac -d build ...` (or via Makefile/script) and run `java -cp build ...Main`."
        ),
        notes="Wave 1 Java 21 target stressing packages, classes, records, and checked exceptions.",
    ),
    TargetDef(
        target_id="kotlin",
        kind="language",
        wave=1,
        display_name="Kotlin (JVM)",
        languages=("kotlin",),
        required_tools=("kotlinc", "java"),
        applicable_specs=("ledger",),
        expected_ast_exts=(".kt",),
        build_hint=(
            "Kotlin stdlib only (zero external JARs); compile with "
            "`kotlinc src -include-runtime -d build/app.jar` and run `java -jar build/app.jar`."
        ),
        notes="Wave 1 Kotlin JVM target stressing data classes, sealed types, and extension functions.",
    ),
    TargetDef(
        target_id="typescript",
        kind="language",
        wave=1,
        display_name="TypeScript (Bun)",
        languages=("typescript", "json"),
        required_tools=("bun",),
        applicable_specs=("ledger", "polyglot_rules"),
        expected_ast_exts=(".ts", ".json"),
        build_hint=(
            "Bun built-in TypeScript runtime & stdlib only (ZERO npm/bun install); "
            "run directly with `bun run src/main.ts` (build_cmd: [])."
        ),
        notes="Wave 1 TypeScript CLI target executed natively via Bun without external dependencies.",
    ),
    TargetDef(
        target_id="python",
        kind="language",
        wave=1,
        display_name="Python 3",
        languages=("python",),
        required_tools=("python3", "pytest"),
        applicable_specs=("ledger", "polyglot_rules"),
        expected_ast_exts=(".py",),
        build_hint=(
            "Python 3 stdlib only (ZERO pip install); run directly via "
            "`python3 -m app.cli` or `python3 src/main.py` (build_cmd: [])."
        ),
        notes="Wave 1 Python 3 target stressing typed modules, dataclasses, and stdlib CLI parsing.",
    ),
    TargetDef(
        target_id="php",
        kind="language",
        wave=1,
        display_name="PHP 8",
        languages=("php",),
        required_tools=("php",),
        applicable_specs=("ledger", "polyglot_rules"),
        expected_ast_exts=(".php",),
        build_hint=(
            "PHP 8 stdlib only with PSR-4-style local autoloader (ZERO Composer install); "
            "run directly via `php src/main.php` (build_cmd: [])."
        ),
        notes="Wave 1 PHP 8 CLI target stressing strict types, namespaces, and SPL classes.",
    ),
    TargetDef(
        target_id="bash",
        kind="language",
        wave=1,
        display_name="Bash",
        languages=("bash",),
        required_tools=("bash", "python3"),
        applicable_specs=("polyglot_rules",),
        expected_ast_exts=(".sh",),
        build_hint=(
            "Modular Bash scripts under `src/` sourced by `src/main.sh` (python3 stdlib permitted "
            "strictly as an embedded helper for JSON/SARIF parsing/encoding); run `bash src/main.sh` (build_cmd: [])."
        ),
        notes="Wave 1 Bash target stressing tree-sitter-bash AST, quoting, and multi-script modular sourcing.",
    ),
    TargetDef(
        target_id="ts_tsx_bun",
        kind="bundle",
        wave=1,
        display_name="TypeScript + TSX + CSS + SQL (Bun)",
        languages=("typescript", "tsx", "css", "sql", "yaml", "json"),
        required_tools=("bun",),
        applicable_specs=("issue_portal",),
        expected_ast_exts=(".ts", ".tsx", ".css", ".sql", ".yaml", ".json"),
        build_hint=(
            "Bun built-in `Bun.serve` + `bun:sqlite` (or JSON file store) + custom TSX/JSX SSR renderer "
            "(ZERO npm/bun install); run `bun run src/server.ts` (build_cmd: [])."
        ),
        notes="Wave 1 polyglot web bundle stressing TypeScript, TSX components, CSS, SQL, and YAML/JSON config.",
    ),
    TargetDef(
        target_id="php_twig_web",
        kind="bundle",
        wave=1,
        display_name="PHP + Twig + CSS + SQL + YAML",
        languages=("php", "twig", "css", "sql", "yaml", "json"),
        required_tools=("php",),
        applicable_specs=("issue_portal",),
        expected_ast_exts=(".php", ".twig", ".css", ".sql", ".yaml", ".json"),
        build_hint=(
            "PHP 8 built-in HTTP server (`php -S 127.0.0.1:${PORT} -t public public/router.php` via a small "
            "launcher script reading `PORT`/`DATA_DIR`), local `.twig` template files rendered by a compact PHP Twig "
            "subset engine, atomic JSON persistence in `$DATA_DIR` (do NOT assume `pdo_sqlite`/`sqlite3` PHP "
            "extensions are installed), plus `db/schema.sql`, CSS, and YAML/JSON config (ZERO Composer install)."
        ),
        notes="Wave 1 PHP + Twig bundle stressing AICE Twig grammar alongside PHP, CSS, SQL, and YAML.",
    ),
    TargetDef(
        target_id="python_web_sql",
        kind="bundle",
        wave=1,
        display_name="Python + HTML + CSS + SQL + YAML",
        languages=("python", "html", "css", "sql", "yaml", "json"),
        required_tools=("python3",),
        applicable_specs=("issue_portal",),
        expected_ast_exts=(".py", ".html", ".css", ".sql", ".yaml", ".json"),
        build_hint=(
            "Python 3 stdlib `http.server.ThreadingHTTPServer` + `sqlite3` + external `.html`/`.css`/`.sql` "
            "and `config/portal.yaml` (ZERO pip install); run `python3 src/server.py` (build_cmd: [])."
        ),
        notes="Wave 1 Python web + SQL bundle stressing Python, HTML, CSS, SQL, and YAML cross-file edits.",
    ),
    # --- Wave 2 (5 targets; preflight-detected and cleanly skipped if tools absent) ---
    TargetDef(
        target_id="php_symfony_twig",
        kind="bundle",
        wave=2,
        display_name="PHP Symfony + Twig + CSS + YAML + SQL",
        languages=("php", "twig", "css", "yaml", "sql", "json"),
        required_tools=("php", "composer"),
        applicable_specs=("issue_portal",),
        expected_ast_exts=(".php", ".twig", ".css", ".yaml", ".sql", ".json"),
        build_hint=(
            "Symfony-layout PHP + Twig web portal (`src/Controller/`, `templates/*.html.twig`, "
            "`config/portal.yaml`, `public/index.php`) served via PHP built-in server without online installs."
        ),
        notes="Wave 2 Symfony + Twig bundle; skipped cleanly when `composer` is absent on host.",
    ),
    TargetDef(
        target_id="php_symfony_vue",
        kind="bundle",
        wave=2,
        display_name="PHP Symfony + Vue SFC + SCSS + YAML",
        languages=("php", "vue", "typescript", "scss", "yaml", "json"),
        required_tools=("php", "composer", "npm"),
        applicable_specs=("issue_portal",),
        expected_ast_exts=(".php", ".ts", ".yaml", ".json"),
        expected_sfc_firewall_exts=(".vue",),
        expected_plain_text_exts=(".scss",),
        build_hint=(
            "Symfony-layout PHP backend + `.vue` SFC components + `.scss` stylesheets + YAML config, "
            "served via PHP built-in server (zero network downloads during build)."
        ),
        notes=(
            "SFC SyntaxFirewall + outline probe for .vue (Step 20 firewall_sfc.rs); "
            ".scss remains PlainText gap probe"
        ),
    ),
    TargetDef(
        target_id="java_spring_web",
        kind="bundle",
        wave=2,
        display_name="Java Spring-Style Web + HTML + CSS + SQL + YAML",
        languages=("java", "html", "css", "sql", "yaml", "xml"),
        required_tools=("javac", "java"),
        any_of_tools=(("mvn", "gradle"),),
        applicable_specs=("issue_portal",),
        expected_ast_exts=(".java", ".html", ".css", ".sql", ".yaml", ".xml"),
        build_hint=(
            "Java web portal (`com.sun.net.httpserver.HttpServer` + external HTML/CSS/SQL/YAML) "
            "packaged with Maven (`mvn`) or Gradle (`gradle`) using offline stdlib dependencies only."
        ),
        notes="Wave 2 Java web bundle requiring `javac`, `java`, and either `mvn` or `gradle`.",
    ),
    TargetDef(
        target_id="ruby",
        kind="language",
        wave=2,
        display_name="Ruby",
        languages=("ruby",),
        required_tools=("ruby",),
        applicable_specs=("ledger", "polyglot_rules"),
        expected_ast_exts=(".rb",),
        build_hint=(
            "Ruby stdlib only (ZERO gem/bundle install); run directly via `ruby lib/main.rb` (build_cmd: [])."
        ),
        notes="Wave 2 Ruby target; skipped cleanly when `ruby` is absent on host.",
    ),
    TargetDef(
        target_id="dart",
        kind="language",
        wave=2,
        display_name="Dart",
        languages=("dart",),
        required_tools=("dart",),
        applicable_specs=("ledger",),
        expected_ast_exts=(".dart",),
        build_hint=(
            "Dart SDK stdlib only (ZERO pub get); run via `dart run bin/main.dart` or compile with "
            "`dart compile exe bin/main.dart -o bin/app`."
        ),
        notes="Wave 2 Dart target; skipped cleanly when `dart` is absent on host.",
    ),
)

TARGETS: dict[str, TargetDef] = {target.target_id: target for target in _TARGET_LIST}


def get_target(target_id: str) -> TargetDef:
    """Return the TargetDef for `target_id` or raise KeyError."""
    if target_id not in TARGETS:
        valid = ", ".join(TARGETS.keys())
        raise KeyError(f"Unknown target_id {target_id!r}. Valid targets: {valid}")
    return TARGETS[target_id]


def _normalize_wave(wave: str | int) -> str:
    val = str(wave).strip().lower()
    if val in ("1", "2", "all"):
        return val
    raise ValueError(f"Invalid wave {wave!r}; expected '1', '2', or 'all'.")


def select_targets(
    wave: str | int = "1",
    target_ids: list[str] | None = None,
) -> list[TargetDef]:
    """Select ordered targets by explicit `target_ids` or by `wave` ('1' | '2' | 'all')."""
    norm_wave = _normalize_wave(wave)
    if target_ids is not None:
        selected: list[TargetDef] = []
        seen: set[str] = set()
        for raw_id in target_ids:
            tid = raw_id.strip()
            if not tid or tid in seen:
                continue
            seen.add(tid)
            selected.append(get_target(tid))
        return selected

    if norm_wave == "all":
        return list(TARGETS.values())
    wave_num = int(norm_wave)
    return [t for t in TARGETS.values() if t.wave == wave_num]


def select_matrix_pairs(
    wave: str | int = "1",
    target_ids: list[str] | None = None,
    spec_ids: list[str] | None = None,
) -> list[tuple[TargetDef, str]]:
    """Return ordered `(TargetDef, spec_id)` pairs filtered by targets and optional `spec_ids`."""
    allowed_specs: set[str] | None = None
    if spec_ids is not None:
        allowed_specs = set()
        for raw_spec in spec_ids:
            sid = raw_spec.strip()
            if not sid:
                continue
            if sid not in KNOWN_SPEC_IDS:
                valid = ", ".join(KNOWN_SPEC_IDS)
                raise ValueError(f"Unknown spec_id {sid!r}. Valid specs: {valid}")
            allowed_specs.add(sid)

    targets = select_targets(wave=wave, target_ids=target_ids)
    pairs: list[tuple[TargetDef, str]] = []
    for target in targets:
        for spec_id in target.applicable_specs:
            if allowed_specs is None or spec_id in allowed_specs:
                pairs.append((target, spec_id))
    return pairs
