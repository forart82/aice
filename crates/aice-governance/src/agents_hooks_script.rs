use crate::agents_hooks::HookMode;
use crate::agents_hooks_cfg::PRE_TOOL_USE_PY_CFG;
use crate::agents_hooks_fallback::PRE_TOOL_USE_PY_FALLBACK;
use crate::agents_hooks_rewrite::PRE_TOOL_USE_PY_REWRITE;
use crate::agents_hooks_shell::PRE_TOOL_USE_PY_SHELL;
use crate::agents_hooks_translate::PRE_TOOL_USE_PY_TRANSLATE;
use crate::rules_markdown::AICE_VERSION_STR;

pub fn render_pre_tool_use_script(default_mode: HookMode) -> String {
    let default_level = match default_mode {
        HookMode::Active => "active",
        HookMode::Off => "off",
    };
    let mut full = String::with_capacity(
        PRE_TOOL_USE_PY_HEAD.len()
            + PRE_TOOL_USE_PY_CFG.len()
            + PRE_TOOL_USE_PY_FALLBACK.len()
            + PRE_TOOL_USE_PY_SHELL.len()
            + PRE_TOOL_USE_PY_TRANSLATE.len()
            + PRE_TOOL_USE_PY_REWRITE.len()
            + PRE_TOOL_USE_PY_MAIN.len()
            + 32,
    );
    full.push_str(PRE_TOOL_USE_PY_HEAD);
    full.push_str(PRE_TOOL_USE_PY_CFG);
    full.push_str(PRE_TOOL_USE_PY_FALLBACK);
    full.push_str(PRE_TOOL_USE_PY_SHELL);
    full.push_str(PRE_TOOL_USE_PY_TRANSLATE);
    full.push_str(PRE_TOOL_USE_PY_REWRITE);
    full.push_str(PRE_TOOL_USE_PY_MAIN);
    full.replace("__AICE_VERSION__", AICE_VERSION_STR)
        .replace("__DEFAULT_LEVEL__", default_level)
}

const PRE_TOOL_USE_PY_HEAD: &str = r#"#!/usr/bin/env python3
# aice-pre-tool-use-hook v__AICE_VERSION__ default=__DEFAULT_LEVEL__
import json, os, re, shlex, sqlite3, sys, time
try:
    import fcntl
except ImportError:
    fcntl = None

DEFAULT_LEVEL = "__DEFAULT_LEVEL__"
FILE_TOOLS = {
    "read_file", "view_file", "view_file_outline", "view_code_item",
    "read_many_files", "edit_file", "write_file", "write_to_file", "replace",
    "replace_file_content", "multi_replace_file_content", "sed_file",
    "read", "edit", "write", "multiedit", "notebookedit", "apply_patch", "patch",
}
SEARCH_LIST_TOOLS = {
    "grep_search", "find_by_name", "list_dir", "list_directory",
    "search_file_content", "grep", "glob", "ls",
}
READ_SEARCH_LIST_TOOLS = {
    "read_file", "view_file", "view_file_outline", "view_code_item",
    "read_many_files", "read",
} | SEARCH_LIST_TOOLS
SHELL_TOOLS = {"bash", "run_command", "run_shell_command", "shell", "execute_command", "terminal"}
MULTIMODAL_BINARY_EXTS = {
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".ico", ".tiff", ".tif",
    ".avif", ".heic", ".heif", ".pdf", ".mp3", ".wav", ".ogg", ".flac", ".m4a",
    ".aac", ".opus", ".mp4", ".mov", ".avi", ".mkv", ".webm", ".zip", ".gz",
    ".tar", ".7z", ".rar", ".xz", ".zst", ".wasm", ".sqlite", ".sqlite3", ".db",
    ".bin", ".exe", ".dll", ".so", ".dylib", ".class", ".pyc", ".woff", ".woff2",
    ".ttf", ".otf", ".lockb",
}
READONLY_SUBAGENT_ROLES = {
    "teamwork_interviewer", "interviewer", "fast-scout", "scout-repo",
    "qa", "research", "researcher", "explorer_readonly",
}
BLOCKED_SHELL_CMDS = {"cat", "head", "tail", "nl", "sed", "awk", "grep", "rg", "find", "tee"}
WRAPPER_CMDS = {"env", "command", "time", "nice", "nohup"}
SUBSHELL_CMDS = {"sh", "bash", "zsh", "dash"}
HEREDOC_RE = re.compile(r"<<-?\s*['\"]?([A-Za-z_][A-Za-z0-9_]*)['\"]?")
IS_AGY_PROTOCOL = False


