pub(crate) const PRE_TOOL_USE_PY_FALLBACK: &str = r##"

def parse_tool_list(raw):
    items = set()
    if isinstance(raw, (list, tuple, set)):
        for x in raw:
            if isinstance(x, str) and x.strip():
                items.add(x.strip().lower())
    elif isinstance(raw, str) and raw.strip():
        s = raw.strip()
        if s.startswith("["):
            try:
                arr = json.loads(s)
                if isinstance(arr, list):
                    return parse_tool_list(arr)
            except Exception:
                pass
        for part in s.split(","):
            if part.strip():
                items.add(part.strip().lower())
    return items


def agent_home_dir():
    return os.path.expanduser(os.environ.get("AICE_AGENT_HOME") or os.environ.get("HOME") or "~")


def has_mcp_aice_configured(is_agy):
    home = agent_home_dir()
    has_override = bool((os.environ.get("AICE_AGENT_HOME") or "").strip())
    app_dir = os.path.join(home, ".gemini", "antigravity-cli") if has_override else os.path.expanduser(os.environ.get("ANTIGRAVITY_APP_DATA_DIR") or os.path.join(home, ".gemini", "antigravity-cli"))
    schema_dirs = [
        os.path.join(app_dir, "mcp", "aice"),
        os.path.join(home, ".gemini", "antigravity-cli", "mcp", "aice"),
        os.path.join(home, ".gemini", "antigravity", "mcp", "aice"),
    ]
    if any(os.path.isdir(d) for d in schema_dirs):
        return True
    json_cfgs = [
        os.path.join(home, ".gemini", "settings.json"),
        os.path.join(home, ".gemini", "config", "mcp_config.json"),
    ]
    if not is_agy:
        claude_dir = os.path.expanduser(os.environ.get("CLAUDE_CONFIG_DIR") or "")
        if claude_dir and not os.environ.get("AICE_AGENT_HOME"):
            json_cfgs.append(os.path.join(claude_dir, ".claude.json"))
        json_cfgs.append(os.path.join(home, ".claude.json"))
    for p in json_cfgs:
        if not os.path.isfile(p):
            continue
        try:
            with open(p, "r", encoding="utf-8") as fh:
                data = json.loads(strip_jsonc(fh.read()))
            if isinstance(data, dict):
                for key in ("mcpServers", "mcp"):
                    m = data.get(key)
                    if isinstance(m, dict) and "aice" in m:
                        return True
        except Exception:
            continue
    return False


def is_subagent_no_aice(payload, mode, is_agy):
    try:
        for k in ("available_tools", "availableTools", "tools", "allowed_tools", "allowedTools"):
            if k in payload:
                tset = parse_tool_list(payload.get(k))
                if tset:
                    has_mcp = any("aice_" in t or t == "call_mcp_tool" for t in tset)
                    has_sh = any(t in SHELL_TOOLS for t in tset)
                    if mode == "mcp" and not has_mcp:
                        return True
                    if mode == "cli" and not has_sh:
                        return True
                    if mode == "both" and not has_mcp and not has_sh:
                        return True
        env_tools = parse_tool_list(os.environ.get("AICE_CALLER_TOOLS") or "")
        if env_tools:
            has_mcp = any("aice_" in t or t == "call_mcp_tool" for t in env_tools)
            has_sh = any(t in SHELL_TOOLS for t in env_tools)
            if (mode == "mcp" and not has_mcp) or (mode == "cli" and not has_sh) or (mode == "both" and not has_mcp and not has_sh):
                return True
        for k in ("agent_name", "agentName", "subagent_type", "subagentType", "role"):
            v = payload.get(k)
            if isinstance(v, str) and v.strip().lower() in READONLY_SUBAGENT_ROLES:
                return True
        perm = str(payload.get("permission_mode") or payload.get("permissionMode") or "").strip().lower()
        if perm in ("readonly", "read_only", "plan"):
            return True
        for ek in ("ANTIGRAVITY_AGENT_NAME", "AICE_AGENT_ROLE", "CLAUDE_AGENT_NAME"):
            ev = (os.environ.get(ek) or "").strip().lower()
            if ev in READONLY_SUBAGENT_ROLES:
                return True
        last_in = str(payload.get("lastUserInput") or payload.get("last_user_input") or "").strip().lower()
        if last_in and (
            re.match(r"^/(?:qa|research)(?:\s|$)", last_in)
            or re.match(r"^(?:role|subagent)\s*[:=]\s*(?:teamwork_interviewer|interviewer|fast-scout|scout-repo|explorer_readonly|qa|research|researcher)(?:\s|$)", last_in)
        ):
            return True
        conv_id = str(payload.get("conversationId") or payload.get("conversation_id") or os.environ.get("ANTIGRAVITY_CONVERSATION_ID") or "").strip()
        if conv_id:
            home = agent_home_dir()
            has_override = bool((os.environ.get("AICE_AGENT_HOME") or "").strip())
            app_dir = os.path.join(home, ".gemini", "antigravity-cli") if has_override else os.path.expanduser(os.environ.get("ANTIGRAVITY_APP_DATA_DIR") or os.path.join(home, ".gemini", "antigravity-cli"))
            db_path = os.environ.get("AICE_CONVERSATION_DB") or os.path.join(app_dir, "conversation_summaries.db")
            if os.path.isfile(db_path):
                conn = None
                try:
                    uri_path = db_path.replace("%", "%25").replace("?", "%3F").replace("#", "%23")
                    conn = sqlite3.connect(f"file:{uri_path}?mode=ro", uri=True, timeout=0.05)
                    row = conn.execute("SELECT agent_name, nesting_depth FROM conversation_summaries WHERE conversation_id = ? LIMIT 1", (conv_id,)).fetchone()
                    if row and str(row[0] or "").strip().lower() in READONLY_SUBAGENT_ROLES:
                        return True
                except Exception:
                    pass
                finally:
                    if conn is not None:
                        try:
                            conn.close()
                        except Exception:
                            pass
        if mode == "mcp" and not has_mcp_aice_configured(is_agy):
            return True
    except Exception:
        return False
    return False


