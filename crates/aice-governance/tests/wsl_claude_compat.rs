use std::ffi::OsString;
use std::path::PathBuf;

use aice_governance::{
    AgentSetupOptions, agents::detect_binary_in_path_with, get_agents_status, parse_json,
    remove_agents, setup_agents,
};

fn fresh_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "aice_wsl_claude_{name}_{}_{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn claude_setup_never_injects_mcp_servers_into_settings_json_and_heals_legacy_entry() {
    let home = fresh_dir("claude_settings");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::write(
        home.join(".claude/settings.json"),
        "{\n  \"permissions\": {\"allow\": [\"Bash(git status)\"]},\n  \"mcpServers\": {\"aice\": {\"command\": \"aice\", \"args\": [\"mcp\"]}}\n}\n",
    )
    .unwrap();
    std::fs::write(
        home.join(".claude.json"),
        "{\"theme\":\"dark\",\"mcpServers\":{\"other\":{\"command\":\"x\"}}}\n",
    )
    .unwrap();

    let res = setup_agents(&AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: Some("claude".into()),
        global_rules: false,
        global_rules_explicit: None,
    });
    let claude = &res.agents[0];
    assert!(claude.mcp_configured, "claude ~/.claude.json must be configured");
    assert!(claude.error.is_none(), "unexpected error: {:?}", claude.error);

    let settings_raw = std::fs::read_to_string(home.join(".claude/settings.json")).unwrap();
    let settings_json = parse_json(&settings_raw).expect("valid settings.json");
    let settings_obj = settings_json.as_object().unwrap();
    assert!(
        !settings_obj.contains_key("mcpServers"),
        "settings.json must NOT contain invalid mcpServers key, got:\n{settings_raw}"
    );
    assert!(settings_obj.contains_key("permissions"));

    std::fs::write(
        home.join(".claude/settings.json"),
        "{\n  \"model\": \"sonnet\"\n}\n",
    )
    .unwrap();
    let _ = setup_agents(&AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: Some("claude".into()),
        global_rules: false,
        global_rules_explicit: None,
    });
    let clean_raw = std::fs::read_to_string(home.join(".claude/settings.json")).unwrap();
    assert!(!clean_raw.contains("mcpServers"));
    assert!(clean_raw.contains("\"model\": \"sonnet\""));

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn claude_setup_writes_absolute_local_bin_aice_command_and_preserves_0600_mode() {
    let home = fresh_dir("abs_cmd_mode");
    let local_bin = home.join(".local/bin");
    std::fs::create_dir_all(&local_bin).unwrap();
    let fake_aice = local_bin.join("aice");
    std::fs::write(&fake_aice, "#!/bin/sh\necho 0.9.53\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_aice, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let claude_json_path = home.join(".claude.json");
    std::fs::write(&claude_json_path, "{\"oauthAccount\":{\"email\":\"a@b.c\"}}\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&claude_json_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    let res = setup_agents(&AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: Some("claude".into()),
        global_rules: false,
        global_rules_explicit: None,
    });
    assert!(res.agents[0].mcp_configured);
    assert!(res.agents[0].error.is_none());

    let raw = std::fs::read_to_string(&claude_json_path).unwrap();
    let parsed = parse_json(&raw).expect("valid .claude.json");
    let cmd = parsed
        .as_object()
        .and_then(|o| o.get("mcpServers"))
        .and_then(|v| v.as_object())
        .and_then(|m| m.get("aice"))
        .and_then(|v| v.as_object())
        .and_then(|a| a.get("command"))
        .and_then(|v| v.as_str());
    assert_eq!(cmd, Some(fake_aice.display().to_string().as_str()));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&claude_json_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "permissions must stay 0600, got {:o}", mode);
    }

    let status = get_agents_status(&AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: Some("claude".into()),
        global_rules: false,
        global_rules_explicit: None,
    });
    assert!(status.agents[0].mcp_configured);

    let removed = remove_agents(&AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: Some("claude".into()),
        global_rules: false,
        global_rules_explicit: None,
    });
    assert!(!removed.agents[0].mcp_configured);

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn claude_setup_merges_node_lone_surrogates_without_weakening_strict_parse_json() {
    let home = fresh_dir("lone_surrogate");
    std::fs::write(
        home.join(".claude.json"),
        "{\"history\":[\"truncated \\uD83D emoji\",\"valid \\uD83D\\uDE80 rocket\"],\"theme\":\"dark\"}\n",
    )
    .unwrap();

    // Negative gate: strict RFC 8259 parse_json MUST still reject lone surrogates
    assert!(parse_json(r#""\uD83D""#).is_err());

    let res = setup_agents(&AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: Some("claude".into()),
        global_rules: false,
        global_rules_explicit: None,
    });
    assert!(res.agents[0].error.is_none(), "unexpected error: {:?}", res.agents[0].error);
    assert!(res.agents[0].mcp_configured);
    let after = std::fs::read_to_string(home.join(".claude.json")).unwrap();
    assert!(after.contains("\"theme\": \"dark\""));
    assert!(after.contains("🚀"), "valid surrogate pair must remain intact: {after}");

    // Negative gate: genuinely corrupt JSON must still fail closed with an error
    std::fs::write(home.join(".claude.json"), "{ broken json").unwrap();
    let bad = setup_agents(&AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: Some("claude".into()),
        global_rules: false,
        global_rules_explicit: None,
    });
    assert!(bad.agents[0].error.is_some());

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn detect_binary_in_path_with_skips_wsl_drvfs_and_finds_native_linux_binary() {
    let tmp = fresh_dir("wsl_path");
    let native_dir = tmp.join("native_bin");
    std::fs::create_dir_all(&native_dir).unwrap();
    let native_claude = native_dir.join("claude");
    std::fs::write(&native_claude, "#!/bin/sh\necho native\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&native_claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let path_str = format!("/mnt/c:/mnt/c/Users/Test/AppData/Roaming/npm:{}", native_dir.display());
    let found = detect_binary_in_path_with(&["claude"], &OsString::from(&path_str), true);
    assert_eq!(found, Some(native_claude.clone()));

    // Non-WSL Linux respects exact PATH order without demoting arbitrary directories
    let other_dir = tmp.join("other_bin");
    std::fs::create_dir_all(&other_dir).unwrap();
    let other_claude = other_dir.join("claude");
    std::fs::write(&other_claude, "#!/bin/sh\necho other\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&other_claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let non_wsl_path = format!("{}:{}", other_dir.display(), native_dir.display());
    assert_eq!(
        detect_binary_in_path_with(&["claude"], &OsString::from(&non_wsl_path), false),
        Some(other_claude)
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn non_utf8_claude_json_is_never_wiped_and_bom_crlf_rules_preserve_bom_and_h1() {
    use aice_governance::rules_sync::{has_markdown_directive, sync_project_workspace_rules};

    // 1. Non-UTF-8 ~/.claude.json must fail closed without wiping original bytes
    let home = fresh_dir("non_utf8_claude");
    let bad_bytes = b"{\"oauth\": \"\xff\xfe\"}\n";
    std::fs::write(home.join(".claude.json"), bad_bytes).unwrap();
    let res = setup_agents(&AgentSetupOptions {
        home_dir: Some(home.clone()),
        all: false,
        agent: Some("claude".into()),
        global_rules: false,
        global_rules_explicit: None,
    });
    assert!(res.agents[0].error.is_some(), "non-UTF-8 .claude.json must record read error");
    assert_eq!(
        std::fs::read(home.join(".claude.json")).unwrap(),
        bad_bytes,
        "non-UTF-8 .claude.json MUST NOT be wiped!"
    );

    // 2. UTF-8 BOM + CRLF AGENTS.md keeps BOM at byte 0, keeps H1 on line 1, and is idempotent
    let ws = fresh_dir("bom_crlf_rules");
    std::fs::write(ws.join("AGENTS.md"), "\u{FEFF}# Project Rules\r\n\r\nKeep me.\r\n").unwrap();
    let st1 = sync_project_workspace_rules(&ws, true, false);
    assert!(st1.updated);
    let after1 = std::fs::read_to_string(ws.join("AGENTS.md")).unwrap();
    assert!(after1.starts_with("\u{FEFF}# Project Rules\r\n"), "BOM + H1 must stay at byte 0: {after1:?}");
    assert_eq!(after1.matches('\u{FEFF}').count(), 1, "BOM must not be duplicated or buried");
    assert!(has_markdown_directive(&ws.join("AGENTS.md")));

    // Idempotent second run + BOM-prefixed top directive detection
    let st2 = sync_project_workspace_rules(&ws, true, false);
    assert!(st2.updated);
    let after2 = std::fs::read_to_string(ws.join("AGENTS.md")).unwrap();
    assert_eq!(after2.matches("<!-- AICE:START").count(), 1);

    let ws_top = fresh_dir("bom_top_dir");
    std::fs::write(
        ws_top.join("AGENTS.md"),
        "\u{FEFF}<!-- AICE:START v0.9.53 -->\r\nold\r\n<!-- AICE:END -->\r\n",
    )
    .unwrap();
    assert!(has_markdown_directive(&ws_top.join("AGENTS.md")));
    let _ = sync_project_workspace_rules(&ws_top, true, false);
    assert_eq!(
        std::fs::read_to_string(ws_top.join("AGENTS.md")).unwrap().matches("<!-- AICE:START").count(),
        1
    );

    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&ws);
    let _ = std::fs::remove_dir_all(&ws_top);
}

#[test]
fn rules_sync_preserves_crlf_in_agents_and_claude_md_without_polluting_lf() {
    use aice_governance::rules_sync::sync_project_workspace_rules;

    let ws = fresh_dir("crlf_rules");
    std::fs::write(ws.join("AGENTS.md"), "# Project Rules\r\n\r\nKeep me.\r\n").unwrap();
    std::fs::write(ws.join("CLAUDE.md"), "# Claude Guide\r\n\r\nCustom.\r\n").unwrap();

    let status = sync_project_workspace_rules(&ws, true, false);
    assert!(status.updated);
    for name in ["AGENTS.md", "CLAUDE.md"] {
        let raw = std::fs::read_to_string(ws.join(name)).unwrap();
        assert!(raw.contains("\r\n"), "{name} must keep CRLF");
        let bare_lf = raw
            .as_bytes()
            .iter()
            .enumerate()
            .any(|(i, &b)| b == b'\n' && (i == 0 || raw.as_bytes()[i - 1] != b'\r'));
        assert!(!bare_lf, "{name} mixed LF into CRLF:\n{raw:?}");
    }

    // Disable must also keep CRLF on stripped files
    let _ = sync_project_workspace_rules(&ws, false, false);
    let agents_disabled = std::fs::read_to_string(ws.join("AGENTS.md")).unwrap();
    assert!(agents_disabled.contains("\r\n"));
    assert!(
        !agents_disabled
            .as_bytes()
            .iter()
            .enumerate()
            .any(|(i, &b)| b == b'\n' && (i == 0 || agents_disabled.as_bytes()[i - 1] != b'\r'))
    );

    // Negative gate: LF AGENTS.md stays pure LF (zero CR)
    let ws_lf = fresh_dir("lf_rules");
    std::fs::write(ws_lf.join("AGENTS.md"), "# LF Rules\n\nBody.\n").unwrap();
    let st_lf = sync_project_workspace_rules(&ws_lf, true, false);
    assert!(st_lf.updated);
    let lf_raw = std::fs::read_to_string(ws_lf.join("AGENTS.md")).unwrap();
    assert!(!lf_raw.contains('\r'), "LF AGENTS.md must not gain CR");

    let _ = std::fs::remove_dir_all(&ws);
    let _ = std::fs::remove_dir_all(&ws_lf);
}

#[test]
fn path_containment_rejects_distinct_case_dirs_on_case_sensitive_ext4() {
    use aice_governance::path_guard::is_path_contained;

    let base = fresh_dir("case_guard");
    let upper = base.join("CaseRoot");
    let lower = base.join("caseroot");
    std::fs::create_dir_all(&upper).unwrap();
    std::fs::create_dir_all(&lower).unwrap();
    std::fs::write(lower.join("secret.txt"), "outside").unwrap();

    // Negative gate: distinct directories differing only by case MUST remain rejected on ext4
    assert!(
        !is_path_contained(&lower.join("secret.txt"), &upper, &[]),
        "distinct case directory must NEVER pass containment"
    );
    assert!(is_path_contained(&upper.join("inside.txt"), &upper, &[]));

    // Negative gate: project_root == "/" or blocked system paths (even uppercase /ETC) MUST be rejected
    assert!(!is_path_contained(std::path::Path::new("/home/victim/.ssh/id_rsa"), std::path::Path::new("/"), &[]));
    assert!(!is_path_contained(std::path::Path::new("/ETC/passwd"), &upper, &[PathBuf::from("/ETC")]));

    // Goose YAML quoting safely handles spaces and colons
    let yml = aice_governance::agents_yaml::upsert_goose_yaml_str_with_cmd(
        None,
        "config.yaml",
        "/opt/my dir/aice:v1",
    )
    .expect("goose yaml");
    assert!(yml.contains("cmd: \"/opt/my dir/aice:v1\""), "goose cmd must be quoted: {yml}");

    let _ = std::fs::remove_dir_all(&base);
}
