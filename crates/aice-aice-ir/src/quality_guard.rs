/// Universal AICE IR quality guard using a caller-supplied cost function
/// (e.g., exact `cl100k_base` BPE token count from `aice-batch-read`, or byte length standalone).
///
/// Returns `true` iff `measure(ir) <= measure(native) * 1.10` (`measure(ir) * 100 <= measure(native) * 110`).
/// Applies unconditionally to ALL AICE IR output — no wrapper-only bypass.
pub fn ir_quality_guard_with(
    native: &str,
    ir: &str,
    measure: impl Fn(&str) -> usize,
) -> bool {
    let native_cost = measure(native) as u128;
    let ir_cost = measure(ir) as u128;
    ir_cost * 100 <= native_cost * 110
}

/// Standalone byte-length AICE IR quality guard (`<= 1.10x` native bytes).
///
/// Keeps `aice-aice-ir` strictly dependency-free; callers with BPE tokenizers
/// should use [`ir_quality_guard_with`].
pub fn ir_quality_guard(native: &str, ir: &str) -> bool {
    ir_quality_guard_with(native, ir, str::len)
}
