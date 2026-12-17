/// Guards default AICE IR output against token/size expansion from `raw "..."`
/// or `directive "..."` wrappers.
///
/// Returns `false` (triggering native fallback) when `ir` contains a `raw "` or
/// `directive "` wrapper AND `ir.len() > native.len() * 110 / 100`.
pub fn ir_quality_guard(native: &str, ir: &str) -> bool {
    let has_wrapper = ir.contains("raw \"") || ir.contains("directive \"");
    if !has_wrapper {
        return true;
    }
    let max_len = (native.len() as u128 * 110 / 100) as usize;
    ir.len() <= max_len
}
