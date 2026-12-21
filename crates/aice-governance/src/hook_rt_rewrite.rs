use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::config_discovery::AiceSurfaceMode;
use crate::hook_rt_cfg::{BLOCKED_SHELL_CMDS, PathClass, classify_path};
use crate::hook_rt_operands::extract_operands;
use crate::hook_rt_paths::{EnvFn, norm_join};
use crate::hook_rt_rewrite_helpers::{
    check_substitutions, format_subshell_rewrite, has_chain_ops, try_fuse_cat_pipe,
};
use crate::hook_rt_shell::{
    extract_subshell_c, has_shell_control_loop, split_shell_chains, strip_heredocs,
    strip_leading_control_kw, unwrap_group,
};
use crate::hook_rt_subagent::is_subagent_no_aice;
use crate::hook_rt_tokens::parse_redirs_and_tokens;
use crate::hook_rt_translate::{has_safe_downstream, has_stdout_write_redir, translate_single_cmd};
use crate::json::JsonValue;

#[derive(Debug, Clone)]
pub(crate) enum ShellAction {
    Allow,
    Deny {
        root: PathBuf,
        target: PathBuf,
        reason: &'static str,
        mode: AiceSurfaceMode,
        cmd_label: String,
    },
    Rewrite {
        root: PathBuf,
        target: PathBuf,
        reason: &'static str,
        rewritten: String,
    },
    Fallback {
        root: PathBuf,
        target: PathBuf,
        reason: &'static str,
    },
}

struct GovHit {
    root: PathBuf,
    mode: AiceSurfaceMode,
    target: PathBuf,
    cmd: String,
    kind: &'static str,
}

