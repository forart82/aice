/// Hard Rule 4 anti-bloat ceiling: IR may never exceed `1.10x` native cost.
pub const IR_CEILING_PCT: u128 = 110;

/// Rule 4 break-even emit gate: IR is emitted only when it genuinely compresses to `<= 0.85x`.
pub const IR_EMIT_PCT: u128 = 85;

/// Read-only IR header tag appended to `// file:` lines whenever a target emits IR.
pub const IR_READ_ONLY_TAG: &str = " [ir:read-only]";

/// `ir_cost * 100 <= native_cost * pct` without overflow.
pub fn ir_cost_within_pct(ir_cost: usize, native_cost: usize, pct: u128) -> bool {
    (ir_cost as u128) * 100 <= (native_cost as u128) * pct
}

/// Universal AICE IR quality guard using a caller-supplied cost function
/// (e.g., exact `cl100k_base` BPE token count from `aice-batch-read`, or byte length standalone).
///
/// Returns `true` iff `measure(ir) <= measure(native) * 1.10` (`measure(ir) * 100 <= measure(native) * 110`).
/// This is the hard ceiling only; emission decisions use [`ir_emit_gate_with`].
pub fn ir_quality_guard_with(
    native: &str,
    ir: &str,
    measure: impl Fn(&str) -> usize,
) -> bool {
    ir_cost_within_pct(measure(ir), measure(native), IR_CEILING_PCT)
}

/// Standalone byte-length AICE IR quality guard (`<= 1.10x` native bytes).
///
/// Keeps `aice-aice-ir` strictly dependency-free; callers with BPE tokenizers
/// should use [`ir_quality_guard_with`].
pub fn ir_quality_guard(native: &str, ir: &str) -> bool {
    ir_quality_guard_with(native, ir, str::len)
}

/// Rule 4 per-block emit decision from precomputed costs: inside the `<= 1.10x` ceiling AND
/// genuinely compressing to `<= 0.85x`; otherwise the caller emits `1.00x` verbatim native.
pub fn ir_emit_costs_ok(ir_cost: usize, native_cost: usize) -> bool {
    ir_cost_within_pct(ir_cost, native_cost, IR_CEILING_PCT) && ir_cost_within_pct(ir_cost, native_cost, IR_EMIT_PCT)
}

/// Rule 4 emit gate: `measure(ir) <= 0.85x measure(native)` (and therefore within `1.10x`).
/// `ir` must include every anchor (`// [Lx-Ly]`) the caller will actually emit.
pub fn ir_emit_gate_with(native: &str, ir: &str, measure: impl Fn(&str) -> usize) -> bool {
    ir_emit_costs_ok(measure(ir), measure(native))
}

/// Assembled-output emit gate: also charges the once-per-target `[ir:read-only]` header tag
/// an IR read pays, so mostly-native mixed outputs fall back to clean `1.00x` native.
pub fn ir_emit_gate_assembled_with(native: &str, ir: &str, measure: impl Fn(&str) -> usize) -> bool {
    ir_emit_costs_ok(measure(ir).saturating_add(measure(IR_READ_ONLY_TAG)), measure(native))
}
