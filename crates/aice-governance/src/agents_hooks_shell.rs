pub(crate) const PRE_TOOL_USE_PY_SHELL: &str = r#"

REDIR_RE = re.compile(r"^(\d*)(>>|<>|&>|>&|<&|[<>])(.*)$")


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


def split_shell_chains(command):
    chains, cur, buf, quote, esc, depth, i, n = [], [], [], None, False, 0, 0, len(command)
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
        if ch in ("(", "{") and (not buf or buf[-1].isspace() or buf[-1] in ("(", "{", ";", "|", "&")):
            depth += 1; buf.append(ch); i += 1; continue
        if ch in (")", "}") and depth > 0:
            depth -= 1; buf.append(ch); i += 1; continue
        if depth == 0:
            if ch in (";", "\n"):
                cur.append((len(cur) > 0, "".join(buf))); chains.append((";", cur)); cur, buf = [], []; i += 1; continue
            if ch == "&" and i + 1 < n and command[i + 1] == "&":
                cur.append((len(cur) > 0, "".join(buf))); chains.append(("&&", cur)); cur, buf = [], []; i += 2; continue
            if ch == "|" and i + 1 < n and command[i + 1] == "|":
                cur.append((len(cur) > 0, "".join(buf))); chains.append(("||", cur)); cur, buf = [], []; i += 2; continue
            if ch == "|":
                cur.append((len(cur) > 0, "".join(buf))); buf = []; i += 1; continue
        buf.append(ch); i += 1
    if buf or cur:
        cur.append((len(cur) > 0, "".join(buf))); chains.append(("", cur))
    return chains


def is_single_balanced_group(s):
    if len(s) < 2 or (s[0], s[-1]) not in (("(", ")"), ("{", "}")):
        return False
    op_ch, cl_ch, depth, quote, esc, n = s[0], s[-1], 0, None, False, len(s)
    for i, ch in enumerate(s):
        if esc: esc = False; continue
        if quote == "'": quote = None if ch == "'" else quote; continue
        if ch == "\\": esc = True; continue
        if quote == '"': quote = None if ch == '"' else quote; continue
        if ch in ("'", '"'): quote = ch; continue
        if ch == op_ch: depth += 1
        elif ch == cl_ch:
            depth -= 1
            if depth == 0 and i < n - 1:
                return False
    return depth == 0


def unwrap_group(s):
    s = s.strip()
    while is_single_balanced_group(s):
        s = s[1:-1].strip() if s[0] == "(" else s[1:-1].strip().rstrip(";").strip()
    return s


def extract_substitutions(text):
    subs, quote, esc, i, n = [], None, False, 0, len(text)
    while i < n:
        ch = text[i]
        if esc:
            esc = False; i += 1; continue
        if quote == "'":
            if ch == "'": quote = None
            i += 1; continue
        if ch == "\\":
            esc = True; i += 1; continue
        if quote == '"':
            if ch == '"': quote = None
        elif ch in ("'", '"'):
            quote = ch; i += 1; continue
        if ch == "$" and i + 1 < n and text[i + 1] == "(":
            j, d, q2, e2 = i + 2, 1, None, False
            while j < n and d > 0:
                c2 = text[j]
                if e2: e2 = False
                elif q2 == "'": q2 = None if c2 == "'" else q2
                elif c2 == "\\": e2 = True
                elif q2 == '"': q2 = None if c2 == '"' else q2
                elif c2 in ("'", '"'): q2 = c2
                elif c2 == "(": d += 1
                elif c2 == ")": d -= 1
                j += 1
            if d == 0:
                subs.append(text[i + 2:j - 1])
                i = j; continue
        elif ch == "`":
            j, e2 = i + 1, False
            while j < n:
                if e2: e2 = False
                elif text[j] == "\\": e2 = True
                elif text[j] == "`": break
                j += 1
            if j < n:
                subs.append(text[i + 1:j])
                i = j + 1; continue
        i += 1
    return subs


