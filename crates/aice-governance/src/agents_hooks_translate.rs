pub(crate) const PRE_TOOL_USE_PY_TRANSLATE: &str = r#"

def format_env_prefix(env_assigns):
    parts = []
    for e in env_assigns:
        k, v = e.split("=", 1)
        parts.append(f"{k}={shlex.quote(v)}")
    return (" ".join(parts) + " ") if parts else ""


def format_write_redirs(w_pairs):
    return "".join(f" {op} {shlex.quote(t)}" for op, t in (w_pairs or []))


def has_stdout_write_redir(w_pairs):
    return any(not op.startswith(("2>", "2<")) for op, _ in (w_pairs or []))


def is_ascii_digits(s):
    return bool(s) and s.isascii() and s.isdigit()


def parse_head_tail_lines(args):
    lines, i = 10, 0
    while i < len(args):
        a = args[i]
        if a == "--":
            break
        if a in ("-c", "--bytes", "-f", "--follow", "-F", "-q", "--quiet", "--silent", "-v", "--verbose", "-z", "--zero-terminated") or a.startswith(("-c", "--bytes=", "--follow=")):
            return None
        if a in ("-n", "--lines"):
            if i + 1 >= len(args) or not is_ascii_digits(args[i + 1]):
                return None
            lines = int(args[i + 1]); i += 2; continue
        if a.startswith("--lines="):
            val = a.split("=", 1)[1]
            if not is_ascii_digits(val):
                return None
            lines = int(val); i += 1; continue
        if a.startswith("-n") and len(a) > 2:
            if not is_ascii_digits(a[2:]):
                return None
            lines = int(a[2:]); i += 1; continue
        if a.startswith("-") and a != "-":
            if is_ascii_digits(a[1:]):
                lines = int(a[1:]); i += 1; continue
            return None
        i += 1
    return lines if lines > 0 else None


def parse_grep_rewrite(cmd, args):
    flags, pat, has_e, end_opts, i = [], None, False, False, 0
    short_ok = {"n", "l", "i", "F", "E", "H"} | ({"r", "R"} if cmd == "grep" else set())
    while i < len(args):
        a = args[i]
        if end_opts:
            if pat is None and not has_e:
                pat = a
            i += 1; continue
        if a == "--":
            end_opts = True; i += 1; continue
        if a in ("-e", "--regexp"):
            if has_e or i + 1 >= len(args):
                return None
            pat = args[i + 1]; has_e = True; i += 2; continue
        if a.startswith("--regexp="):
            if has_e:
                return None
            pat = a.split("=", 1)[1]; has_e = True; i += 1; continue
        if a.startswith("-e") and len(a) > 2:
            if has_e:
                return None
            pat = a[2:].lstrip("="); has_e = True; i += 1; continue
        if a in ("-C", "-A", "-B"):
            if i + 1 >= len(args) or not args[i + 1].isdigit():
                return None
            flags.extend([a, args[i + 1]]); i += 2; continue
        if a.startswith(("--context=", "--after-context=", "--before-context=")):
            k, val = a.split("=", 1)
            if not val.isdigit():
                return None
            mapped = {"--context": "-C", "--after-context": "-A", "--before-context": "-B"}[k]
            flags.extend([mapped, val]); i += 1; continue
        if a in ("-n", "--line-number"):
            flags.append("-n"); i += 1; continue
        if a in ("-l", "--files-with-matches"):
            flags.append("-l"); i += 1; continue
        if a in ("-i", "--ignore-case"):
            flags.append("-i"); i += 1; continue
        if a in ("-F", "--fixed-strings"):
            flags.append("-F"); i += 1; continue
        if a in ("-E", "--extended-regexp", "-H", "--with-filename") or (cmd == "grep" and a in ("-r", "-R", "--recursive")):
            i += 1; continue
        if a.startswith("-") and not a.startswith("--") and len(a) > 2:
            if a[1] in ("C", "A", "B") and a[2:].isdigit():
                flags.extend(["-" + a[1], a[2:]]); i += 1; continue
            if all(ch in short_ok for ch in a[1:]):
                for ch in a[1:]:
                    if ch in ("n", "l", "i", "F"):
                        flags.append("-" + ch)
                i += 1; continue
            return None
        if a.startswith("-") and a != "-":
            return None
        if pat is None and not has_e:
            pat = a
        i += 1
    return (flags, pat) if pat else None


