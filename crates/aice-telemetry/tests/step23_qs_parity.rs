//! Step 23_02 Rule 01: Cross-language `Q(S)` parity between Rust `aice-telemetry`
//! and Python `benchmarks/runner/config.py`.
use std::fs;
use std::path::Path;

use aice_telemetry::{
    QUOTA_W_CACHE_READ, QUOTA_W_OUTPUT, QUOTA_W_UNCACHED_IN, compute_billable_quota,
};

fn parse_py_float_const(src: &str, name: &str) -> f64 {
    let prefix = format!("{name} = ");
    let line = src
        .lines()
        .find(|l| l.trim_start().starts_with(&prefix))
        .unwrap_or_else(|| panic!("missing Python constant {name} in benchmarks/runner/config.py"));
    let rhs = line.split_once('=').unwrap().1.trim();
    rhs.parse::<f64>()
        .unwrap_or_else(|e| panic!("failed to parse {name}={rhs}: {e}"))
}

#[test]
fn s23_rule01_qs_weights_and_outputs_match_python_runner_config() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    let py_cfg_path = repo_root.join("benchmarks/runner/config.py");
    let py_src = fs::read_to_string(&py_cfg_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", py_cfg_path.display()));

    let py_w_in = parse_py_float_const(&py_src, "QUOTA_W_UNCACHED_IN");
    let py_w_cache = parse_py_float_const(&py_src, "QUOTA_W_CACHE_READ");
    let py_w_out = parse_py_float_const(&py_src, "QUOTA_W_OUTPUT");

    assert_eq!(QUOTA_W_UNCACHED_IN, 1.0);
    assert_eq!(QUOTA_W_CACHE_READ, 0.1);
    assert_eq!(QUOTA_W_OUTPUT, 4.0);
    assert_eq!(QUOTA_W_UNCACHED_IN, py_w_in, "QUOTA_W_UNCACHED_IN drift vs Python");
    assert_eq!(QUOTA_W_CACHE_READ, py_w_cache, "QUOTA_W_CACHE_READ drift vs Python");
    assert_eq!(QUOTA_W_OUTPUT, py_w_out, "QUOTA_W_OUTPUT drift vs Python");

    // Identical synthetic sessions verified against Python `round(1.0*u + 0.1*c + 4.0*o, 2)`:
    let vectors: &[(usize, usize, usize, f64)] = &[
        (0, 0, 0, 0.0),
        (1_000, 0, 0, 1_000.0),
        (0, 10_000, 0, 1_000.0),
        (0, 0, 250, 1_000.0),
        (1_234, 56_789, 432, 8_640.9),
        (3_500, 120_003, 910, 19_140.3),
        (17, 3, 5, 37.3),
    ];
    for &(uncached_in, cache_read, output, expected) in vectors {
        let got = compute_billable_quota(uncached_in, cache_read, output);
        assert!(
            (got - expected).abs() < 1e-9,
            "Q(S) mismatch for ({uncached_in}, {cache_read}, {output}): got {got}, expected {expected}"
        );
    }
}