def allow():
    sys.stdout.write('{"decision": "allow"}\n' if IS_AGY_PROTOCOL else '{}\n')
    sys.exit(0)


def rewrite_allow(rewritten_cmd, cmd_key, inp):
    if IS_AGY_PROTOCOL:
        out = {
            "decision": "allow",
            "reason": "AICE auto-routed shell read",
            "overwrite": {cmd_key: rewritten_cmd},
        }
    else:
        updated = dict(inp) if isinstance(inp, dict) else {}
        updated[cmd_key] = rewritten_cmd
        out = {
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "allow",
                "updatedInput": updated,
            }
        }
    sys.stdout.write(json.dumps(out) + "\n")
    sys.exit(0)


def deny(mode, tool_label):
    if mode == "mcp":
        hint = f"AICE enabled (mode=mcp): Use aice_read/aice_splice instead of {tool_label}."
    elif mode == "both":
        hint = f"AICE enabled (mode=both): Use aice read/splice or aice_read/aice_splice instead of {tool_label}."
    else:
        hint = f"AICE enabled (mode=cli): Use aice read/splice instead of {tool_label}."
    if IS_AGY_PROTOCOL:
        out = {"decision": "deny", "reason": hint}
    else:
        out = {
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": hint,
            }
        }
    sys.stdout.write(json.dumps(out) + "\n")
    sys.exit(0)


def norm_level(raw):
    v = str(raw or "").strip().lower()
    if v in ("off", "none", "disabled"):
        return "off"
    if v in ("active", "on", "nudge", "strict"):
        return "active"
    return "active"


def unwrap_json_str(val):
    if not isinstance(val, str):
        return val
    s = val.strip()
    if len(s) >= 2 and s[0] == '"' and s[-1] == '"':
        try:
            decoded = json.loads(s)
            if isinstance(decoded, str):
                return decoded.strip()
        except Exception:
            pass
    return s


def expand_path_str(p):
    s = unwrap_json_str(p)
    return os.path.expanduser(s) if isinstance(s, str) and s else s


def first_str(inp, keys):
    for k, v in inp.items():
        if isinstance(v, str) and v.strip() and k.lower().replace("_", "").replace("-", "") in keys:
            u = unwrap_json_str(v)
            if isinstance(u, str) and u:
                return u
    return None


def first_str_with_key(inp, keys):
    for k, v in inp.items():
        if isinstance(v, str) and v.strip() and k.lower().replace("_", "").replace("-", "") in keys:
            u = unwrap_json_str(v)
            if isinstance(u, str) and u:
                return k, u
    return None, None


def routing_log_path():
    p = os.environ.get("AICE_ROUTING_TELEMETRY_PATH")
    if p and p.strip():
        return os.path.expanduser(p.strip())
    tdir = os.environ.get("AICE_TELEMETRY_DIR")
    if tdir and tdir.strip():
        return os.path.join(os.path.expanduser(tdir.strip()), "routing.jsonl")
    ahome = os.environ.get("AICE_HOME") or os.path.join(os.path.expanduser("~"), ".aice")
    return os.path.join(os.path.expanduser(ahome), "telemetry", "routing.jsonl")