def extract_apply_patch_paths(inp):
    txt = first_str(inp, {"patch", "input", "cmd", "command", "content", "diff"}) or ""
    paths = []
    for line in txt.splitlines():
        s = line.strip()
        for pfx in ("*** Update File:", "*** Add File:", "*** Delete File:", "*** Move to:"):
            if s.startswith(pfx):
                cand = s[len(pfx):].strip()
                if cand:
                    paths.append(cand)
                break
    return paths


def extract_target_paths(low_tool, inp, cwd):
    raws = []
    if low_tool in ("apply_patch", "patch"):
        raws.extend(extract_apply_patch_paths(inp))
    single = first_str(inp, {
        "path", "filepath", "targetfile", "absolutepath", "file", "notebookpath",
        "searchpath", "searchdirectory", "directorypath", "dirpath", "directory", "dir", "root", "folder",
    })
    if single:
        raws.append(single)
    for k, v in inp.items():
        nk = k.lower().replace("_", "").replace("-", "")
        if nk in ("paths", "files", "filepaths", "includes", "targets"):
            seq = v
            if isinstance(v, str):
                uv = unwrap_json_str(v)
                if isinstance(uv, str) and uv.startswith("["):
                    try:
                        seq = json.loads(uv)
                    except Exception:
                        seq = None
            if isinstance(seq, list):
                for item in seq:
                    if isinstance(item, str) and item.strip():
                        raws.append(unwrap_json_str(item))
    if not raws and low_tool in SEARCH_LIST_TOOLS:
        raws.append(cwd)
    out = []
    for r in raws:
        exp = expand_path_str(r)
        if exp:
            out.append(os.path.normpath(os.path.join(cwd, exp)))
    return out


def handle_file_or_search_tool(tool, low_tool, inp, cwd, payload):
    cwd_root, cwd_enabled, _ = find_aice_config(cwd)
    if cwd_enabled is False:
        log_routing_event(cwd_root or cwd, tool, cwd, "fallback", "disabled_project")
        allow()
    targets = extract_target_paths(low_tool, inp, cwd)
    if not targets:
        allow()
    is_read = low_tool in READ_SEARCH_LIST_TOOLS
    governed = []
    fb_reason, fb_root, fb_target = None, cwd_root, targets[0]
    for t in targets:
        if is_exempt_path(t):
            fb_reason = fb_reason or "exempt_aice_file"
            continue
        if is_multimodal_or_binary(t):
            fb_reason, fb_target = fb_reason or "multimodal_or_binary", t
            continue
        t_root, t_enabled, t_mode = find_aice_config(t)
        if t_enabled is False:
            fb_reason, fb_root, fb_target = "disabled_project", t_root, t
            continue
        if is_read and cwd_root and cwd_enabled and not inside_root(cwd_root, t):
            fb_reason = "cross_repo_read" if (t_root and t_enabled) else "external_path"
            fb_target = t
            continue
        if not t_root or not t_enabled or not inside_root(t_root, t):
            fb_reason, fb_target = fb_reason or "external_path", t
            continue
        governed.append((t, t_root, t_mode))
    if not governed:
        if fb_reason and (fb_root or fb_reason == "disabled_project"):
            log_routing_event(fb_root or cwd, tool, fb_target, "fallback", fb_reason)
        allow()
    gov_target, gov_root, gov_mode = governed[0]
    if is_subagent_no_aice(payload, gov_mode, IS_AGY_PROTOCOL):
        log_routing_event(gov_root, tool, gov_target, "fallback", "subagent_no_aice")
        allow()
    log_routing_event(gov_root, tool, gov_target, "hook_blocked", "native_file_tool")
    deny(gov_mode, tool)
"##;
