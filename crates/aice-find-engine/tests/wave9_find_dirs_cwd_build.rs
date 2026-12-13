use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use aice_find_engine::{FindWalkOpts, walk_governed_with_opts};
use aice_governance::{FindOp, OutputSurface, PipelineRequest, SearchOp, authorize};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aice_w9_find_{tag}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        Self { path: dir }
    }

    fn write(&self, rel: &str, data: &[u8]) {
        let p = self.path.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("mkdir parent");
        }
        fs::write(p, data).expect("write");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn find_op(targets: Vec<&str>, dirs_only: bool) -> FindOp {
    FindOp {
        pattern: None,
        targets: targets.into_iter().map(String::from).collect(),
        target_paths: Vec::new(),
        depth: None,
        dirs_only,
        search: None,
        full: false,
        max_tokens: None,
        json: false,
    }
}

fn rels(root: &Path, paths: &[PathBuf]) -> Vec<String> {
    let canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    paths
        .iter()
        .map(|p| {
            p.strip_prefix(root)
                .or_else(|_| p.strip_prefix(&canon))
                .unwrap_or(p)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

#[test]
fn dirs_only_emits_directories_respecting_ignores_depth_overlap_and_prescan() {
    let td = TempDir::new("dirs_only");
    td.write("aice.config.json", b"{\"enabled\": true, \"outDir\": \"gen\"}\n");
    td.write("src/a.rs", b"pub fn a() {}\n");
    td.write("src/sub/b.rs", b"pub fn b() {}\n");
    td.write("src/sub/deep/c.rs", b"pub fn c() {}\n");
    td.write(".hidden_dir/h.rs", b"pub fn h() {}\n");
    td.write("node_modules/pkg/index.js", b"export {};\n");
    td.write("gen/g.rs", b"pub fn g() {}\n");
    fs::create_dir_all(td.path.join("empty_dir")).unwrap();

    let req = authorize(PipelineRequest::new(find_op(vec![], true), td.path.clone(), OutputSurface::Cli)).unwrap();
    let out = walk_governed_with_opts(
        req.state(),
        &FindWalkOpts { dirs_only: true, ..FindWalkOpts::default() },
    )
    .unwrap();
    let got = rels(&td.path, &out.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>());
    assert_eq!(got, vec!["empty_dir", "src", "src/sub", "src/sub/deep"]);
    assert!(out.boundary_dirs.is_empty());

    // max_depth = 1 emits only depth-1 directories
    let d1 = walk_governed_with_opts(
        req.state(),
        &FindWalkOpts { dirs_only: true, max_depth: Some(1), ..FindWalkOpts::default() },
    )
    .unwrap();
    assert_eq!(
        rels(&td.path, &d1.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>()),
        vec!["empty_dir", "src"]
    );
    assert!(d1.boundary_dirs.is_empty());

    // Overlapping explicit targets ["src", "src/sub"] deduplicate and include "src"
    let ov_req = authorize(PipelineRequest::new(
        find_op(vec!["src", "src/sub"], true),
        td.path.clone(),
        OutputSurface::Cli,
    ))
    .unwrap();
    let ov = walk_governed_with_opts(
        ov_req.state(),
        &FindWalkOpts {
            dirs_only: true,
            explicit_targets: vec!["src".into(), "src/sub".into()],
            ..FindWalkOpts::default()
        },
    )
    .unwrap();
    assert_eq!(
        rels(&td.path, &ov.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>()),
        vec!["src", "src/sub", "src/sub/deep"]
    );

    // Single-child prescan chain with max_depth=1 still returns the prescanned directory
    let chain = TempDir::new("prescan_dirs");
    chain.write("aice.config.json", b"{\"enabled\": true}\n");
    chain.write("only/nested/file.rs", b"fn x() {}\n");
    let ch_req = authorize(PipelineRequest::new(find_op(vec![], true), chain.path.clone(), OutputSurface::Cli)).unwrap();
    let ch_out = walk_governed_with_opts(
        ch_req.state(),
        &FindWalkOpts { dirs_only: true, max_depth: Some(2), ..FindWalkOpts::default() },
    )
    .unwrap();
    assert_eq!(
        rels(&chain.path, &ch_out.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>()),
        vec!["only", "only/nested"]
    );
}

#[test]
fn build_dir_gitignore_and_explicit_target_preservation() {
    let td = TempDir::new("build_gi");
    td.write("aice.config.json", b"{\"enabled\": true}\n");
    td.write(".gitignore", b"target/\n/build/\n!dist/\n");
    td.write("src/main.rs", b"fn main() {}\n");
    td.write("src/build/mod.rs", b"pub fn builder() {}\n");
    td.write("src/build/日本語.py", b"print('ok')\n");
    td.write("src/dist/mod.rs", b"pub fn dist_mod() {}\n");
    td.write("src/sub/.gitignore", b"build/\n");
    td.write("src/sub/build/ignored.rs", b"fn nope() {}\n");
    td.write("build/foo.py", b"print('artifact')\n");
    td.write("build/sub/bar.py", b"print('sub')\n");
    td.write("dist/unignored.js", b"export const x = 1;\n");

    let req = authorize(PipelineRequest::new(find_op(vec![], false), td.path.clone(), OutputSurface::Cli)).unwrap();
    let out = walk_governed_with_opts(req.state(), &FindWalkOpts::default()).unwrap();
    let found = rels(&td.path, &out.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>());
    assert!(found.contains(&"src/build/mod.rs".to_string()), "found={found:?}");
    assert!(found.contains(&"src/build/日本語.py".to_string()), "found={found:?}");
    assert!(found.contains(&"src/dist/mod.rs".to_string()), "found={found:?}");
    assert!(found.contains(&"dist/unignored.js".to_string()), "found={found:?}");
    assert!(!found.contains(&"build/foo.py".to_string()), "root build must stay ignored: {found:?}");
    assert!(!found.contains(&"src/sub/build/ignored.rs".to_string()), "nested .gitignore must apply: {found:?}");

    // Explicit target build/foo.py or build/ MUST surface build files
    for target in ["build/foo.py", "build", "build/", "./build/sub/bar.py"] {
        let s_op = SearchOp {
            pattern: "print".into(),
            targets: vec![target.into()],
            target_paths: Vec::new(),
            context_lines: None,
            line_numbers: true,
            symbol: None,
            files_with_matches: false,
            full: false,
            max_tokens: None,
            json: false,
            stats: false,
        };
        let s_req = authorize(PipelineRequest::new(s_op, td.path.clone(), OutputSurface::Cli)).unwrap();
        let s_out = walk_governed_with_opts(
            s_req.state(),
            &FindWalkOpts {
                explicit_targets: vec![target.into()],
                walk_project_root_if_untargeted: false,
                ..FindWalkOpts::default()
            },
        )
        .unwrap();
        let s_rels = rels(&td.path, &s_out.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>());
        assert!(!s_rels.is_empty(), "explicit target `{target}` was dropped");
    }
}

#[test]
fn cwd_subdir_walk_stays_in_cwd_and_respects_symlinks() {
    let td = TempDir::new("cwd_walk");
    td.write("aice.config.json", b"{\"enabled\": true}\n");
    td.write("packages/web/src/app.ts", b"export const web = 1;\n");
    td.write("packages/web/src/sub/util.ts", b"export const u = 2;\n");
    td.write("packages/api/src/srv.ts", b"export const api = 3;\n");
    td.write("build/local.py", b"print('in build')\n");

    let web_cwd = td.path.join("packages/web");
    let req = authorize(PipelineRequest::new(find_op(vec![], false), web_cwd.clone(), OutputSurface::Cli)).unwrap();
    let out = walk_governed_with_opts(req.state(), &FindWalkOpts::default()).unwrap();
    let found = rels(&td.path, &out.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>());
    assert_eq!(found, vec!["packages/web/src/app.ts", "packages/web/src/sub/util.ts"]);

    // dirs_only from cwd stays scoped to cwd
    let d_req = authorize(PipelineRequest::new(find_op(vec![], true), web_cwd, OutputSurface::Cli)).unwrap();
    let d_out = walk_governed_with_opts(
        d_req.state(),
        &FindWalkOpts { dirs_only: true, ..FindWalkOpts::default() },
    )
    .unwrap();
    assert_eq!(
        rels(&td.path, &d_out.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>()),
        vec!["packages/web/src", "packages/web/src/sub"]
    );

    // Running from cwd = build/ walks inside build/ cleanly
    let b_req = authorize(PipelineRequest::new(find_op(vec![], false), td.path.join("build"), OutputSurface::Cli)).unwrap();
    let b_out = walk_governed_with_opts(b_req.state(), &FindWalkOpts::default()).unwrap();
    assert_eq!(
        rels(&td.path, &b_out.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>()),
        vec!["build/local.py"]
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let outside = TempDir::new("cwd_outside");
        outside.write("secret.txt", b"secret\n");
        symlink(&outside.path, td.path.join("packages/web/escape")).unwrap();
        let esc_req = authorize(PipelineRequest::new(find_op(vec![], false), td.path.join("packages/web"), OutputSurface::Cli)).unwrap();
        let esc_out = walk_governed_with_opts(esc_req.state(), &FindWalkOpts::default()).unwrap();
        let esc_rels = rels(&td.path, &esc_out.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>());
        assert!(!esc_rels.iter().any(|r| r.contains("escape") || r.contains("secret")));
    }
}

#[test]
fn non_root_build_dist_out_preserved_when_no_gitignore_while_root_noise_skipped() {
    let td = TempDir::new("no_gi_nested_build");
    td.write("aice.config.json", b"{\"enabled\": true}\n");
    td.write("src/main.rs", b"fn main() {}\n");
    td.write("src/build/mod.rs", b"pub fn builder() {}\n");
    td.write("src/dist/mod.rs", b"pub fn dist_mod() {}\n");
    td.write("src/out/mod.rs", b"pub fn out_mod() {}\n");
    td.write("build/noise.txt", b"artifact\n");
    td.write("dist/bundle.js", b"bundle\n");
    td.write("out/gen.txt", b"gen\n");

    let req = authorize(PipelineRequest::new(find_op(vec![], false), td.path.clone(), OutputSurface::Cli)).unwrap();
    let out = walk_governed_with_opts(req.state(), &FindWalkOpts::default()).unwrap();
    let found = rels(&td.path, &out.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>());
    assert_eq!(
        found,
        vec![
            "src/build/mod.rs",
            "src/dist/mod.rs",
            "src/main.rs",
            "src/out/mod.rs",
        ]
    );

    // dirs_only also sees nested src/build, src/dist, src/out while skipping root build/dist/out
    let d_req = authorize(PipelineRequest::new(find_op(vec![], true), td.path.clone(), OutputSurface::Cli)).unwrap();
    let d_out = walk_governed_with_opts(
        d_req.state(),
        &FindWalkOpts { dirs_only: true, ..FindWalkOpts::default() },
    )
    .unwrap();
    assert_eq!(
        rels(&td.path, &d_out.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>()),
        vec!["src", "src/build", "src/dist", "src/out"]
    );

    // Explicit root build target still works even without .gitignore
    let exp_req = authorize(PipelineRequest::new(find_op(vec!["build/noise.txt"], false), td.path.clone(), OutputSurface::Cli)).unwrap();
    let exp_out = walk_governed_with_opts(
        exp_req.state(),
        &FindWalkOpts {
            explicit_targets: vec!["build/noise.txt".into()],
            ..FindWalkOpts::default()
        },
    )
    .unwrap();
    assert_eq!(
        rels(&td.path, &exp_out.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>()),
        vec!["build/noise.txt"]
    );
}