def log_routing_event(project_root, tool, target, routing, reason):
    try:
        root_str = os.path.realpath(project_root) if project_root else ""
        rel_target = target or ""
        if root_str and rel_target:
            try:
                if inside_root(root_str, rel_target):
                    rel_target = os.path.relpath(os.path.realpath(rel_target), root_str)
            except Exception:
                pass
        agent = "agy" if IS_AGY_PROTOCOL else (
            "agy" if os.environ.get("ANTIGRAVITY_CONVERSATION_ID") or os.environ.get("GEMINI_CLI") else "claude"
        )
        evt = {
            "timestamp": int(time.time() * 1000),
            "projectRoot": root_str,
            "projectName": os.path.basename(root_str) if root_str else "",
            "agent": agent,
            "tool": tool,
            "target": rel_target[:256],
            "routing": routing,
            "reason": reason,
            "voluntary": False,
            "surface": "hook",
        }
        line = json.dumps(evt, separators=(",", ":")) + "\n"
        out_path = routing_log_path()
        os.makedirs(os.path.dirname(out_path), exist_ok=True)
        with open(out_path, "a", encoding="utf-8") as fh:
            if fcntl is not None:
                fcntl.flock(fh.fileno(), fcntl.LOCK_EX)
            try:
                fh.seek(0, os.SEEK_END)
                fh.write(line)
                fh.flush()
            finally:
                if fcntl is not None:
                    fcntl.flock(fh.fileno(), fcntl.LOCK_UN)
    except Exception:
        pass
"#;

const PRE_TOOL_USE_PY_MAIN: &str = r#"

def extract_cwd(payload):
    for key in ("cwd", "workspace"):
        v = payload.get(key)
        if isinstance(v, str) and v.strip():
            return os.path.abspath(expand_path_str(v))
    wps = payload.get("workspacePaths")
    if isinstance(wps, list):
        for w in wps:
            if isinstance(w, str) and w.strip():
                return os.path.abspath(expand_path_str(w))
    return os.getcwd()


def main():
    global IS_AGY_PROTOCOL
    IS_AGY_PROTOCOL = False
    level = norm_level(DEFAULT_LEVEL)
    for a in sys.argv[1:]:
        if a.startswith("--hook="):
            level = norm_level(a.split("=", 1)[1])
        elif a.lower() in ("off", "none", "disabled", "active", "on", "nudge", "strict"):
            level = norm_level(a)
    try:
        raw = sys.stdin.read()
        payload = json.loads(raw) if raw.strip() else {}
        if not isinstance(payload, dict):
            allow()
    except Exception:
        allow()
    tc = payload.get("toolCall") if isinstance(payload.get("toolCall"), dict) else None
    if tc is not None:
        IS_AGY_PROTOCOL = True
        tool = str(tc.get("name") or "").strip()
        inp = tc.get("args") if isinstance(tc.get("args"), dict) else {}
    else:
        IS_AGY_PROTOCOL = False
        tool = str(payload.get("tool_name") or payload.get("toolName") or payload.get("name") or "").strip()
        inp = payload.get("tool_input") or payload.get("toolInput") or payload.get("input") or payload.get("arguments") or {}
    if level == "off" or os.environ.get("AICE_HOOK_DISABLED") == "1":
        if os.environ.get("AICE_HOOK_DISABLED") == "1" and level != "off":
            log_routing_event(extract_cwd(payload), tool or "unknown", "", "fallback", "disabled_project")
        allow()
    low_tool = tool.lower()
    if not low_tool or "aice" in low_tool:
        allow()
    if not isinstance(inp, dict):
        inp = {}
    if low_tool == "call_mcp_tool" and str(unwrap_json_str(inp.get("ServerName") or inp.get("serverName") or "")).lower() == "aice":
        allow()
    try:
        cwd = extract_cwd(payload)
        if low_tool in FILE_TOOLS or low_tool in SEARCH_LIST_TOOLS:
            handle_file_or_search_tool(tool, low_tool, inp, cwd, payload)
        if low_tool in SHELL_TOOLS:
            cmd_key, cmd_str = first_str_with_key(inp, {"commandline", "command", "cmd"})
            if cmd_str:
                raw_cwd = first_str(inp, {"cwd", "workdir", "workingdirectory"})
                cmd_cwd = os.path.normpath(os.path.join(cwd, expand_path_str(raw_cwd))) if raw_cwd else cwd
                check_shell_command(tool, cmd_str, cmd_cwd, cmd_key or "command", inp, payload)
    except SystemExit:
        raise
    except Exception:
        allow()
    allow()


if __name__ == "__main__":
    main()
"#;
