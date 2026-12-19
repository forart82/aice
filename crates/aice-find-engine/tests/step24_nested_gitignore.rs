use std::fs;
use std::path::{Path, PathBuf};

use aice_find_engine::{FindWalkOpts, walk_governed_with_opts};
use aice_governance::{FindOp, OutputSurface, PipelineRequest, authorize};

fn make_temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("aice_step24_gi_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn walk_dir(root: &Path) -> Vec<String> {
    let op = FindOp {
        pattern: None,
        targets: Vec::new(),
        target_paths: Vec::new(),
        depth: None,
        dirs_only: false,
        search: None,
        full: false,
        max_tokens: None,
        json: false,
    };
    let req = authorize(PipelineRequest::new(op, root.to_path_buf(), OutputSurface::Cli))
        .expect("authorize");
    let out = walk_governed_with_opts(req.state(), &FindWalkOpts::default()).expect("walk");
    out.files
        .into_iter()
        .map(|f| f.path.strip_prefix(root).unwrap_or(&f.path).to_string_lossy().replace('\\', "/"))
        .collect()
}

#[test]
fn nested_catchall_gitignore_prunes_dir_without_leaking_children() {
    let root = make_temp("prune");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();

    let cache = root.join("benchmarks/results");
    fs::create_dir_all(cache.join("run_01/sub")).unwrap();
    fs::write(cache.join(".gitignore"), "*\n!.gitignore\n!.gitkeep\n").unwrap();
    for i in 0..50 {
        fs::write(cache.join(format!("run_01/sub/artifact_{i}.json")), "{}\n").unwrap();
    }

    let files = walk_dir(&root);
    assert!(files.iter().any(|p| p == "src/main.rs"), "missing src/main.rs: {files:?}");
    assert!(
        !files.iter().any(|p| p.contains("artifact_")),
        "nested catch-all .gitignore leaked artifacts: {files:?}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn nested_catchall_with_source_negation_does_not_hide_source_file() {
    let root = make_temp("negation");
    let sub = root.join("generated");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join(".gitignore"), "*\n!important.rs\n").unwrap();
    fs::write(sub.join("important.rs"), "pub fn keep() {}\n").unwrap();
    fs::write(sub.join("noise.rs"), "pub fn drop_me() {}\n").unwrap();

    let files = walk_dir(&root);
    assert!(
        files.iter().any(|p| p == "generated/important.rs"),
        "source negation !important.rs must not be hidden: {files:?}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn normal_gitignore_without_catchall_does_not_prune_dir() {
    let root = make_temp("normal");
    let sub = root.join("logs");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join(".gitignore"), "*.log\n").unwrap();
    fs::write(sub.join("keep.rs"), "pub fn keep() {}\n").unwrap();

    let files = walk_dir(&root);
    assert!(
        files.iter().any(|p| p == "logs/keep.rs"),
        "non-catchall .gitignore must not prune directory: {files:?}"
    );
    let _ = fs::remove_dir_all(&root);
}