def has_safe_downstream(downstream_segs):
    for raw_seg in (downstream_segs or []):
        _, dcmd, dargs, _, _, dwp = parse_redirs_and_tokens(unwrap_group(raw_seg))
        if has_stdout_write_redir(dwp) or dcmd not in ("head", "tail", "grep", "rg"):
            return False
        if dcmd in ("head", "tail") and parse_head_tail_lines(dargs) is None:
            return False
        if dcmd in ("grep", "rg") and parse_grep_rewrite(dcmd, dargs) is None:
            return False
    return True


def translate_single_cmd(cmd, args, read_redirs, env_assigns, ext_w_pairs=None, downstream_segs=None):
    base = f"{format_env_prefix(env_assigns)}AICE_HOOK_ROUTED=1 aice"
    wsfx = format_write_redirs(ext_w_pairs)
    ops, _ = extract_operands(cmd, args, read_redirs, [], False)
    if not ops or has_stdout_write_redir(ext_w_pairs) or not has_safe_downstream(downstream_segs):
        return None
    q_ops = [shlex.quote(o) for o in ops]
    if cmd in ("cat", "nl"):
        if "-" in args:
            return None
        if cmd == "cat" and any(a.startswith("-") and a not in ("-n", "--number", "--") for a in args):
            return None
        return f"{base} read --full " + " ".join(q_ops) + wsfx
    if cmd in ("head", "tail"):
        if "-" in args:
            return None
        lines = parse_head_tail_lines(args)
        if lines is None:
            return None
        if cmd == "head" and len(ops) == 1:
            return f"{base} read {shlex.quote(ops[0] + ':L1-L' + str(lines))}{wsfx}"
        return f"{base} read --full " + " ".join(q_ops) + f" | {cmd} -n {lines}{wsfx}"
    if cmd == "sed":
        if len(ops) == 1 and "-n" in args:
            exprs = []
            for a in args:
                if a in ("-n", "-e", "--", ops[0]):
                    continue
                if a.startswith("-"):
                    return None
                exprs.append(a)
            if len(exprs) == 1:
                m = re.match(r"^(\d+),(\d+)p$", exprs[0])
                if m:
                    s_ln, e_ln = int(m.group(1)), int(m.group(2))
                    if s_ln >= 1 and e_ln >= s_ln:
                        return f"{base} read {shlex.quote(ops[0] + ':L' + str(s_ln) + '-L' + str(e_ln))}{wsfx}"
                    return None
                m1 = re.match(r"^(\d+)p$", exprs[0])
                if m1:
                    ln = int(m1.group(1))
                    if ln >= 1:
                        return f"{base} read {shlex.quote(ops[0] + ':L' + str(ln) + '-L' + str(ln))}{wsfx}"
                    return None
        return None
    if cmd in ("grep", "rg"):
        parsed = parse_grep_rewrite(cmd, args)
        if not parsed:
            return None
        flags, pat = parsed
        pat_args = ["--", shlex.quote(pat)] if pat.startswith("-") else [shlex.quote(pat)]
        return f"{base} search " + " ".join(flags + pat_args + q_ops) + wsfx
    if cmd == "find":
        depth, name_pat, dirs_only, seen_type, i = None, None, False, False, 0
        while i < len(args):
            a = args[i]
            if a in ("!", "(", ")", ","):
                return None
            if a == "-maxdepth":
                if depth is not None or i + 1 >= len(args) or not is_ascii_digits(args[i + 1]):
                    return None
                depth = args[i + 1]; i += 2; continue
            if a == "-name":
                if name_pat is not None or i + 1 >= len(args):
                    return None
                name_pat = args[i + 1]; i += 2; continue
            if a == "-type":
                if seen_type or i + 1 >= len(args):
                    return None
                seen_type = True
                if args[i + 1] == "d":
                    dirs_only = True
                elif args[i + 1] != "f":
                    return None
                i += 2; continue
            if a.startswith("-") and a not in ("-H", "-L", "-P"):
                return None
            i += 1
        parts = [f"{base} find"]
        if depth:
            parts.extend(["-d", depth])
        if dirs_only:
            parts.extend(["-type", "d"])
        if name_pat:
            parts.append(shlex.quote(name_pat))
        parts.extend(q_ops)
        return " ".join(parts) + wsfx
    return None
"#;
