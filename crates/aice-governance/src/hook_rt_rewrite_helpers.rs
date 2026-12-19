use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::config_discovery::AiceSurfaceMode;
use crate::hook_rt_cfg::{BLOCKED_SHELL_CMDS, PathClass, classify_path};
use crate::hook_rt_find_loop::is_safe_readonly_find_lint_loop;
use crate::hook_rt_operands::extract_operands;
use crate::hook_rt_paths::{EnvFn, norm_join};
use crate::hook_rt_rewrite::ShellAction;
use crate::hook_rt_shell::{
    extract_substitutions, is_single_balanced_group, split_shell_chains, unwrap_group,
};
use crate::hook_rt_subagent::is_subagent_no_aice;
use crate::hook_rt_tokens::parse_redirs_and_tokens;
use crate::hook_rt_translate::{
    format_env_prefix, format_write_redirs, has_stdout_write_redir, translate_single_cmd,
};
use crate::json::JsonValue;

pub(crate) fn has_chain_ops(s: &str) -> bool {
    s.contains("&&") || s.contains("||") || s.contains(';')
}

pub(crate) fn check_substitutions(
    stripped: &str,
    cur_dir: &Path,
    cwd_root: Option<&Path>,
    cwd_enabled: Option<bool>,
    payload: &BTreeMap<String, JsonValue>,
    is_agy: bool,
    env: EnvFn<'_>,
) -> Option<ShellAction> {
    for sub in extract_substitutions(stripped) {
        if is_safe_readonly_find_lint_loop(stripped, &sub) {
            continue;
        }
        for (_, p_segs) in split_shell_chains(&sub) {
            for (is_p, s_seg) in p_segs {
                let p = parse_redirs_and_tokens(&unwrap_group(&s_seg));
                let (rops, wops) = extract_operands(&p.cmd, &p.args, &p.read_redirs, &p.write_redirs, is_p);
                for wp in wops {
                    let ap = norm_join(cur_dir, &wp, env);
                    if let PathClass::Governed(tr, tm) = classify_path(&ap, cwd_root, cwd_enabled, false, env) {
                        return Some(if is_subagent_no_aice(payload, tm, is_agy, env) {
                            ShellAction::Fallback { root: tr, target: ap, reason: "subagent_no_aice" }
                        } else {
                            let lbl = if p.cmd.is_empty() { "redir".into() } else { p.cmd.clone() };
                            ShellAction::Deny { root: tr, target: ap, reason: "shell_write_bypass", mode: tm, cmd_label: lbl }
                        });
                    }
                }
                if BLOCKED_SHELL_CMDS.contains(&p.cmd.as_str())
                    || (matches!(p.cmd.as_str(), "python" | "python3" | "node") && !rops.is_empty())
                {
                    for rp in rops {
                        let ap = norm_join(cur_dir, &rp, env);
                        if let PathClass::Governed(tr, tm) = classify_path(&ap, cwd_root, cwd_enabled, true, env) {
                            return Some(if is_subagent_no_aice(payload, tm, is_agy, env) {
                                ShellAction::Fallback { root: tr, target: ap, reason: "subagent_no_aice" }
                            } else {
                                ShellAction::Deny { root: tr, target: ap, reason: "shell_subst_bypass", mode: tm, cmd_label: p.cmd.clone() }
                            });
                        }
                    }
                }
            }
        }
    }
    None
}

pub(crate) fn try_fuse_cat_pipe(
    seg0: &str,
    seg1: &str,
    cur_dir: &Path,
    cwd_root: Option<&Path>,
    cwd_enabled: Option<bool>,
    env: EnvFn<'_>,
) -> Option<(PathBuf, AiceSurfaceMode, PathBuf, String)> {
    let p0 = parse_redirs_and_tokens(&unwrap_group(seg0));
    let p1 = parse_redirs_and_tokens(&unwrap_group(seg1));
    if p0.cmd != "cat" || !p0.write_redirs.is_empty() || !p1.env_assigns.is_empty()
        || p0.args.iter().any(|a| a.starts_with('-') && a != "--")
        || has_stdout_write_redir(&p1.write_pairs)
    {
        return None;
    }
    if p1.write_redirs.iter().any(|w| {
        matches!(classify_path(&norm_join(cur_dir, w, env), cwd_root, cwd_enabled, false, env), PathClass::Governed(..))
    }) {
        return None;
    }
    let (rops0, _) = extract_operands(&p0.cmd, &p0.args, &p0.read_redirs, &p0.write_redirs, false);
    if rops0.is_empty() {
        return None;
    }
    let mut first_gov = None;
    for r in &rops0 {
        let ap = norm_join(cur_dir, r, env);
        match classify_path(&ap, cwd_root, cwd_enabled, true, env) {
            PathClass::Governed(tr, tm) => {
                if first_gov.is_none() { first_gov = Some((tr, tm, ap)); }
            }
            _ => return None,
        }
    }
    let (tr0, tm0, ap0) = first_gov?;
    let mut extra = p1.args.clone();
    if matches!(p1.cmd.as_str(), "head" | "tail") && rops0.len() == 1 {
        extra.push(rops0[0].clone());
    } else if matches!(p1.cmd.as_str(), "grep" | "rg") {
        extra.extend(rops0);
    } else {
        return None;
    }
    if !extract_operands(&p1.cmd, &p1.args, &p1.read_redirs, &[], true).0.is_empty() {
        return None;
    }
    if matches!(tm0, AiceSurfaceMode::Cli | AiceSurfaceMode::Both) {
        let rew = translate_single_cmd(&p1.cmd, &extra, &[], &p0.env_assigns, &p1.write_pairs, &[])?;
        return Some((tr0, tm0, ap0, rew));
    }
    None
}

pub(crate) fn format_subshell_rewrite(
    rewritten: String,
    env_assigns: &[String],
    write_pairs: &[(String, String)],
) -> String {
    let epfx = format_env_prefix(env_assigns);
    let wsfx = format_write_redirs(write_pairs);
    let has_ch = has_chain_ops(&rewritten);
    let already_p = is_single_balanced_group(&rewritten) && rewritten.starts_with('(');
    if !epfx.is_empty() && has_ch {
        let inner_ex = if already_p { unwrap_group(&rewritten) } else { rewritten };
        let exps: Vec<String> = epfx.split_whitespace().map(|x| format!("export {x};")).collect();
        format!("({} {inner_ex}){wsfx}", exps.join(" "))
    } else if (rewritten.contains("cd ") || (!wsfx.is_empty() && has_ch)) && !already_p {
        format!("({epfx}{rewritten}){wsfx}")
    } else {
        format!("{epfx}{rewritten}{wsfx}")
    }
}
