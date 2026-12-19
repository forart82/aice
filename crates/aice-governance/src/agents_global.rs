use std::path::Path;

use crate::rules_sync::{
    GLOBAL_GEMINI_RULES_MARKDOWN, remove_always_on_rule_file, remove_markdown_directive,
    upsert_markdown_directive,
};

/// Global Gemini/Antigravity rules: `~/.gemini/GEMINI.md` carries the single
/// marker-bounded MCP-first card (default ON). `config/rules/aice.md` would
/// double-inject the same prompt, so it is always removed here.
/// `Some(false)` (`--no-global-rules`) strips the card as well.
pub(crate) fn sync_global_gemini(home: &Path, mode: Option<bool>) -> Result<(), String> {
    let md = home.join(".gemini/GEMINI.md");
    remove_always_on_rule_file(&home.join(".gemini/config/rules/aice.md"), true);
    if mode == Some(false) {
        return remove_markdown_directive(&md, true).map(|_| ());
    }
    upsert_markdown_directive(&md, Some(GLOBAL_GEMINI_RULES_MARKDOWN), false, false).map(|_| ())
}
