use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_telemetry::{
    RoutingEvent, append_routing_event, load_routing_events, record_hook_routing_event,
    with_suppressed_telemetry,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn fresh_dir(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("aice_step20_tel_{label}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
fn hook_routing_event_roundtrip_and_suppression_guard() {
    let dir = fresh_dir("routing_suppr");
    let rpath = dir.join("routing.jsonl");
    let evt = RoutingEvent {
        timestamp_ms: 1_700_000_000_000,
        project_root: dir.display().to_string(),
        project_name: "proj".to_string(),
        agent: "agy".to_string(),
        tool: "run_command".to_string(),
        target: "src/lib.rs".to_string(),
        routing: "hook_blocked".to_string(),
        reason: "shell_write_bypass".to_string(),
        voluntary: false,
        surface: "hook".to_string(),
    };

    append_routing_event(&rpath, &evt).expect("append routing");
    let loaded = load_routing_events(&rpath, false);
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0], evt);

    // Suppressed context must return Ok(()) without touching disk
    let sup_res = with_suppressed_telemetry(|| record_hook_routing_event(&evt));
    assert!(sup_res.is_ok());

    let _ = fs::remove_dir_all(&dir);
}