def split_unquoted_redirs(seg):
    out, quote, esc, i, n = [], None, False, 0, len(seg)
    while i < n:
        ch = seg[i]
        if esc:
            out.append(ch); esc = False; i += 1; continue
        if quote == "'":
            if ch == "'": quote = None
            out.append(ch); i += 1; continue
        if ch == "\\":
            esc = True; out.append(ch); i += 1; continue
        if quote == '"':
            if ch == '"': quote = None
            out.append(ch); i += 1; continue
        if ch in ("'", '"'):
            quote = ch; out.append(ch); i += 1; continue
        if seg[i:i + 2] in ("<<",):
            out.append("<<"); i += 2; continue
        op_len = 2 if seg[i:i + 2] in (">>", "<>", "&>", ">&", "<&") else (1 if ch in ("<", ">") else 0)
        if op_len:
            k = len(out) - 1
            while k >= 0 and out[k].isdigit():
                k -= 1
            is_fd = (k < len(out) - 1) and (k < 0 or out[k].isspace())
            if out and not out[-1].isspace() and not is_fd:
                out.append(" ")
            out.append(seg[i:i + op_len]); i += op_len; continue
        out.append(ch); i += 1
    return "".join(out)


def parse_redirs_and_tokens(seg):
    pre = split_unquoted_redirs(seg)
    try:
        tokens = shlex.split(pre)
    except ValueError:
        tokens = pre.split()
    read_redirs, write_redirs, write_pairs, clean, i = [], [], [], [], 0
    while i < len(tokens):
        tok = tokens[i]
        m = REDIR_RE.match(tok)
        if m:
            fd, op, rest = m.group(1), m.group(2), m.group(3)
            if not rest and i + 1 < len(tokens):
                target, step = tokens[i + 1], 2
            else:
                target, step = rest, 1
            is_dup = op in (">&", "<&") and (bool(fd) or target.isdigit() or target == "-")
            if target and not is_dup and target != "/dev/null" and not target.startswith("&"):
                if op in ("<", "<>"):
                    read_redirs.append(target)
                if op in (">", ">>", "&>", "<>", ">&"):
                    write_redirs.append(target)
                    write_pairs.append((f"{fd}{op}", target))
            i += step
            continue
        clean.append(tok)
        i += 1
    env_assigns, idx = [], 0
    while idx < len(clean):
        tok = clean[idx]
        if "=" in tok and not tok.startswith(("=", "-", "/")) and tok.split("=", 1)[0].isidentifier():
            env_assigns.append(tok); idx += 1
        elif os.path.basename(tok) in WRAPPER_CMDS:
            idx += 1
            if os.path.basename(tok) == "nice" and idx < len(clean) and clean[idx] == "-n":
                idx += 2
            elif os.path.basename(tok) == "env":
                while idx < len(clean) and clean[idx].startswith("-"):
                    if clean[idx] in ("-u", "-C", "--unset", "--chdir"):
                        idx += 2
                    else:
                        idx += 1
        else:
            break
    if idx >= len(clean):
        return env_assigns, "", [], read_redirs, write_redirs, write_pairs
    return env_assigns, os.path.basename(clean[idx]), clean[idx + 1:], read_redirs, write_redirs, write_pairs


