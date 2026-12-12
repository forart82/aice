pub(crate) const PRE_TOOL_USE_PY_SHELL: &str = r#"

def strip_heredocs(command):
    kept, waiting = [], None
    for line in command.splitlines():
        if waiting is not None:
            if line.strip() == waiting:
                waiting = None
            continue
        kept.append(line)
        m = HEREDOC_RE.search(line)
        if m:
            waiting = m.group(1)
    return "\n".join(kept)


def split_shell_segments(command):
    segs, buf, quote, esc, piped, i, n = [], [], None, False, False, 0, len(command)
    while i < n:
        ch = command[i]
        if esc:
            buf.append(ch); esc = False; i += 1; continue
        if quote == "'":
            if ch == "'": quote = None
            buf.append(ch); i += 1; continue
        if ch == "\\":
            esc = True; buf.append(ch); i += 1; continue
        if quote == '"':
            if ch == '"': quote = None
            buf.append(ch); i += 1; continue
        if ch in ("'", '"'):
            quote = ch; buf.append(ch); i += 1; continue
        if ch in (";", "\n") or (ch == "&" and i + 1 < n and command[i + 1] == "&"):
            segs.append((piped, "".join(buf))); buf, piped = [], False
            i += 2 if ch == "&" else 1; continue
        if ch == "|":
            segs.append((piped, "".join(buf))); buf = []
            is_or = i + 1 < n and command[i + 1] == "|"
            piped = not is_or; i += 2 if is_or else 1; continue
        buf.append(ch); i += 1
    if buf:
        segs.append((piped, "".join(buf)))
    return segs


def extract_operands(cmd, args, redirs, is_piped):
    paths = list(redirs)
    if cmd == "find":
        for a in args:
            if a.startswith("-") or a in ("(", ")", "!", ","):
                break
            paths.append(a)
        return paths or ["."]
    if cmd in ("cat", "head", "tail"):
        skip = False
        for a in args:
            if skip: skip = False; continue
            if cmd in ("head", "tail") and a in ("-n", "-c", "--lines", "--bytes"):
                skip = True; continue
            if a == "--" or (a.startswith("-") and a != "-"):
                continue
            if a != "-":
                paths.append(a)
        return paths
    has_expr, skip, pos = False, False, []
    val_flags = {"-e", "-f", "-m", "-A", "-B", "-C", "-g", "-t", "-F", "-v", "--file", "--regexp", "--glob", "--type", "--max-count", "--context"}
    for a in args:
        if skip: skip = False; continue
        if a in ("-e", "-f", "--regexp", "--file"):
            has_expr = True; skip = True; continue
        if a in val_flags:
            skip = True; continue
        if a.startswith("-") and a != "-":
            if cmd in ("sed", "grep", "rg") and (a.startswith("-e") or a.startswith("-f")):
                has_expr = True
            continue
        pos.append(a)
    paths.extend(p for p in (pos if has_expr else pos[1:]) if p != "-")
    if not paths and cmd in ("grep", "rg") and not is_piped:
        paths.append(".")
    return paths


def check_shell_command(tool, command, cwd):
    cur_dir = os.path.abspath(cwd)
    for is_piped, seg in split_shell_segments(strip_heredocs(command)):
        s = seg.strip()
        if not s:
            continue
        try:
            tokens = shlex.split(s)
        except ValueError:
            tokens = s.split()
        redirs, clean, i = [], [], 0
        while i < len(tokens):
            tok = tokens[i]
            if tok == "<" and i + 1 < len(tokens):
                redirs.append(tokens[i + 1]); i += 2; continue
            if tok.startswith("<") and not tok.startswith("<<") and len(tok) > 1:
                redirs.append(tok[1:]); i += 1; continue
            clean.append(tok); i += 1
        idx = 0
        while idx < len(clean):
            tok = clean[idx]
            if ("=" in tok and not tok.startswith(("=", "-", "/")) and tok.split("=", 1)[0].isidentifier()) or os.path.basename(tok) in WRAPPER_CMDS:
                idx += 1
            else:
                break
        if idx >= len(clean):
            continue
        cmd, args = os.path.basename(clean[idx]), clean[idx + 1:]
        if cmd == "cd" and args:
            cur_dir = os.path.normpath(os.path.join(cur_dir, args[0]))
            continue
        if cmd == "aice" or cmd not in BLOCKED_SHELL_CMDS:
            continue
        for cand in extract_operands(cmd, args, redirs, is_piped):
            abs_p = os.path.normpath(os.path.join(cur_dir, cand))
            if is_exempt_path(abs_p):
                continue
            root_real, mode = find_enabled_config(abs_p)
            if root_real and inside_root(root_real, abs_p):
                deny(mode, f"{tool} ({cmd})")
"#;
