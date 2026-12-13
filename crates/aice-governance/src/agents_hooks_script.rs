use crate::agents_hooks::HookMode;
use crate::agents_hooks_shell::PRE_TOOL_USE_PY_SHELL;
use crate::rules_markdown::AICE_VERSION_STR;

pub fn render_pre_tool_use_script(default_mode: HookMode) -> String {
    let default_level = match default_mode {
        HookMode::Strict => "strict",
        HookMode::Nudge | HookMode::Off => "nudge",
    };
    let mut full = String::with_capacity(
        PRE_TOOL_USE_PY_HEAD.len() + PRE_TOOL_USE_PY_SHELL.len() + PRE_TOOL_USE_PY_MAIN.len() + 32,
    );
    full.push_str(PRE_TOOL_USE_PY_HEAD);
    full.push_str(PRE_TOOL_USE_PY_SHELL);
    full.push_str(PRE_TOOL_USE_PY_MAIN);
    full.replace("__AICE_VERSION__", AICE_VERSION_STR)
        .replace("__DEFAULT_LEVEL__", default_level)
}

const PRE_TOOL_USE_PY_HEAD: &str = r#"#!/usr/bin/env python3
# aice-pre-tool-use-hook v__AICE_VERSION__ default=__DEFAULT_LEVEL__
import json, os, re, shlex, sys

DEFAULT_LEVEL = "__DEFAULT_LEVEL__"
FILE_TOOLS = {
    "read_file", "view_file", "view_file_outline", "view_code_item",
    "edit_file", "write_file", "write_to_file",
    "replace_file_content", "multi_replace_file_content", "sed_file",
    "read", "edit", "write", "multiedit", "notebookedit",
}
SEARCH_LIST_TOOLS = {"grep_search", "find_by_name", "list_dir", "grep", "glob", "ls"}
SHELL_TOOLS = {"bash", "run_command", "run_shell_command", "shell", "execute_command", "terminal"}
IS_AGY_PROTOCOL = False
BLOCKED_SHELL_CMDS = {"cat", "head", "tail", "sed", "awk", "grep", "rg", "find"}
WRAPPER_CMDS = {"env", "command", "time", "nice", "nohup"}
HEREDOC_RE = re.compile(r"<<-?\s*['\"]?([A-Za-z_][A-Za-z0-9_]*)['\"]?")


def allow():
    sys.stdout.write('{"decision": "allow"}\n' if IS_AGY_PROTOCOL else '{}\n')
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


def strip_jsonc(text):
    text = text.lstrip("\ufeff")
    out, i, n, in_str = [], 0, len(text), False
    while i < n:
        ch = text[i]
        if in_str:
            out.append(ch)
            if ch == "\\" and i + 1 < n:
                i += 1
                out.append(text[i])
            elif ch == '"':
                in_str = False
            i += 1
        elif ch == '"':
            in_str = True
            out.append(ch)
            i += 1
        elif ch == "/" and i + 1 < n and text[i + 1] == "/":
            while i < n and text[i] not in "\r\n":
                i += 1
        elif ch == "/" and i + 1 < n and text[i + 1] == "*":
            i += 2
            while i + 1 < n and not (text[i] == "*" and text[i + 1] == "/"):
                i += 1
            i += 2
        else:
            out.append(ch)
            i += 1
    return "".join(out)


def is_stop_boundary(d, start_dir):
    if d == start_dir:
        return False
    norm = os.path.realpath(d)
    home = os.path.realpath(os.path.expanduser("~"))
    if norm in ("/", "/home", "/Users", "/tmp", "/var/tmp", home, "/mnt", "/mnt/wsl"):
        return True
    return len(norm) == 6 and norm.startswith("/mnt/") and norm[5].isalpha()


def find_enabled_config(start_path):
    cur = os.path.realpath(os.path.abspath(start_path))
    if not os.path.isdir(cur):
        cur = os.path.dirname(cur)
    start_dir = cur
    while cur:
        if is_stop_boundary(cur, start_dir):
            break
        for cfg_name in ("aice.config.json", ".aicerc"):
            cfg_path = os.path.join(cur, cfg_name)
            if os.path.isfile(cfg_path):
                try:
                    with open(cfg_path, "r", encoding="utf-8") as fh:
                        cfg = json.loads(strip_jsonc(fh.read()))
                    if isinstance(cfg, dict) and cfg.get("enabled", True) is True:
                        mode = str(cfg.get("mode") or "cli").strip().lower()
                        return os.path.realpath(cur), (mode if mode in ("cli", "mcp", "both") else "cli")
                except Exception:
                    return None, None
                return None, None
        parent = os.path.dirname(cur)
        if parent == cur:
            break
        cur = parent
    return None, None


def is_exempt_path(path_str):
    norm = path_str.replace("\\", "/")
    if os.path.basename(norm) in ("aice.config.json", ".aicerc", "instructions.md"):
        return True
    return "/mcp/" in norm and norm.endswith(".json")


def inside_root(root_real, abs_path):
    try:
        return os.path.commonpath([root_real, os.path.realpath(abs_path)]) == root_real
    except ValueError:
        return False
"#;

const PRE_TOOL_USE_PY_MAIN: &str = r#"

def first_str(inp, keys):
    for k, v in inp.items():
        if isinstance(v, str) and v.strip() and k.lower().replace("_", "").replace("-", "") in keys:
            return v.strip()
    return None


def main():
    global IS_AGY_PROTOCOL
    IS_AGY_PROTOCOL = False
    level = DEFAULT_LEVEL
    for a in sys.argv[1:]:
        if a.startswith("--hook="):
            level = a.split("=", 1)[1].strip().lower()
        elif a in ("off", "nudge", "strict"):
            level = a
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
    if level == "off":
        allow()
    low_tool = tool.lower()
    if not low_tool or "aice" in low_tool:
        allow()
    if not isinstance(inp, dict):
        inp = {}
    if low_tool == "call_mcp_tool" and str(inp.get("ServerName") or inp.get("serverName") or "").lower() == "aice":
        allow()
    cwd = next(
        (v.strip() for v in (payload.get("cwd"), payload.get("workspace")) if isinstance(v, str) and v.strip()),
        os.getcwd(),
    )
    if low_tool in FILE_TOOLS or low_tool in SEARCH_LIST_TOOLS:
        raw_target = first_str(
            inp,
            {
                "path", "filepath", "targetfile", "absolutepath", "file", "notebookpath",
                "searchpath", "searchdirectory", "directorypath", "directory", "dir", "root", "folder",
            },
        )
        if not raw_target:
            if low_tool in SEARCH_LIST_TOOLS:
                raw_target = cwd
            else:
                allow()
        abs_target = os.path.normpath(os.path.join(cwd, raw_target))
        if is_exempt_path(abs_target):
            allow()
        root_real, mode = find_enabled_config(abs_target)
        if root_real and inside_root(root_real, abs_target):
            deny(mode, tool)
        allow()
    if level == "strict" and low_tool in SHELL_TOOLS:
        cmd_str = first_str(inp, {"commandline", "command", "cmd"})
        if cmd_str:
            raw_cwd = first_str(inp, {"cwd", "workdir", "workingdirectory"})
            cmd_cwd = os.path.normpath(os.path.join(cwd, raw_cwd)) if raw_cwd else cwd
            check_shell_command(tool, cmd_str, cmd_cwd)
    allow()


if __name__ == "__main__":
    main()
"#;