def extract_operands(cmd, args, read_redirs, write_redirs, is_piped):
    r_paths, w_paths = list(read_redirs), list(write_redirs)
    if cmd == "cd":
        for a in args:
            if a not in ("--", "-P", "-L", "-e", "-@"):
                return [a], w_paths
        return ["~"], w_paths
    if cmd == "tee":
        for a in args:
            if a != "--" and not (a.startswith("-") and a != "-"):
                w_paths.append(a)
        return [], w_paths
    if cmd == "find":
        i = 0
        while i < len(args):
            a = args[i]
            if a in ("-H", "-L", "-P") or a.startswith("-O"):
                i += 1; continue
            if a == "-D":
                i += 2; continue
            break
        while i < len(args):
            a = args[i]
            if a.startswith("-") or a in ("(", ")", "!", ","):
                break
            r_paths.append(a); i += 1
        return (r_paths or ["."]), w_paths
    if cmd in ("cat", "head", "tail", "nl"):
        skip = False
        for a in args:
            if skip: skip = False; continue
            if cmd in ("head", "tail") and a in ("-n", "-c", "--lines", "--bytes"):
                skip = True; continue
            if cmd == "nl" and a in ("-b", "-d", "-f", "-h", "-i", "-l", "-n", "-s", "-v", "-w"):
                skip = True; continue
            if a == "--" or (a.startswith("-") and a != "-"):
                continue
            if a != "-":
                r_paths.append(a)
        return r_paths, w_paths
    if cmd in ("python", "python3", "node"):
        if any(a in ("-c", "-e") for a in args):
            script = " ".join(args)
            if any(k in script for k in ("open(", "Path(", "write_text(", "write_bytes(", "read_text(", "read_bytes(", "writeFile", "readFile")):
                is_wr = bool(re.search(r"['\"](?:[wax][bt+]*|r\+[bt]*)['\"]", script)) or any(k in script for k in ("write_text", "write_bytes", "writeFile", "os.replace", "os.rename"))
                skip_modes = {"r", "w", "a", "x", "rb", "wb", "ab", "xb", "rt", "wt", "r+", "w+", "rb+", "wb+", "utf-8", "utf8", "ascii"}
                cands = [m.group(1) for m in re.finditer(r"(?:open|Path|readFile|readFileSync|writeFile|writeFileSync|os\.replace|os\.rename)\(\s*(?:[A-Za-z_]\w*\s*=\s*)?['\"]([^'\"]+)['\"]", script)]
                for m in re.finditer(r"(?<![bBrRuUfF])['\"]([^'\"]+)['\"]", script):
                    c = m.group(1)
                    if c not in cands and ("/" in c or "\\" in c or re.match(r"^[A-Za-z0-9_.-]+\.[A-Za-z0-9]{1,8}$", c)):
                        cands.append(c)
                for cand in cands:
                    if cand and not cand.startswith(("-", ">", "<")) and cand not in skip_modes and not any(c.isspace() for c in cand):
                        (w_paths if is_wr else r_paths).append(cand)
        return r_paths, w_paths
    has_expr, skip, pos, in_place = False, False, [], False
    val_flags = {"-e", "-f", "-m", "-A", "-B", "-C", "-g", "-t", "--file", "--regexp", "--glob", "--type", "--max-count", "--context", "--exclude", "--include", "--exclude-dir", "--include-dir"}
    eq_val_pfx = ("--file=", "--regexp=", "--glob=", "--type=", "--max-count=", "--context=", "--exclude=", "--include=", "--exclude-dir=", "--include-dir=")
    if cmd == "awk":
        val_flags = val_flags | {"-F", "-v"}
    for a in args:
        if skip: skip = False; continue
        if cmd == "sed" and (a == "-i" or a.startswith("-i") or a.startswith("--in-place")):
            in_place = True; continue
        if cmd == "awk" and a == "-i":
            skip = True; in_place = True; continue
        if a in ("-e", "-f", "--regexp", "--file"):
            has_expr = True; skip = True; continue
        if a in val_flags:
            skip = True; continue
        if a.startswith("-") and a != "-":
            if cmd in ("sed", "grep", "rg") and (a.startswith(("-e", "-f", "--regexp=", "--file="))):
                has_expr = True
            elif a.startswith(eq_val_pfx):
                pass
            continue
        pos.append(a)
    files = [p for p in (pos if has_expr else pos[1:]) if p != "-"]
    if in_place:
        w_paths.extend(files)
    else:
        r_paths.extend(files)
    if not r_paths and not in_place and cmd in ("grep", "rg") and not is_piped:
        r_paths.append(".")
    return r_paths, w_paths


def extract_subshell_c(cmd, args):
    if cmd not in SUBSHELL_CMDS:
        return None
    for i, a in enumerate(args):
        if a == "--": break
        if a == "-c" or (a.startswith("-") and not a.startswith("--") and "c" in a[1:]):
            return args[i + 1] if i + 1 < len(args) else None
    return None
"#;
