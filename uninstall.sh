#!/usr/bin/env bash
# ==============================================================================
# AICE Universal Linux Uninstaller (uninstall.sh)
# Cleanly removes AICE global binary, CLI agent MCP/prompt wiring, Zsh startup
# cheatsheet, telemetry state (~/.aice), and all project aice.config.json files.
# ==============================================================================
set -euo pipefail

AUTO_YES=0
KEEP_PROJECT_CONFIGS=0
KEEP_TELEMETRY=0
KEEP_AGENTS=0
DRY_RUN=0
PROJECTS_DIR="${AICE_PROJECTS_DIR:-${HOME}}"

print_help() {
  cat <<'EOF'
Usage: ./uninstall.sh [options]

Options:
  -y, --yes                    Auto-confirm all removal steps
      --projects-dir <dir>     Root directory to scan and remove project aice.config.json files (default: $HOME)
      --keep-project-configs   Do not delete aice.config.json files across projects (implies --keep-telemetry unless --purge-telemetry is passed)
      --keep-telemetry         Keep ~/.aice telemetry data (gains.jsonl)
      --purge-telemetry        Force deletion of ~/.aice telemetry data even when --keep-project-configs is set
      --keep-agents            Skip removing AICE MCP & system prompt entries from CLI agents
      --dry-run                Print actions that would be performed without mutating disk
  -h, --help                   Display this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    -y|--yes)
      AUTO_YES=1
      shift
      ;;
    --projects-dir)
      if [[ $# -lt 2 ]]; then
        printf 'Error: --projects-dir requires a directory argument\n' >&2
        exit 1
      fi
      PROJECTS_DIR="$2"
      shift 2
      ;;
    --projects-dir=*)
      PROJECTS_DIR="${1#*=}"
      shift
      ;;
    --keep-project-configs)
      KEEP_PROJECT_CONFIGS=1
      KEEP_TELEMETRY=1
      shift
      ;;
    --keep-telemetry)
      KEEP_TELEMETRY=1
      shift
      ;;
    --purge-telemetry)
      KEEP_TELEMETRY=0
      shift
      ;;
    --keep-agents)
      KEEP_AGENTS=1
      shift
      ;;
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    -h|--help)
      print_help
      exit 0
      ;;
    *)
      printf 'Error: Unknown option "%s"\n' "$1" >&2
      print_help >&2
      exit 1
      ;;
  esac
done

SCRIPT_SOURCE="${BASH_SOURCE[0]:-}"
if [[ -n "$SCRIPT_SOURCE" ]] && [[ -e "$SCRIPT_SOURCE" ]]; then
  SCRIPT_DIR="$(cd "$(dirname "$SCRIPT_SOURCE")" && pwd)"
else
  SCRIPT_DIR="/nonexistent-aice-script-dir"
fi

log_info()  { printf '\033[1;36m[AICE]\033[0m %s\n' "$*"; }
log_ok()    { printf '\033[1;32m[✔]\033[0m %s\n' "$*"; }
log_warn()  { printf '\033[1;33m[!]\033[0m %s\n' "$*"; }
log_err()   { printf '\033[1;31m[✘]\033[0m %s\n' "$*" >&2; }

run_cmd() {
  if [[ "$DRY_RUN" -eq 1 ]]; then
    printf '  [dry-run] %s\n' "$*"
    return 0
  fi
  "$@"
}

