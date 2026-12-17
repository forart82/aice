use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_governance::agents_hooks::{
    extract_native_hook_binary, extract_wired_hook_commands, has_legacy_python_hook_in_json,
    is_aice_hook_command, is_legacy_python_hook_command, is_native_aice_hook_command,
};
use aice_governance::{
    HookDecision, HookMode, HookRunOptions, evaluate_hook_stdin_with_env,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_step20_gov_{label}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
fn hook_command_classifiers_distinguish_native_legacy_and_user_hooks() {
    assert!(is_native_aice_hook_command("aice agents hook --hook=active"));
    assert!(is_native_aice_hook_command("/home/u/.local/bin/aice agents hook --hook=active"));
    assert!(is_native_aice_hook_command("'/opt/my tools/aice' agents hook --hook=active"));
    assert!(is_native_aice_hook_command("C:\\bin\\aice.exe agents hook --hook=active"));
    assert_eq!(
        extract_native_hook_binary("'/opt/my tools/aice' agents hook --hook=active").as_deref(),
        Some("/opt/my tools/aice")
    );

    assert!(is_legacy_python_hook_command("python3 ~/.aice/hooks/pre_tool_use.py --hook=active"));
    assert!(!is_native_aice_hook_command("python3 ~/.aice/hooks/pre_tool_use.py --hook=active"));
    assert!(is_aice_hook_command("python3 ~/.aice/hooks/pre_tool_use.py --hook=active"));

    // User hooks mentioning aice in arguments must NEVER be misclassified
    assert!(!is_aice_hook_command("echo 'aice agents hook'"));
    assert!(!is_aice_hook_command("my-aice agents hook"));
    assert!(!is_aice_hook_command("aice doctor --json"));

    let agy_json = "{\"user\":{},\"aice-guard\":{\"PreToolUse\":[{\"matcher\":\".*\",\"hooks\":[{\"type\":\"command\",\"command\":\"/usr/local/bin/aice agents hook --hook=active\"}]}]}}";
    assert_eq!(extract_wired_hook_commands(agy_json, true), vec!["/usr/local/bin/aice agents hook --hook=active"]);
    assert!(!has_legacy_python_hook_in_json(agy_json, true));

    let legacy_claude = "{\"hooks\":{\"PreToolUse\":[{\"matcher\":\".*\",\"hooks\":[{\"type\":\"command\",\"command\":\"python3 ~/.aice/hooks/pre_tool_use.py --hook=nudge\"}]}]}}";
    assert!(has_legacy_python_hook_in_json(legacy_claude, false));
}

#[test]
fn write_guard_edge_cases_dd_dev_null_install_dir_and_perl_readonly() {
    let root = fresh_dir("wg_edges");
    let repo = root.join("repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(repo.join("build")).unwrap();
    fs::write(repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    fs::write(repo.join("src/a.rs"), "pub fn a() {}\n").unwrap();

    let eval = |cmd: &str| {
        let esc = cmd.replace('\\', "\\\\").replace('"', "\\\"");
        let payload = format!("{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"{esc}\"}}}}}}");
        evaluate_hook_stdin_with_env(
            &payload,
            &repo,
            &HookRunOptions { mode: HookMode::Active, force_agy: None },
            &|_| None,
        )
    };

    // Allowed: dd to /dev/null, perl read-only (no -i), install -d into build/, rm -f *.o
    for ok_cmd in [
        "dd if=src/a.rs of=/dev/null",
        "perl -ne 'print if /fn/' src/a.rs",
        "install -d build/out",
        "rm -f src/temp.o",
    ] {
        assert_eq!(eval(ok_cmd).decision, HookDecision::Allow, "expected allow for `{ok_cmd}`");
    }

    // Hard-denied: perl -i.bak, install -d src/newdir, truncate --size=0, dd of=src/a.rs, mv -- src/a.rs build/a.rs
    for bad_cmd in [
        "perl -i.bak -pe 's/a/b/' src/a.rs",
        "install -d src/newdir",
        "truncate --size=0 src/a.rs",
        "dd if=/dev/zero of=src/a.rs bs=1 count=1",
        "mv -- src/a.rs build/a.rs",
    ] {
        assert!(
            matches!(eval(bad_cmd).decision, HookDecision::Deny { .. }),
            "expected hard-deny for `{bad_cmd}`"
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn blocker1_posix_gnu_shell_write_bypasses_all_hard_denied() {
    let root = fresh_dir("blocker1_bypasses");
    let repo = root.join("repo");
    let ext = root.join("ext");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(&ext).unwrap();
    fs::write(repo.join("aice.config.json"), "{\"enabled\":true,\"mode\":\"cli\"}\n").unwrap();
    fs::write(repo.join("src/lib.rs"), "pub fn a() -> i32 { 1 }\n").unwrap();
    fs::write(ext.join("evil.rs"), "pub fn evil() {}\n").unwrap();

    let eval_in = |cwd: &std::path::Path, cmd: &str| {
        let esc = cmd.replace('\\', "\\\\").replace('"', "\\\"");
        let payload = format!("{{\"toolCall\":{{\"name\":\"run_command\",\"args\":{{\"CommandLine\":\"{esc}\"}}}}}}");
        evaluate_hook_stdin_with_env(
            &payload,
            cwd,
            &HookRunOptions { mode: HookMode::Active, force_agy: None },
            &|_| None,
        )
    };

    let ext_evil = ext.join("evil.rs");
    let repo_lib = repo.join("src/lib.rs");
    let repo_cmds = vec![
        format!("cp -tsrc {}", ext_evil.display()),
        format!("mv -tsrc {}", ext_evil.display()),
        format!("install -tsrc {}", ext_evil.display()),
        format!("cp -ft src {}", ext_evil.display()),
        format!("install -Dt src {}", ext_evil.display()),
        "sed -Ei 's/1/2/' src/lib.rs".to_string(),
        "sed -ri 's/1/2/' src/lib.rs".to_string(),
        "echo hacked >| src/lib.rs".to_string(),
        "echo hacked 1>| src/lib.rs".to_string(),
        "echo hacked &>> src/lib.rs".to_string(),
    ];
    for cmd in &repo_cmds {
        assert!(
            matches!(eval_in(&repo, cmd).decision, HookDecision::Deny { .. }),
            "Blocker #1 bypass must be hard-denied in repo: `{cmd}`"
        );
    }

    // External CWD `&>>` into governed repo file MUST also be hard-denied
    let ext_append = format!("echo hacked &>> {}", repo_lib.display());
    assert!(
        matches!(eval_in(&ext, &ext_append).decision, HookDecision::Deny { .. }),
        "Blocker #1 external-cwd `&>>` into repo must be hard-denied: `{ext_append}`"
    );

    // Negative controls: read-only `sed -es/a/i/` is NOT in-place write; outside cp is allowed
    assert_eq!(
        eval_in(&repo, "sed -es/a/i/ src/lib.rs").decision,
        HookDecision::Allow,
        "read-only `sed -es/a/i/` must not false-positive as `-i` write"
    );
    let ext_cp = format!("cp -f {} {}", ext_evil.display(), ext.join("copy.rs").display());
    assert_eq!(eval_in(&ext, &ext_cp).decision, HookDecision::Allow);

    let _ = fs::remove_dir_all(&root);
}