pub(crate) fn analyze_shell_text(
    command: &str,
    start_dir: &Path,
    cwd_root: Option<&Path>,
    cwd_enabled: Option<bool>,
    payload: &BTreeMap<String, JsonValue>,
    is_agy: bool,
    env: EnvFn<'_>,
) -> ShellAction {
    let stripped = strip_heredocs(command);
    if let Some(act) = check_substitutions(&stripped, start_dir, cwd_root, cwd_enabled, payload, is_agy, env) {
        return act;
    }
    let s_trim = stripped.trim();
    let unwrapped = unwrap_group(s_trim);
    let was_paren = unwrapped != s_trim && s_trim.starts_with('(');
    let mut cur_dir = start_dir.to_path_buf();
    let (mut rebuilt_parts, mut any_rewritten) = (Vec::<(String, String)>::new(), false);
    let (mut fb_info, mut gov_hits) = (None::<(PathBuf, PathBuf, &'static str)>, Vec::<GovHit>::new());
    let chains = split_shell_chains(&unwrapped);
    let in_control_loop = has_shell_control_loop(&chains);
    let n_chains = chains.len();
    for (sep, pipe_segs) in chains {
        if !in_control_loop
            && pipe_segs.len() == 2
            && let Some((tr0, tm0, ap0, rew)) =
                try_fuse_cat_pipe(&pipe_segs[0].1, &pipe_segs[1].1, &cur_dir, cwd_root, cwd_enabled, env)
        {
            gov_hits.push(GovHit { root: tr0, mode: tm0, target: ap0, cmd: "cat".into(), kind: "rewrite" });
            rebuilt_parts.push((rew, sep));
            any_rewritten = true;
            continue;
        }
        let mut pipe_out = Vec::new();
        for (idx, (is_piped, raw_seg)) in pipe_segs.iter().enumerate() {
            let downstream: Vec<String> = pipe_segs[idx + 1..].iter().map(|(_, s)| s.clone()).collect();
            let raw_trim = raw_seg.trim();
            let kw_trimmed = strip_leading_control_kw(raw_trim);
            let inner = unwrap_group(kw_trimmed);
            if inner != kw_trimmed && [";", "\n", "&&", "||", "|"].iter().any(|op| inner.contains(op)) {
                match analyze_shell_text(&inner, &cur_dir, cwd_root, cwd_enabled, payload, is_agy, env) {
                    act @ ShellAction::Deny { .. } | act @ ShellAction::Fallback { reason: "subagent_no_aice", .. } => return act,
                    ShellAction::Fallback { root, target, reason } => {
                        if reason == "shell_read_passthrough" {
                            gov_hits.push(GovHit { root, mode: AiceSurfaceMode::Cli, target, cmd: "group".into(), kind: "passthrough" });
                        } else if fb_info.is_none() { fb_info = Some((root, target, reason)); }
                        pipe_out.push(raw_trim.to_string());
                    }
                    ShellAction::Rewrite { root, target, rewritten, .. } => {
                        if !in_control_loop && has_safe_downstream(&downstream) {
                            let wrapped = if rewritten.contains("cd ") || n_chains > 1 { format!("({rewritten})") } else { rewritten };
                            pipe_out.push(wrapped);
                            any_rewritten = true;
                            gov_hits.push(GovHit { root, mode: AiceSurfaceMode::Cli, target, cmd: "group".into(), kind: "rewrite" });
                        } else {
                            gov_hits.push(GovHit { root, mode: AiceSurfaceMode::Cli, target, cmd: "group".into(), kind: "passthrough" });
                            pipe_out.push(raw_trim.to_string());
                        }
                    }
                    ShellAction::Allow => pipe_out.push(raw_trim.to_string()),
                }
                continue;
            }
            let p = parse_redirs_and_tokens(&inner);
            if let Some(sub_c) = extract_subshell_c(&p.cmd, &p.args) {
                for wp in &p.write_redirs {
                    let ap = norm_join(&cur_dir, wp, env);
                    if let PathClass::Governed(tr, tm) = classify_path(&ap, cwd_root, cwd_enabled, false, env) {
                        return if is_subagent_no_aice(payload, tm, is_agy, env) {
                            ShellAction::Fallback { root: tr, target: ap, reason: "subagent_no_aice" }
                        } else {
                            ShellAction::Deny { root: tr, target: ap, reason: "shell_write_bypass", mode: tm, cmd_label: p.cmd.clone() }
                        };
                    }
                }
                match analyze_shell_text(&sub_c, &cur_dir, cwd_root, cwd_enabled, payload, is_agy, env) {
                    act @ ShellAction::Deny { .. } | act @ ShellAction::Fallback { reason: "subagent_no_aice", .. } => return act,
                    ShellAction::Fallback { root, target, reason } => {
                        if reason == "shell_read_passthrough" {
                            gov_hits.push(GovHit { root, mode: AiceSurfaceMode::Cli, target, cmd: p.cmd, kind: "passthrough" });
                        } else if fb_info.is_none() { fb_info = Some((root, target, reason)); }
                        pipe_out.push(raw_trim.to_string());
                    }
                    ShellAction::Rewrite { root, target, rewritten, .. } => {
                        if !in_control_loop && !has_stdout_write_redir(&p.write_pairs) && has_safe_downstream(&downstream) {
                            pipe_out.push(format_subshell_rewrite(rewritten, &p.env_assigns, &p.write_pairs));
                            any_rewritten = true;
                            gov_hits.push(GovHit { root, mode: AiceSurfaceMode::Cli, target, cmd: p.cmd, kind: "rewrite" });
                        } else {
                            gov_hits.push(GovHit { root, mode: AiceSurfaceMode::Cli, target, cmd: p.cmd, kind: "passthrough" });
                            pipe_out.push(raw_trim.to_string());
                        }
                    }
                    ShellAction::Allow => pipe_out.push(raw_trim.to_string()),
                }
                continue;
            }
            if p.cmd == "cd" {
                let (rops, _) = extract_operands(&p.cmd, &p.args, &p.read_redirs, &p.write_redirs, *is_piped);
                if let Some(first) = rops.first() { cur_dir = norm_join(&cur_dir, first, env); }
                pipe_out.push(raw_trim.to_string());
                continue;
            }
            if p.cmd == "aice" { pipe_out.push(raw_trim.to_string()); continue; }
            let (rops, wops) = extract_operands(&p.cmd, &p.args, &p.read_redirs, &p.write_redirs, *is_piped);
            for wp in &wops {
                let ap = norm_join(&cur_dir, wp, env);
                match classify_path(&ap, cwd_root, cwd_enabled, false, env) {
                    PathClass::Governed(tr, tm) => {
                        return if is_subagent_no_aice(payload, tm, is_agy, env) {
                            ShellAction::Fallback { root: tr, target: ap, reason: "subagent_no_aice" }
                        } else {
                            let lbl = if p.cmd.is_empty() { "redir".into() } else { p.cmd.clone() };
                            ShellAction::Deny { root: tr, target: ap, reason: "shell_write_bypass", mode: tm, cmd_label: lbl }
                        };
                    }
                    other @ (PathClass::Binary | PathClass::Disabled(_) | PathClass::External) => {
                        if let Some(cr) = cwd_root && fb_info.is_none() {
                            let r = match other {
                                PathClass::External => "external_path",
                                PathClass::Binary => "multimodal_or_binary",
                                _ => "disabled_project",
                            };
                            fb_info = Some((cr.to_path_buf(), ap, r));
                        }
                    }
                    PathClass::Exempt | PathClass::CrossRepo(_) => {}
                }
            }
            if p.cmd.is_empty()
                || (!BLOCKED_SHELL_CMDS.contains(&p.cmd.as_str())
                    && !(matches!(p.cmd.as_str(), "python" | "python3" | "node") && !rops.is_empty()))
            {
                pipe_out.push(raw_trim.to_string());
                continue;
            }
            let (mut seg_gov, mut seg_non_gov) = (Vec::new(), false);
            for rp in &rops {
                let ap = norm_join(&cur_dir, rp, env);
                match classify_path(&ap, cwd_root, cwd_enabled, true, env) {
                    PathClass::Governed(tr, tm) => seg_gov.push((tr, tm, ap)),
                    other => {
                        seg_non_gov = true;
                        let (tr_opt, reason) = match other {
                            PathClass::Exempt => (None, "exempt_aice_file"),
                            PathClass::Binary => (None, "multimodal_or_binary"),
                            PathClass::CrossRepo(tr) => (tr, "cross_repo_read"),
                            PathClass::Disabled(tr) => (tr, "disabled_project"),
                            _ => (None, "external_path"),
                        };
                        if (cwd_root.is_some() || reason == "disabled_project") && fb_info.is_none() {
                            let root = tr_opt.or_else(|| cwd_root.map(Path::to_path_buf)).unwrap_or_else(|| cur_dir.clone());
                            fb_info = Some((root, ap, reason));
                        }
                    }
                }
            }
            if seg_gov.is_empty() { pipe_out.push(raw_trim.to_string()); continue; }
            let (tr, tm, ap) = seg_gov.remove(0);
            if is_subagent_no_aice(payload, tm, is_agy, env) {
                return ShellAction::Fallback { root: tr, target: ap, reason: "subagent_no_aice" };
            }
            let cand = if seg_non_gov || in_control_loop {
                None
            } else {
                translate_single_cmd(&p.cmd, &p.args, &p.read_redirs, &p.env_assigns, &p.write_pairs, &downstream)
            };
            if let Some(rew) = cand {
                if matches!(tm, AiceSurfaceMode::Cli | AiceSurfaceMode::Both) {
                    gov_hits.push(GovHit { root: tr, mode: tm, target: ap, cmd: p.cmd, kind: "rewrite" });
                    pipe_out.push(rew);
                    any_rewritten = true;
                } else {
                    gov_hits.push(GovHit { root: tr, mode: tm, target: ap, cmd: p.cmd, kind: "mcp_block" });
                    pipe_out.push(raw_trim.to_string());
                }
            } else {
                gov_hits.push(GovHit { root: tr, mode: tm, target: ap, cmd: p.cmd, kind: "passthrough" });
                pipe_out.push(raw_trim.to_string());
            }
        }
        rebuilt_parts.push((pipe_out.join(" | "), sep));
    }

    if let Some(hit) = gov_hits.iter().find(|g| g.kind == "mcp_block") {
        return ShellAction::Deny {
            root: hit.root.clone(), target: hit.target.clone(), reason: "mcp_mode_shell_io",
            mode: hit.mode, cmd_label: hit.cmd.clone(),
        };
    }
    if any_rewritten && !gov_hits.is_empty() {
        let hit = gov_hits.iter().find(|g| g.kind == "rewrite").unwrap_or(&gov_hits[0]);
        let mut rebuilt = String::new();
        for (txt, sep) in rebuilt_parts {
            let piece = format!("{txt} {sep} ");
            rebuilt.push_str(piece.trim_end());
            if !sep.is_empty() { rebuilt.push(' '); }
        }
        let mut rewritten = rebuilt.trim().to_string();
        if was_paren && (rewritten.contains("cd ") || has_chain_ops(&rewritten)) {
            rewritten = format!("({rewritten})");
        }
        return ShellAction::Rewrite {
            root: hit.root.clone(), target: hit.target.clone(), reason: "shell_read_rewrite", rewritten,
        };
    }
    if let Some(hit) = gov_hits.iter().find(|g| g.kind == "passthrough") {
        return ShellAction::Fallback { root: hit.root.clone(), target: hit.target.clone(), reason: "shell_read_passthrough" };
    }
    if let Some((root, target, reason)) = fb_info {
        return ShellAction::Fallback { root, target, reason };
    }
    ShellAction::Allow
}
