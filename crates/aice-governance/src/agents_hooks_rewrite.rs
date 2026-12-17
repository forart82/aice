pub(crate) const PRE_TOOL_USE_PY_REWRITE: &str = r#"

def classify_path(abs_p, cwd_root, cwd_enabled, is_read):
    if is_exempt_path(abs_p):
        return "exempt", None, None
    if is_read and is_multimodal_or_binary(abs_p):
        return "binary", None, None
    t_root, t_enabled, t_mode = find_aice_config(abs_p)
    if t_enabled is False:
        return "disabled", t_root, None
    if is_read and cwd_root and cwd_enabled and not inside_root(cwd_root, abs_p):
        return ("cross_repo" if (t_root and t_enabled) else "external"), t_root, None
    if not t_root or not t_enabled or not inside_root(t_root, abs_p):
        return "external", None, None
    return "governed", t_root, t_mode


def analyze_shell_text(tool, command, cur_dir, cwd_root, cwd_enabled, payload):
    stripped = strip_heredocs(command)
    for sub in extract_substitutions(stripped):
        for _, p_segs in split_shell_chains(sub):
            for is_p, s_seg in p_segs:
                _, scmd, sargs, srr, swr, _ = parse_redirs_and_tokens(unwrap_group(s_seg))
                rops, wops = extract_operands(scmd, sargs, srr, swr, is_p)
                for wp in wops:
                    ap = os.path.normpath(os.path.join(cur_dir, expand_path_str(wp)))
                    st, tr, tm = classify_path(ap, cwd_root, cwd_enabled, False)
                    if st == "governed":
                        return ("fallback", tr, ap, "subagent_no_aice", None) if is_subagent_no_aice(payload, tm, IS_AGY_PROTOCOL) else ("deny", tr, ap, "shell_write_bypass", (tm, scmd or "redir"))
                if scmd in BLOCKED_SHELL_CMDS or (scmd in ("python", "python3", "node") and rops):
                    for rp in rops:
                        ap = os.path.normpath(os.path.join(cur_dir, expand_path_str(rp)))
                        st, tr, tm = classify_path(ap, cwd_root, cwd_enabled, True)
                        if st == "governed":
                            return ("fallback", tr, ap, "subagent_no_aice", None) if is_subagent_no_aice(payload, tm, IS_AGY_PROTOCOL) else ("deny", tr, ap, "shell_subst_bypass", (tm, scmd))

    s_trim = stripped.strip()
    unwrapped = unwrap_group(s_trim)
    was_paren = (unwrapped != s_trim) and s_trim.startswith("(")
    rebuilt_parts, any_rewritten, fb_info, gov_hits = [], False, None, []
    chains = split_shell_chains(unwrapped)
    for sep, pipe_segs in chains:
        if len(pipe_segs) == 2:
            e0, c0, a0, rr0, wr0, wp0 = parse_redirs_and_tokens(unwrap_group(pipe_segs[0][1]))
            e1, c1, a1, rr1, wr1, wp1 = parse_redirs_and_tokens(unwrap_group(pipe_segs[1][1]))
            if c0 == "cat" and not wr0 and not e1 and not any(a.startswith("-") and a != "--" for a in a0) and not has_stdout_write_redir(wp1) and all(classify_path(os.path.normpath(os.path.join(cur_dir, expand_path_str(w))), cwd_root, cwd_enabled, False)[0] != "governed" for w in wr1):
                rops0, _ = extract_operands(c0, a0, rr0, wr0, False)
                if rops0 and all(classify_path(os.path.normpath(os.path.join(cur_dir, expand_path_str(r))), cwd_root, cwd_enabled, True)[0] == "governed" for r in rops0):
                    ap0 = os.path.normpath(os.path.join(cur_dir, expand_path_str(rops0[0])))
                    _, tr0, tm0 = classify_path(ap0, cwd_root, cwd_enabled, True)
                    extra = a1 + ([rops0[0]] if c1 in ("head", "tail") and len(rops0) == 1 else (rops0 if c1 in ("grep", "rg") else []))
                    if extra and not extract_operands(c1, a1, rr1, [], True)[0]:
                        rew = translate_single_cmd(c1, extra, [], e0, wp1, [])
                        if rew and tm0 in ("cli", "both"):
                            gov_hits.append((tr0, tm0, ap0, c0, "rewrite"))
                            rebuilt_parts.append((rew, sep)); any_rewritten = True; continue

        pipe_out = []
        for idx, (is_piped, raw_seg) in enumerate(pipe_segs):
            downstream = [s for _, s in pipe_segs[idx + 1:]]
            inner = unwrap_group(raw_seg)
            if inner != raw_seg.strip() and any(op in inner for op in (";", "\n", "&&", "||", "|")):
                act, tr, ap, reason, extra = analyze_shell_text(tool, inner, cur_dir, cwd_root, cwd_enabled, payload)
                if act == "deny" or (act == "fallback" and reason == "subagent_no_aice"):
                    return act, tr, ap, reason, extra
                if act == "fallback":
                    if reason == "shell_read_passthrough":
                        gov_hits.append((tr, "cli", ap, "group", "passthrough"))
                    else:
                        fb_info = fb_info or (tr, ap, reason)
                    pipe_out.append(raw_seg.strip()); continue
                if act == "rewrite" and has_safe_downstream(downstream):
                    wrapped = f"({extra})" if ("cd " in extra or len(chains) > 1) else extra
                    pipe_out.append(wrapped); any_rewritten = True; gov_hits.append((tr, "cli", ap, "group", "rewrite"))
                else:
                    if act == "rewrite":
                        gov_hits.append((tr, "cli", ap, "group", "passthrough"))
                    pipe_out.append(raw_seg.strip())
                continue
            env_a, cmd, args, r_redirs, w_redirs, w_pairs = parse_redirs_and_tokens(inner)
            sub_c = extract_subshell_c(cmd, args)
            if sub_c is not None:
                for wp in w_redirs:
                    ap = os.path.normpath(os.path.join(cur_dir, expand_path_str(wp)))
                    st, tr, tm = classify_path(ap, cwd_root, cwd_enabled, False)
                    if st == "governed":
                        return ("fallback", tr, ap, "subagent_no_aice", None) if is_subagent_no_aice(payload, tm, IS_AGY_PROTOCOL) else ("deny", tr, ap, "shell_write_bypass", (tm, cmd))
                act, tr, ap, reason, extra = analyze_shell_text(tool, sub_c, cur_dir, cwd_root, cwd_enabled, payload)
                if act == "deny" or (act == "fallback" and reason == "subagent_no_aice"):
                    return act, tr, ap, reason, extra
                if act == "fallback":
                    if reason == "shell_read_passthrough":
                        gov_hits.append((tr, "cli", ap, cmd, "passthrough"))
                    else:
                        fb_info = fb_info or (tr, ap, reason)
                    pipe_out.append(raw_seg.strip()); continue
                if act == "rewrite" and not has_stdout_write_redir(w_pairs) and has_safe_downstream(downstream):
                    epfx = format_env_prefix(env_a)
                    wsfx = format_write_redirs(w_pairs)
                    has_chain = any(op in extra for op in ("&&", "||", ";"))
                    already_paren = is_single_balanced_group(extra) and extra.startswith("(")
                    if epfx and has_chain:
                        inner_ex = unwrap_group(extra) if already_paren else extra
                        exports = " ".join(f"export {p};" for p in epfx.strip().split())
                        rew_sub = f"({exports} {inner_ex}){wsfx}"
                    elif ("cd " in extra or (bool(wsfx) and has_chain)) and not already_paren:
                        rew_sub = f"({epfx}{extra}){wsfx}"
                    else:
                        rew_sub = f"{epfx}{extra}{wsfx}"
                    pipe_out.append(rew_sub); any_rewritten = True; gov_hits.append((tr, "cli", ap, cmd, "rewrite"))
                else:
                    if act == "rewrite":
                        gov_hits.append((tr, "cli", ap, cmd, "passthrough"))
                    pipe_out.append(raw_seg.strip())
                continue
            if cmd == "cd":
                rops, _ = extract_operands(cmd, args, r_redirs, w_redirs, is_piped)
                if rops:
                    cur_dir = os.path.normpath(os.path.join(cur_dir, expand_path_str(rops[0])))
                pipe_out.append(raw_seg.strip()); continue
            if cmd == "aice":
                pipe_out.append(raw_seg.strip()); continue
            rops, wops = extract_operands(cmd, args, r_redirs, w_redirs, is_piped)
            for wp in wops:
                ap = os.path.normpath(os.path.join(cur_dir, expand_path_str(wp)))
                st, tr, tm = classify_path(ap, cwd_root, cwd_enabled, False)
                if st == "governed":
                    return ("fallback", tr, ap, "subagent_no_aice", None) if is_subagent_no_aice(payload, tm, IS_AGY_PROTOCOL) else ("deny", tr, ap, "shell_write_bypass", (tm, cmd or "redir"))
                if st in ("binary", "disabled", "external") and cwd_root:
                    fb_info = fb_info or (cwd_root, ap, "external_path" if st == "external" else ("multimodal_or_binary" if st == "binary" else "disabled_project"))
            if not cmd or (cmd not in BLOCKED_SHELL_CMDS and not (cmd in ("python", "python3", "node") and rops)):
                pipe_out.append(raw_seg.strip()); continue
            seg_gov, seg_non_gov = [], False
            for rp in rops:
                ap = os.path.normpath(os.path.join(cur_dir, expand_path_str(rp)))
                st, tr, tm = classify_path(ap, cwd_root, cwd_enabled, True)
                if st == "governed":
                    seg_gov.append((tr, tm, ap))
                else:
                    seg_non_gov = True
                    reason = {"exempt": "exempt_aice_file", "binary": "multimodal_or_binary", "cross_repo": "cross_repo_read", "disabled": "disabled_project"}.get(st, "external_path")
                    if cwd_root or st == "disabled":
                        fb_info = fb_info or (tr or cwd_root or cur_dir, ap, reason)
            if not seg_gov:
                pipe_out.append(raw_seg.strip()); continue
            tr, tm, ap = seg_gov[0]
            if is_subagent_no_aice(payload, tm, IS_AGY_PROTOCOL):
                return "fallback", tr, ap, "subagent_no_aice", None
            cand = None if seg_non_gov else translate_single_cmd(cmd, args, r_redirs, env_a, w_pairs, downstream)
            if cand and tm in ("cli", "both"):
                gov_hits.append((tr, tm, ap, cmd, "rewrite"))
                pipe_out.append(cand); any_rewritten = True
            elif cand and tm == "mcp":
                gov_hits.append((tr, tm, ap, cmd, "mcp_block"))
                pipe_out.append(raw_seg.strip())
            else:
                gov_hits.append((tr, tm, ap, cmd, "passthrough"))
                pipe_out.append(raw_seg.strip())
        rebuilt_parts.append((" | ".join(pipe_out), sep))

    blocked = [g for g in gov_hits if g[4] == "mcp_block"]
    if blocked:
        tr, tm, ap, cmd, _ = blocked[0]
        return "deny", tr, ap, "mcp_mode_shell_io", (tm, cmd)
    if any_rewritten and gov_hits:
        tr, _, ap, _, _ = next((g for g in gov_hits if g[4] == "rewrite"), gov_hits[0])
        rewritten = "".join(f"{txt} {sep} ".rstrip() + (" " if sep else "") for txt, sep in rebuilt_parts).strip()
        if was_paren and ("cd " in rewritten or any(op in rewritten for op in ("&&", "||", ";"))):
            rewritten = f"({rewritten})"
        return "rewrite", tr, ap, "shell_read_rewrite", rewritten
    passthrough = [g for g in gov_hits if g[4] == "passthrough"]
    if passthrough:
        tr, _, ap, _, _ = passthrough[0]
        return "fallback", tr, ap, "shell_read_passthrough", None
    if fb_info:
        return "fallback", fb_info[0], fb_info[1], fb_info[2], None
    return "allow", None, "", "", None


def check_shell_command(tool, command, cwd, cmd_key, inp, payload):
    cwd_root, cwd_enabled, _ = find_aice_config(cwd)
    if cwd_enabled is False:
        log_routing_event(cwd_root or cwd, tool, cwd, "fallback", "disabled_project")
        allow()
    act, tr, ap, reason, extra = analyze_shell_text(tool, command, os.path.abspath(cwd), cwd_root, cwd_enabled, payload)
    if act == "deny":
        tm, cmd_lbl = extra
        log_routing_event(tr, tool, ap, "hook_blocked", reason)
        deny(tm, f"{tool} ({cmd_lbl})")
    elif act == "rewrite":
        log_routing_event(tr, tool, ap, "hook_routed", reason)
        rewrite_allow(extra, cmd_key, inp)
    elif act == "fallback":
        log_routing_event(tr, tool, ap, "fallback", reason)
        allow()
    allow()
"#;
