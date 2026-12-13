pub(crate) const PRE_TOOL_USE_PY_CFG: &str = r#"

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


def find_aice_config(start_path):
    cur = os.path.realpath(os.path.abspath(expand_path_str(start_path) or "."))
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
                    if isinstance(cfg, dict):
                        enabled = cfg.get("enabled", True) is not False
                        mode = str(cfg.get("mode") or "cli").strip().lower()
                        return os.path.realpath(cur), enabled, (mode if mode in ("cli", "mcp", "both") else "cli")
                except Exception:
                    return None, None, None
                return None, None, None
        pkg_path = os.path.join(cur, "package.json")
        if os.path.isfile(pkg_path):
            try:
                with open(pkg_path, "r", encoding="utf-8") as fh:
                    pkg = json.loads(fh.read().lstrip("\ufeff"))
                if isinstance(pkg, dict) and isinstance(pkg.get("aice"), dict):
                    acfg = pkg["aice"]
                    enabled = acfg.get("enabled", True) is not False
                    mode = str(acfg.get("mode") or "cli").strip().lower()
                    return os.path.realpath(cur), enabled, (mode if mode in ("cli", "mcp", "both") else "cli")
            except Exception:
                return None, None, None
        parent = os.path.dirname(cur)
        if parent == cur:
            break
        cur = parent
    return None, None, None


def find_enabled_config(start_path):
    root, enabled, mode = find_aice_config(start_path)
    return (root, mode) if (root and enabled) else (None, None)


def is_exempt_path(path_str):
    norm = path_str.replace("\\", "/")
    if os.path.basename(norm) in ("aice.config.json", ".aicerc", "instructions.md"):
        return True
    return "/mcp/" in norm and norm.endswith(".json")


def is_multimodal_or_binary(path_str):
    _, ext = os.path.splitext(path_str.lower())
    return ext in MULTIMODAL_BINARY_EXTS


def inside_root(root_real, abs_path):
    try:
        return os.path.commonpath([root_real, os.path.realpath(abs_path)]) == root_real
    except ValueError:
        return False
"#;