# Pure POSIX mawk-compatible fence-aware markdown directive stripper.
# Returns 0 if file was modified/deleted, 1 if unchanged.
strip_aice_markdown_file() {
  local mdfile="$1"
  local clean_empty_dirs="${2:-0}"
  [[ -f "$mdfile" ]] || return 1

  local tmp_file
  tmp_file="$(mktemp "${mdfile}.tmp.XXXXXX")"

  local changed=0
  if awk '
    function ltrim(s) { sub(/^[ \t]+/, "", s); return s }
    function rtrim(s) { sub(/[ \t\r]+$/, "", s); return s }
    function trim(s)  { return rtrim(ltrim(s)) }
    function count_lead(s, ch,    n) {
      n = 0
      while (substr(s, n + 1, 1) == ch) n++
      return n
    }
    function parse_fence(raw,    indent, trimmed, ch, cnt, rest) {
      trimmed = raw
      sub(/^[ \t]+/, "", trimmed)
      indent = length(raw) - length(trimmed)
      if (indent > 3) return 0
      ch = substr(trimmed, 1, 1)
      if (ch != "`" && ch != "~") return 0
      cnt = count_lead(trimmed, ch)
      if (cnt < 3) return 0
      rest = substr(trimmed, cnt + 1)
      f_ch = ch; f_cnt = cnt; f_rest = rest
      return 1
    }
    function is_aice_start(s,    t, low) {
      t = trim(s)
      if (t ~ /^<!--[ \t]*AICE:START([ \t]+v[0-9A-Za-z._-]+)?[ \t]*-->$/) return 1
      low = tolower(t)
      if (low ~ /^##[ \t]+aice/ && (index(low, "- mandatory") > 0 || index(low, "cheat-card") > 0)) return 1
      return 0
    }
    function is_aice_end(s,    t) {
      t = trim(s)
      return (t ~ /^<!--[ \t]*AICE:END[ \t]*-->$/) ? 1 : 0
    }
    function is_non_aice_heading(s,    t, low) {
      t = ltrim(s)
      if (!(t ~ /^(#|##)[ \t]+/)) return 0
      low = tolower(t)
      if (low ~ /^##[ \t]+aice($|[ \t(:-])/) return 0
      return 1
    }
    BEGIN {
      fence_ch = ""; fence_len = 0; active = 0; had_dir = 0; n_out = 0; prev_blank = 1
    }
    {
      raw = $0
      sub(/\r$/, "", raw)
      if (parse_fence(raw)) {
        if (fence_ch == "") {
          if (f_ch == "~" || index(f_rest, "`") == 0) {
            fence_ch = f_ch; fence_len = f_cnt
          }
        } else if (f_ch == fence_ch && f_cnt >= fence_len && f_rest ~ /^[ \t]*$/) {
          fence_ch = ""; fence_len = 0
        }
        if (!active) { out[++n_out] = raw; prev_blank = 0 }
        next
      }
      if (fence_ch == "") {
        if (!active) {
          if (is_aice_start(raw)) { active = 1; had_dir = 1; next }
        } else {
          if (is_aice_end(raw)) { active = 0; next }
          if (is_non_aice_heading(raw)) {
            active = 0
            if (n_out > 0 && out[n_out] != "") out[++n_out] = ""
            out[++n_out] = raw
            prev_blank = 0
            next
          }
          next
        }
      }
      if (raw ~ /^[ \t]*$/) {
        if (n_out > 0 && !prev_blank) { out[++n_out] = ""; prev_blank = 1 }
      } else {
        out[++n_out] = raw; prev_blank = 0
      }
    }
    END {
      while (n_out > 0 && out[n_out] == "") n_out--
      if (!had_dir && n_out > 0) exit 2
      for (i = 1; i <= n_out; i++) print out[i]
    }
  ' "$mdfile" > "$tmp_file"; then
    changed=1
  else
    rc=$?
    rm -f "$tmp_file"
    if [[ "$rc" -eq 2 ]]; then
      return 1
    fi
    return "$rc"
  fi

  if [[ "$changed" -eq 1 ]]; then
    if [[ ! -s "$tmp_file" ]] || [[ -z "$(tr -d '[:space:]' < "$tmp_file")" ]]; then
      rm -f "$tmp_file" "$mdfile"
      if [[ "$clean_empty_dirs" -eq 1 ]]; then
        local rdir rbase
        rdir="$(dirname "$mdfile")"
        rbase="$(basename "$rdir")"
        case "$rbase" in
          .claude|.codex|.agents|.gemini|rules)
            rmdir "$rdir" 2>/dev/null || true
            ;;
        esac
      fi
    else
      mv "$tmp_file" "$mdfile"
    fi
    return 0
  fi
  rm -f "$tmp_file"
  return 1
}

strip_zshrc_cheatsheet() {
  local rc_file="$1"
  local tmp_file
  tmp_file="$(mktemp "${rc_file}.tmp.XXXXXX")"
  awk '
    BEGIN { in_blk = 0; blank_pending = 0 }
    /^# >>> aice-cheatsheet >>>[[:space:]]*$/ { in_blk = 1; next }
    in_blk && /^# <<< aice-cheatsheet <<<[[:space:]]*$/ { in_blk = 0; blank_pending = 1; next }
    in_blk { next }
    blank_pending && /^[[:space:]]*$/ { blank_pending = 0; next }
    { blank_pending = 0; print }
  ' "$rc_file" > "$tmp_file"
  mv "$tmp_file" "$rc_file"
}

is_in_aice_repo() {
  local d="$1"
  if [[ -d "$d" ]]; then
    d="$(cd -- "$d" 2>/dev/null && pwd -P)" || return 1
  fi
  while [[ -n "$d" && "$d" != "/" && "$d" != "." ]]; do
    if [[ -f "${d}/Cargo.toml" && -f "${d}/crates/aice-cli/src/main.rs" ]]; then
      return 0
    fi
    d="$(dirname -- "$d")"
  done
  return 1
}

log_info "Starting AICE uninstallation (dry_run=${DRY_RUN}, auto_yes=${AUTO_YES})..."

# ── Step 1: Unwire CLI Coding Agents (aice agents remove) ─────────────────────
if [[ "$KEEP_AGENTS" -eq 0 ]]; then
  AICE_RUNNER=""
  if [[ -x "${HOME}/.local/bin/aice" ]]; then
    AICE_RUNNER="${HOME}/.local/bin/aice"
  elif command -v aice >/dev/null 2>&1; then
    AICE_RUNNER="$(command -v aice)"
  elif [[ -x "${SCRIPT_DIR}/target/release/aice" ]]; then
    AICE_RUNNER="${SCRIPT_DIR}/target/release/aice"
  fi

strip_agent_configs_fallback() {
  command -v python3 >/dev/null 2>&1 || return 0
  local agent_home="${AICE_AGENT_HOME:-${HOME}}"
  local claude_cfg=""
  if [[ -z "${AICE_AGENT_HOME:-}" ]] && [[ -n "${CLAUDE_CONFIG_DIR:-}" ]]; then
    claude_cfg="${CLAUDE_CONFIG_DIR}"
  fi
  python3 - "$agent_home" "$claude_cfg" <<'PY'
import json, os, shlex, stat, sys

home = sys.argv[1]
claude_cfg = sys.argv[2]

def strip_jsonc(s):
    if s.startswith("\ufeff"):
        s = s[1:]
    out, i, n, in_str = [], 0, len(s), False
    while i < n:
        ch = s[i]
        if in_str:
            out.append(ch)
            if ch == "\\" and i + 1 < n:
                i += 1
                out.append(s[i])
            elif ch == '"':
                in_str = False
            i += 1
            continue
        if ch == '"':
            in_str = True
            out.append(ch)
            i += 1
        elif ch == "/" and i + 1 < n and s[i + 1] == "/":
            i += 2
            while i < n and s[i] not in ("\n", "\r"):
                i += 1
        elif ch == "/" and i + 1 < n and s[i + 1] == "*":
            i += 2
            while i + 1 < n and not (s[i] == "*" and s[i + 1] == "/"):
                i += 1
            i = i + 2 if i + 1 < n else n
        else:
            out.append(ch)
            i += 1
    cleaned = "".join(out)
    # Strip trailing commas outside strings for JSONC tolerance
    res, j, m, in_s = [], 0, len(cleaned), False
    while j < m:
        c = cleaned[j]
        if in_s:
            res.append(c)
            if c == "\\" and j + 1 < m:
                j += 1
                res.append(cleaned[j])
            elif c == '"':
                in_s = False
            j += 1
            continue
        if c == '"':
            in_s = True
            res.append(c)
            j += 1
        elif c == ",":
            k = j + 1
            while k < m and cleaned[k] in " \t\r\n":
                k += 1
            if k < m and cleaned[k] in "}]":
                j += 1
                continue
            res.append(c)
            j += 1
        else:
            res.append(c)
            j += 1
    return "".join(res)

def atomic_write(path, content):
    real = os.path.realpath(path)
    tmp = f"{real}.aice.uninstall.{os.getpid()}.tmp"
    orig_mode = stat.S_IMODE(os.stat(real).st_mode)
    relaxed = False
    try:
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, orig_mode | 0o200)
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as fh:
                fh.write(content)
                fh.flush()
        except Exception:
            try:
                os.unlink(tmp)
            except OSError:
                pass
            raise
        if not (orig_mode & 0o200):
            os.chmod(real, orig_mode | 0o200)
            relaxed = True
        os.replace(tmp, real)
        os.chmod(real, orig_mode)
    except OSError:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        if relaxed:
            try:
                os.chmod(real, orig_mode)
            except OSError:
                pass

def is_aice_hook_cmd(cmd):
    if not isinstance(cmd, str):
        return False
    if ".aice/hooks/pre_tool_use.py" in cmd.replace("\\", "/"):
        return True
    s = cmd.strip()
    if s.startswith(("'", '"')):
        try:
            toks = shlex.split(s)
        except ValueError:
            toks = s.split()
    else:
        toks = s.split()
    if len(toks) < 3:
        return False
    base = toks[0].replace("\\", "/").rsplit("/", 1)[-1].lower()
    if base.endswith(".exe"):
        base = base[:-4]
    return base == "aice" and toks[1] == "agents" and toks[2] == "hook"

def is_aice_hook_entry(entry):
    if not isinstance(entry, dict):
        return False
    if is_aice_hook_cmd(entry.get("command")):
        return True
    hooks = entry.get("hooks")
    if isinstance(hooks, list):
        return any(isinstance(h, dict) and is_aice_hook_cmd(h.get("command")) for h in hooks)
    return False

def clean_json_file(raw_path, prune_mcp=False, is_agy_hooks=False):
    if not os.path.isfile(raw_path):
        return
    try:
        data = json.loads(strip_jsonc(open(raw_path, "r", encoding="utf-8").read()))
    except Exception:
        return
    if not isinstance(data, dict):
        return
    changed = False
    if is_agy_hooks:
        for k in list(data.keys()):
            v = data.get(k)
            if k == "aice-guard" or (
                isinstance(v, dict) and isinstance(v.get("PreToolUse"), list)
                and any(is_aice_hook_entry(e) for e in v["PreToolUse"])
            ):
                del data[k]
                changed = True
    else:
        for key in ("mcpServers", "mcp"):
            m = data.get(key)
            if isinstance(m, dict) and "aice" in m:
                del m["aice"]
                changed = True
                if prune_mcp and not m:
                    del data[key]
        hooks = data.get("hooks")
        if isinstance(hooks, dict) and isinstance(hooks.get("PreToolUse"), list):
            kept = [e for e in hooks["PreToolUse"] if not is_aice_hook_entry(e)]
            if len(kept) != len(hooks["PreToolUse"]):
                changed = True
                if kept:
                    hooks["PreToolUse"] = kept
                else:
                    del hooks["PreToolUse"]
                if not hooks:
                    del data["hooks"]
    if changed:
        atomic_write(raw_path, json.dumps(data, indent=2, sort_keys=True) + "\n")

claude_dirs = [os.path.join(home, ".claude")]
claude_jsons = [os.path.join(home, ".claude.json")]
if claude_cfg:
    claude_dirs.append(claude_cfg)
    claude_jsons.append(os.path.join(claude_cfg, ".claude.json"))

for cj in claude_jsons:
    clean_json_file(cj, prune_mcp=False)
for cd in claude_dirs:
    clean_json_file(os.path.join(cd, "settings.json"), prune_mcp=True)

clean_json_file(os.path.join(home, ".gemini", "settings.json"), prune_mcp=True)
clean_json_file(os.path.join(home, ".gemini", "config", "mcp_config.json"), prune_mcp=False)
clean_json_file(os.path.join(home, ".gemini", "config", "hooks.json"), is_agy_hooks=True)
clean_json_file(os.path.join(home, ".config", "opencode", "opencode.json"), prune_mcp=True)
clean_json_file(os.path.join(home, ".cursor", "mcp.json"), prune_mcp=False)

codex_toml = os.path.join(home, ".codex", "config.toml")
if os.path.isfile(codex_toml):
    try:
        raw = open(codex_toml, "r", encoding="utf-8").read()
        out, in_aice, found = [], False, False
        for line in raw.splitlines():
            t = line.strip().split("#", 1)[0].strip()
            if t == "[mcp_servers.aice]":
                in_aice, found = True, True
                continue
            if in_aice:
                if t.startswith("[") and t.endswith("]"):
                    in_aice = False
                    out.append(line)
                continue
            out.append(line)
        if found:
            text = "\n".join(out).strip()
            if not text:
                os.unlink(codex_toml)
            else:
                atomic_write(codex_toml, text + "\n")
    except Exception:
        pass

goose_yaml = os.path.join(home, ".config", "goose", "config.yaml")
if os.path.isfile(goose_yaml):
    try:
        raw = open(goose_yaml, "r", encoding="utf-8").read()
        out, in_ext, in_aice, found = [], False, False, False
        for line in raw.splitlines():
            indent = len(line) - len(line.lstrip())
            t = line.strip()
            if not t or t.startswith("#"):
                if not in_aice:
                    out.append(line)
                continue
            if indent == 0:
                in_aice = False
                in_ext = t.startswith("extensions:")
                out.append(line)
            elif in_ext and indent <= 2 and t.startswith("aice:"):
                in_aice, found = True, True
            elif in_aice and indent > 2:
                continue
            else:
                in_aice = False
                out.append(line)
        if found:
            atomic_write(goose_yaml, "\n".join(out).rstrip() + "\n")
    except Exception:
        pass

aider_yaml = os.path.join(home, ".aider.conf.yml")
conv_path = os.path.join(home, ".aider", "CONVENTIONS.md")
if os.path.isfile(aider_yaml):
    try:
        raw = open(aider_yaml, "r", encoding="utf-8").read()
        lines = raw.splitlines()
        out, i, found = [], 0, False
        while i < len(lines):
            line = lines[i]
            indent = len(line) - len(line.lstrip())
            t = line.strip()
            if indent == 0 and t.startswith("read:"):
                rest = t[5:].strip()
                items = []
                if not rest:
                    i += 1
                    while i < len(lines) and (not lines[i].strip() or lines[i].startswith((" ", "\t"))):
                        st = lines[i].strip()
                        if st.startswith("-"):
                            u = st[1:].strip().strip("'\"")
                            if u == conv_path:
                                found = True
                            elif u:
                                items.append(u)
                        i += 1
                else:
                    if rest.startswith("[") and rest.endswith("]"):
                        for item in rest[1:-1].split(","):
                            u = item.strip().strip("'\"")
                            if u == conv_path:
                                found = True
                            elif u:
                                items.append(u)
                    else:
                        u = rest.strip("'\"")
                        if u == conv_path:
                            found = True
                        elif u:
                            items.append(u)
                    i += 1
                if items:
                    out.append("read:")
                    for it in items:
                        out.append(f"  - {it}")
                continue
            out.append(line)
            i += 1
        if found:
            text = "\n".join(out).strip()
            if not text:
                os.unlink(aider_yaml)
            else:
                atomic_write(aider_yaml, text + "\n")
    except Exception:
        pass
PY
}

  if [[ -n "$AICE_RUNNER" ]]; then
    log_info "Removing AICE MCP & system prompt configurations from CLI coding agents..."
    if [[ "$DRY_RUN" -eq 1 ]]; then
      printf '  [dry-run] %s agents remove\n' "$AICE_RUNNER"
    else
      if ! "$AICE_RUNNER" agents remove; then
        log_warn "aice agents remove returned non-zero status; applying fallback agent config cleanup"
        strip_agent_configs_fallback
      fi
      log_ok "Removed AICE CLI coding agent integrations"
    fi
  else
    log_info "No aice runner found for 'aice agents remove'; applying fallback agent config cleanup."
    if [[ "$DRY_RUN" -eq 1 ]]; then
      printf '  [dry-run] strip AICE MCP/hook entries from agent configs via python3 fallback\n'
    else
      strip_agent_configs_fallback
    fi
  fi

  AGENT_HOME="${AICE_AGENT_HOME:-${HOME}}"
  GLOBAL_MD_TARGETS=(
    "${AGENT_HOME}/.claude/CLAUDE.md"
    "${AGENT_HOME}/.gemini/GEMINI.md"
    "${AGENT_HOME}/.gemini/config/GEMINI.md"
    "${AGENT_HOME}/.gemini/antigravity-cli/GEMINI.md"
    "${AGENT_HOME}/.codex/AGENTS.md"
    "${AGENT_HOME}/.codex/CODEX.md"
    "${AGENT_HOME}/.codex/instructions.md"
    "${AGENT_HOME}/.config/opencode/AGENTS.md"
    "${AGENT_HOME}/.aider/CONVENTIONS.md"
  )
  if [[ -z "${AICE_AGENT_HOME:-}" ]] && [[ -n "${CLAUDE_CONFIG_DIR:-}" ]]; then
    GLOBAL_MD_TARGETS+=("${CLAUDE_CONFIG_DIR}/CLAUDE.md")
  fi
  if [[ "$DRY_RUN" -eq 1 ]]; then
    printf '  [dry-run] strip global agent AICE directives and orphan markdown files\n'
  else
    for gmd in "${GLOBAL_MD_TARGETS[@]}"; do
      strip_aice_markdown_file "$gmd" 0 || true
    done
  fi

  if [[ -f "${AGENT_HOME}/.gemini/config/rules/aice.md" ]]; then
    run_cmd rm -f "${AGENT_HOME}/.gemini/config/rules/aice.md"
    log_ok "Removed global Antigravity rule: ${AGENT_HOME}/.gemini/config/rules/aice.md"
  fi
  if [[ -f "${AGENT_HOME}/.gemini/rules/aice.md" ]]; then
    run_cmd rm -f "${AGENT_HOME}/.gemini/rules/aice.md"
    log_ok "Removed global Gemini rule: ${AGENT_HOME}/.gemini/rules/aice.md"
  fi
  for mcp_dir in "${AGENT_HOME}/.gemini/antigravity-cli/mcp/aice" "${AGENT_HOME}/.gemini/antigravity/mcp/aice"; do
    if [[ -d "$mcp_dir" ]]; then
      run_cmd rm -rf "$mcp_dir"
      log_ok "Removed stale Antigravity MCP directory: ${mcp_dir}"
    fi
  done
  if [[ "$DRY_RUN" -eq 0 ]]; then
    for empty_dir in \
      "${AGENT_HOME}/.gemini/config/rules" \
      "${AGENT_HOME}/.gemini/config" \
      "${AGENT_HOME}/.gemini/antigravity-cli/mcp" \
      "${AGENT_HOME}/.gemini/antigravity/mcp" \
      "${AGENT_HOME}/.claude" \
      "${AGENT_HOME}/.codex" \
      "${AGENT_HOME}/.config/opencode" \
      "${AGENT_HOME}/.aider" \
      "${AGENT_HOME}/.config/goose" \
      "${AGENT_HOME}/.cursor"
    do
      rmdir "$empty_dir" 2>/dev/null || true
    done
  fi
else
  log_info "Skipping CLI coding agent unwiring (--keep-agents)."
fi

# ── Step 2: Remove Zsh Startup Cheatsheet (~/.zshrc) ──────────────────────────
ZSHRC_FILE="${HOME}/.zshrc"
if [[ -f "$ZSHRC_FILE" ]]; then
  if grep -Fq "# >>> aice-cheatsheet >>>" "$ZSHRC_FILE" 2>/dev/null || grep -Fq "aice_cheatsheet" "$ZSHRC_FILE" 2>/dev/null || grep -Fq "ail_cheatsheet" "$ZSHRC_FILE" 2>/dev/null; then
    log_info "Removing AICE Zsh startup cheatsheet from ${ZSHRC_FILE}..."
    if [[ "$DRY_RUN" -eq 1 ]]; then
      printf '  [dry-run] strip # >>> aice-cheatsheet >>> block from %s\n' "$ZSHRC_FILE"
    else
      strip_zshrc_cheatsheet "$ZSHRC_FILE"
      log_ok "Removed aice_cheatsheet block from ${ZSHRC_FILE}"
    fi
  else
    log_info "No AICE cheatsheet block found in ${ZSHRC_FILE}."
  fi
fi

# ── Step 3: Remove All aice.config.json Files Across Projects ─────────────────
if [[ "$KEEP_PROJECT_CONFIGS" -eq 0 ]]; then
  if [[ -d "$PROJECTS_DIR" ]]; then
    log_info "Scanning for project aice.config.json (and .aicerc / .aice-idioms.json) files under ${PROJECTS_DIR}..."
    mapfile -t CONFIG_FILES < <(
      find "$PROJECTS_DIR" \
        \( \
          -path "$SCRIPT_DIR" -o \
          -name "node_modules" -o \
          -name ".git" -o \
          -name ".cache" -o \
          -name ".local" -o \
          -name ".npm" -o \
          -name ".pnpm-store" -o \
          -name ".cargo" -o \
          -name ".rustup" -o \
          -name ".nvm" -o \
          -name ".bun" -o \
          -name ".venv" -o \
          -name "venv" -o \
          -name ".vscode" -o \
          -name ".cursor" -o \
          -path "${HOME}/.claude" -o \
          -path "${CLAUDE_CONFIG_DIR:-${HOME}/.claude}" -o \
          -path "${HOME}/.gemini" -o \
          -path "${HOME}/.codex" -o \
          -path "${HOME}/.config" -o \
          -name ".mozilla" -o \
          -name ".steam" -o \
          -name "Trash" \
        \) -prune -o \
        -type f \( -name "aice.config.json" -o -name ".aicerc" -o -name ".aicerc.json" -o -name ".aice-idioms.json" \) \
        -print 2>/dev/null || true
    )

    if [[ ${#CONFIG_FILES[@]} -gt 0 ]]; then
      REMOVED_CFGS=0
      for cfg in "${CONFIG_FILES[@]}"; do
        [[ -z "$cfg" ]] && continue
        if is_in_aice_repo "$(dirname -- "$cfg")"; then
          continue
        fi
        run_cmd rm -f "$cfg"
        log_ok "Removed project config: ${cfg}"
        REMOVED_CFGS=$((REMOVED_CFGS + 1))
      done
      log_ok "Removed ${REMOVED_CFGS} project configuration file(s) under ${PROJECTS_DIR}"
    else
      log_info "No aice.config.json files found under ${PROJECTS_DIR}."
    fi

    # Also clean any .aice-cache directories in projects
    mapfile -t CACHE_DIRS < <(
      find "$PROJECTS_DIR" \
        \( \
          -path "$SCRIPT_DIR" -o \
          -name "node_modules" -o \
          -name ".git" -o \
          -name ".cache" -o \
          -name ".local" -o \
          -name ".npm" -o \
          -name ".cargo" -o \
          -name ".rustup" -o \
          -name ".nvm" -o \
          -name ".bun" -o \
          -name ".venv" -o \
          -name "venv" \
        \) -prune -o \
        -type d -name ".aice-cache" \
        -print 2>/dev/null || true
    )
    if [[ ${#CACHE_DIRS[@]} -gt 0 ]]; then
      for cdir in "${CACHE_DIRS[@]}"; do
        [[ -z "$cdir" ]] && continue
        if is_in_aice_repo "$(dirname -- "$cdir")"; then
          continue
        fi
        run_cmd rm -rf "$cdir"
        log_ok "Removed project cache: ${cdir}"
      done
    fi

    # Also remove project-level .agents/rules/aice.md, .gemini/rules/aice.md, and .claude/rules/aice.md files
    mapfile -t PROJECT_RULE_FILES < <(
      find "$PROJECTS_DIR" \
        \( \
          -path "$SCRIPT_DIR" -o \
          -path "${HOME}/.claude" -o \
          -path "${CLAUDE_CONFIG_DIR:-${HOME}/.claude}" -o \
          -path "${HOME}/.gemini" -o \
          -path "${HOME}/.codex" -o \
          -path "${HOME}/.config" -o \
          -name "node_modules" -o \
          -name ".git" -o \
          -name ".cache" -o \
          -name ".local" -o \
          -name ".npm" -o \
          -name ".cargo" -o \
          -name ".rustup" -o \
          -name ".nvm" -o \
          -name ".bun" -o \
          -name ".venv" -o \
          -name "venv" \
        \) -prune -o \
        -type f \( -path "*/.agents/rules/aice.md" -o -path "*/.gemini/rules/aice.md" -o -path "*/.claude/rules/aice.md" \) \
        -print 2>/dev/null || true
    )
    if [[ ${#PROJECT_RULE_FILES[@]} -gt 0 ]]; then
      for rfile in "${PROJECT_RULE_FILES[@]}"; do
        [[ -z "$rfile" ]] && continue
        if is_in_aice_repo "$(dirname -- "$rfile")"; then
          continue
        fi
        run_cmd rm -f "$rfile"
        if [[ "$DRY_RUN" -eq 0 ]]; then
          rdir="$(dirname "$rfile")"
          rmdir "$rdir" 2>/dev/null || true
          rmdir "$(dirname "$rdir")" 2>/dev/null || true
        fi
        log_ok "Removed project rule file: ${rfile}"
      done
    fi

    # Strip <!-- AICE:START --> ... <!-- AICE:END --> from project AGENTS.md, CLAUDE.md, GEMINI.md, CODEX.md, etc.
    mapfile -t PROJECT_MD_FILES < <(
      find "$PROJECTS_DIR" \
        \( \
          -path "$SCRIPT_DIR" -o \
          -path "${HOME}/.claude" -o \
          -path "${CLAUDE_CONFIG_DIR:-${HOME}/.claude}" -o \
          -path "${HOME}/.gemini" -o \
          -path "${HOME}/.codex" -o \
          -path "${HOME}/.config" -o \
          -name "node_modules" -o \
          -name ".git" -o \
          -name ".cache" -o \
          -name ".local" -o \
          -name ".npm" -o \
          -name ".cargo" -o \
          -name ".rustup" -o \
          -name ".nvm" -o \
          -name ".bun" -o \
          -name ".venv" -o \
          -name "venv" \
        \) -prune -o \
        -type f \( \
          -name "AGENTS.md" -o \
          -name "CLAUDE.md" -o \
          -name "GEMINI.md" -o \
          -name ".GEMINI.md" -o \
          -name "CODEX.md" -o \
          -name ".CODEX.md" -o \
          -path "*/.codex/instructions.md" \
        \) \
        -print 2>/dev/null || true
    )
    if [[ ${#PROJECT_MD_FILES[@]} -gt 0 ]]; then
      for mdfile in "${PROJECT_MD_FILES[@]}"; do
        [[ -z "$mdfile" ]] && continue
        if is_in_aice_repo "$(dirname -- "$mdfile")"; then
          continue
        fi
        if grep -Eq "<!--[[:space:]]*AICE:START|##[[:space:]]+AICE" "$mdfile" 2>/dev/null; then
          if [[ "$DRY_RUN" -eq 1 ]]; then
            printf '  [dry-run] strip AICE directive / clean orphan markdown from %s\n' "$mdfile"
          elif strip_aice_markdown_file "$mdfile" 1; then
            log_ok "Cleaned AICE directive from project file: ${mdfile}"
          fi
        fi
      done
    fi
  else
    log_warn "Projects directory ${PROJECTS_DIR} does not exist; skipping project config scan."
  fi
else
  log_info "Skipping project aice.config.json removal (--keep-project-configs)."
fi

# ── Step 4: Remove Global Telemetry & State (~/.aice) ─────────────────────────
AICE_HOME_DIR="${AICE_HOME:-${HOME}/.aice}"
AGENT_HOOK_HOME="${AICE_AGENT_HOME:-${HOME}}/.aice/hooks"
if [[ "$KEEP_TELEMETRY" -eq 0 ]]; then
  if [[ -d "$AGENT_HOOK_HOME" ]]; then
    run_cmd rm -rf "$AGENT_HOOK_HOME"
  fi
  if [[ -d "$AICE_HOME_DIR" ]]; then
    log_info "Removing global AICE state & telemetry directory (${AICE_HOME_DIR})..."
    run_cmd rm -rf "$AICE_HOME_DIR"
    log_ok "Removed ${AICE_HOME_DIR}"
  else
    log_info "No ${AICE_HOME_DIR} directory found."
  fi
else
  if [[ -d "$AGENT_HOOK_HOME" ]]; then
    log_info "Removing hook scripts (${AGENT_HOOK_HOME}) while keeping telemetry (--keep-telemetry)..."
    run_cmd rm -rf "$AGENT_HOOK_HOME"
    if [[ "$DRY_RUN" -eq 0 ]]; then
      rmdir "$(dirname "$AGENT_HOOK_HOME")" 2>/dev/null || true
    fi
  fi
  if [[ -d "${AICE_HOME_DIR}/hooks" ]]; then
    run_cmd rm -rf "${AICE_HOME_DIR}/hooks"
    if [[ "$DRY_RUN" -eq 0 ]]; then
      rmdir "$AICE_HOME_DIR" 2>/dev/null || true
    fi
  fi
  log_info "Keeping ${AICE_HOME_DIR} telemetry directory (--keep-telemetry)."
fi

# ── Step 5: Remove Global aice / ail Binaries & Symlinks ──────────────────────
CANDIDATE_BINS=(
  "${HOME}/.local/bin/aice"
  "${HOME}/.local/bin/ail"
  "${HOME}/.cargo/bin/aice"
  "${HOME}/.cargo/bin/ail"
  "${HOME}/.bun/bin/aice"
  "${HOME}/.bun/bin/ail"
  "/usr/local/bin/aice"
  "/usr/local/bin/ail"
)

REMOVED_BINS=0
for bin_path in "${CANDIDATE_BINS[@]}"; do
  if [[ -e "$bin_path" || -L "$bin_path" ]]; then
    if [[ -w "$(dirname "$bin_path")" ]]; then
      run_cmd rm -f "$bin_path"
      log_ok "Removed binary/symlink: ${bin_path}"
      REMOVED_BINS=$((REMOVED_BINS + 1))
    else
      log_warn "Skipping ${bin_path} (directory not writable by current user)"
    fi
  fi
done

if [[ "$REMOVED_BINS" -eq 0 ]]; then
  log_info "No global aice/ail binaries or symlinks found to remove."
fi

log_ok "AICE uninstallation complete!"
