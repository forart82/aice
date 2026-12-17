pub mod agents;
pub mod agents_formats;
pub mod agents_hooks;
mod agents_hooks_cfg;
mod agents_hooks_fallback;
mod agents_hooks_rewrite;
pub mod agents_hooks_script;
mod agents_hooks_shell;
mod agents_hooks_translate;
pub mod agents_inspect;
pub mod agents_render;
pub mod agents_yaml;
pub mod binary_probe;
pub mod config;
pub mod config_discovery;
mod config_idioms;
mod config_jsonc;
pub mod config_report;
pub mod heredoc_targets;
pub mod hunk_scan;
pub mod json;
mod json_parser;
pub mod ops;
pub mod path_guard;
mod rules_idioms;
pub mod rules_markdown;
pub mod rules_sync;
pub mod target_spec;
pub mod typestate;
mod typestate_targets;

pub use agents::{
    AgentActionResult, AgentSetupOptions, AgentStatusEntry, HookMode, SupportedAgentId,
    format_agents_status_table, get_agents_status, hook_script_path, remove_agents, setup_agents,
    setup_agents_with_hook,
};
pub use binary_probe::{
    BinaryProbeResult, is_binary_extension, probe_binary, probe_bytes, probe_bytes_with_partial,
    probe_file,
};
pub use config::{
    ConfigPatch, ProjectStatusReport, load_config, load_config_checked, project_status,
    save_config, set_project_enabled, set_project_enabled_with_mode,
    set_project_enabled_with_opts, write_mcp_schema_files,
};
pub use config_discovery::{
    AiceConfig, AiceMode, AiceSurfaceMode, IDIOMS_CONFIG_FILE, find_idioms_config_path,
    find_project_root, load_idioms_config_raw, strip_jsonc_comments,
    strip_jsonc_comments_checked,
};
pub use json::{JsonError, JsonValue, escape_json_str, parse_json};
pub use ops::{
    AdminAction, AdminOp, FindOp, NonAdminOp, OperationKind, OperationTargets, ReadOp, SearchOp,
    WriteOp, split_target_selector, split_target_selector_in_dir, strip_selector,
};
pub use path_guard::{AuthorizedPath, OutputSurface};
pub use rules_sync::{
    ALWAYS_ON_AICE_RULE_FILE, MANDATORY_AGENT_RULES_CLI_MARKDOWN, MANDATORY_AGENT_RULES_MARKDOWN,
    MANDATORY_AGENT_RULES_MCP_MARKDOWN, MAX_AGENTS_MD_BYTES, MAX_BASE_RULES_TOKENS,
    MAX_PINNED_IDIOMS_COUNT, MAX_PINNED_IDIOMS_TABLE_TOKENS, PinnedIdiomEntry, RulesSyncStatus,
    estimate_markdown_tokens, format_pinned_idioms_section, mandatory_rules_for_mode,
    mandatory_rules_for_mode_with_idioms, render_rules_with_pinned_idioms, sync_agents_rules,
    sync_project_workspace_rules, sync_project_workspace_rules_for_mode,
    sync_project_workspace_rules_with_idioms, sync_project_workspace_rules_with_opts,
};
pub use target_spec::{
    has_non_drive_colon_slash, has_non_drive_colon_slash_str, has_regex_selector_part,
    is_valid_selector_tail,
};
pub use typestate::{
    AdminGoverned, GovernanceError, Governed, PipelineRequest, Raw, authorize, authorize_admin,
    resolve_aice_home,
};
