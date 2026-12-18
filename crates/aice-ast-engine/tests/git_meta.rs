use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aice_ast_engine::git_meta::{
    GitBudget, HIGH_CHURN_THRESHOLD, blame_line_span, clear_git_meta_cache, file_churn_and_latest,
    focused_symbol_git_meta, has_git_root, symbol_line_history,
};

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn temp_dir(tag: &str) -> PathBuf {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("aice_git_meta_{tag}_{}_{ns}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn run_git_at(dir: &Path, args: &[&str], author: &str, days_ago: u64) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let ts = format!("{} +0000", now.saturating_sub(days_ago * 86_400));
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", author)
        .env("GIT_AUTHOR_EMAIL", format!("{author}@example.com"))
        .env("GIT_COMMITTER_NAME", author)
        .env("GIT_COMMITTER_EMAIL", format!("{author}@example.com"))
        .env("GIT_AUTHOR_DATE", &ts)
        .env("GIT_COMMITTER_DATE", &ts)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn setup_repo_with_history() -> PathBuf {
    let dir = temp_dir("hist");
    run_git_at(&dir, &["init", "-q"], "alice", 50);
    run_git_at(&dir, &["config", "user.name", "alice"], "alice", 50);
    run_git_at(&dir, &["config", "user.email", "alice@example.com"], "alice", 50);

    let src_dir = dir.join("src");
    fs::create_dir_all(&src_dir).unwrap();
    let order = src_dir.join("order.rs");
    let low = src_dir.join("low.rs");

    fs::write(&low, "pub fn low() -> i32 {\n    1\n}\n").unwrap();
    fs::write(
        &order,
        "pub fn calc(sub: i64) -> i64 {\n    let vat = sub / 5;\n    sub + vat\n}\n",
    )
    .unwrap();
    run_git_at(&dir, &["add", "."], "alice", 45);
    run_git_at(&dir, &["commit", "-q", "-m", "initial order calc"], "alice", 45);

    fs::write(
        &order,
        "pub fn calc(sub: i64) -> i64 {\n    let vat = (sub * 20) / 100;\n    sub + vat\n}\n",
    )
    .unwrap();
    run_git_at(&dir, &["commit", "-q", "-am", "round VAT per line item"], "alice", 14);

    fs::write(
        &order,
        "pub fn calc(sub: i64) -> i64 {\n    let vat = (sub * 21) / 100;\n    sub + vat\n}\n",
    )
    .unwrap();
    run_git_at(&dir, &["commit", "-q", "-am", "try 21 percent EU VAT"], "bob", 11);

    // Real git revert commit
    run_git_at(&dir, &["revert", "--no-edit", "HEAD"], "bob", 9);

    // 5th commit with a deliberately > 52 char subject to test truncation
    fs::write(
        &order,
        "pub fn calc(sub: i64) -> i64 {\n    let vat = ((sub * 20) + 50) / 100;\n    sub + vat\n}\n",
    )
    .unwrap();
    run_git_at(
        &dir,
        &[
            "commit",
            "-q",
            "-am",
            "fix VAT rounding on discount with a deliberately long commit subject line",
        ],
        "alice",
        3,
    );
    dir
}

#[test]
fn real_git_repo_blame_churn_history_and_dirty_detection() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_git_meta_cache();
    let dir = setup_repo_with_history();

    assert_eq!(has_git_root(&dir).as_deref(), Some(dir.as_path()));
    assert_eq!(has_git_root(&dir.join("src")).as_deref(), Some(dir.as_path()));

    let budget = GitBudget::new(Duration::from_millis(1500), Duration::from_millis(3000));
    let blame = blame_line_span(&dir, "src/order.rs", 1, 4, &budget).expect("blame");
    assert!(!blame.dirty);
    assert_eq!(blame.author, "alice");
    assert_eq!(blame.age, "3d");
    assert_eq!(blame.line, Some(2));
    assert!(blame.subject.chars().count() <= 52, "subject not truncated: {}", blame.subject);
    assert!(blame.subject.starts_with("fix VAT rounding on discount"));
    assert_eq!(blame.hash.len(), 7);

    // 4 commits within 30 days (45d-ago initial commit excluded from 30d churn count)
    let churn = file_churn_and_latest(&dir, "src/order.rs", &budget).expect("churn");
    assert_eq!(churn.file_churn_30d, 4);
    assert!(churn.file_churn_30d >= HIGH_CHURN_THRESHOLD);
    assert!(churn.history.is_empty());

    let hist = symbol_line_history(&dir, "src/order.rs", 1, 4, 5, &budget);
    assert!(hist.len() >= 3, "expected >=3 line commits, got {hist:?}");
    assert!(
        hist.iter().any(|c| c.subject.to_ascii_lowercase().contains("revert")),
        "revert commit missing from history: {hist:?}"
    );

    // Focused high-churn automatically populates history; low-churn (45d old -> 0/30d) does not.
    let focused_hi = focused_symbol_git_meta(&dir, "src/order.rs", 1, 4, &budget).expect("hi");
    assert!(focused_hi.file_churn_30d >= HIGH_CHURN_THRESHOLD);
    assert!(focused_hi.history.len() >= 3);

    let focused_lo = focused_symbol_git_meta(&dir, "src/low.rs", 1, 3, &budget).expect("lo");
    assert_eq!(focused_lo.file_churn_30d, 0);
    assert!(focused_lo.history.is_empty());

    // Cache hit proof: with PATH emptied, cached log query still succeeds without spawning.
    let orig_path = std::env::var_os("PATH");
    unsafe { std::env::set_var("PATH", "/nonexistent_aice_cache_check") };
    let cached = file_churn_and_latest(&dir, "src/order.rs", &budget);
    match orig_path {
        Some(v) => unsafe { std::env::set_var("PATH", v) },
        None => unsafe { std::env::remove_var("PATH") },
    }
    assert_eq!(cached.expect("cached churn").file_churn_30d, 4);

    // Dirty uncommitted working-tree edit must be detected (never stale clean cache).
    fs::write(
        dir.join("src/order.rs"),
        "pub fn calc(sub: i64) -> i64 {\n    let vat = ((sub * 19) + 50) / 100;\n    sub + vat\n}\n",
    )
    .unwrap();
    let dirty_blame = blame_line_span(&dir, "src/order.rs", 1, 4, &budget).expect("dirty blame");
    assert!(dirty_blame.dirty, "expected dirty=true after uncommitted edit");
    assert_eq!(dirty_blame.line, Some(2));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn non_git_dir_spawns_zero_processes() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_git_meta_cache();
    let dir = temp_dir("nongit");
    fs::write(dir.join("plain.rs"), "fn a() {}\n").unwrap();

    // Place a spy `git` binary in PATH that creates a marker file if ever executed.
    let bin_dir = temp_dir("spybin");
    let marker = bin_dir.join("spawned.marker");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = format!("#!/bin/sh\necho spawned > \"{}\"\nexit 0\n", marker.display());
        let git_bin = bin_dir.join("git");
        fs::write(&git_bin, script).unwrap();
        let mut perms = fs::metadata(&git_bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&git_bin, perms).unwrap();
    }

    let orig_path = std::env::var_os("PATH");
    unsafe { std::env::set_var("PATH", &bin_dir) };
    let res = (
        has_git_root(&dir),
        blame_line_span(&dir, "plain.rs", 1, 1, &GitBudget::default()),
        file_churn_and_latest(&dir, "plain.rs", &GitBudget::default()),
        symbol_line_history(&dir, "plain.rs", 1, 1, 5, &GitBudget::default()),
    );
    match orig_path {
        Some(v) => unsafe { std::env::set_var("PATH", v) },
        None => unsafe { std::env::remove_var("PATH") },
    }

    assert!(res.0.is_none());
    assert!(res.1.is_none());
    assert!(res.2.is_none());
    assert!(res.3.is_empty());
    assert!(!marker.exists(), "git subprocess was spawned outside a git repo!");

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&bin_dir);
}

#[test]
fn bad_path_and_timeout_stress_degrade_gracefully() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_git_meta_cache();
    let dir = setup_repo_with_history();

    // 1. Nonexistent PATH -> graceful None in < 200ms
    let orig_path = std::env::var_os("PATH");
    unsafe { std::env::set_var("PATH", "/nonexistent_aice_path_9999") };
    let t0 = Instant::now();
    let b = blame_line_span(&dir, "src/order.rs", 1, 4, &GitBudget::default());
    let elapsed_bad = t0.elapsed();
    assert!(b.is_none());
    assert!(elapsed_bad < Duration::from_millis(200), "bad PATH took {elapsed_bad:?}");

    // 2. Slow git binary -> killed cleanly near 150ms per-call timeout (far below 2000ms sleep)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        clear_git_meta_cache();
        let slow_bin = temp_dir("slowbin");
        let git_bin = slow_bin.join("git");
        fs::write(&git_bin, "#!/bin/sh\nsleep 2\n").unwrap();
        let mut perms = fs::metadata(&git_bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&git_bin, perms).unwrap();

        unsafe { std::env::set_var("PATH", &slow_bin) };
        let t1 = Instant::now();
        let res = file_churn_and_latest(&dir, "src/order.rs", &GitBudget::default());
        let elapsed_slow = t1.elapsed();
        assert!(res.is_none(), "timed-out git must return None");
        assert!(
            elapsed_slow < Duration::from_millis(400),
            "timeout kill took too long: {elapsed_slow:?}"
        );
        let _ = fs::remove_dir_all(&slow_bin);
    }

    match orig_path {
        Some(v) => unsafe { std::env::set_var("PATH", v) },
        None => unsafe { std::env::remove_var("PATH") },
    }

    // 3. Exhausted budget -> immediate None
    clear_git_meta_cache();
    let zero_budget = GitBudget::new(Duration::from_millis(0), Duration::from_millis(0));
    assert!(blame_line_span(&dir, "src/order.rs", 1, 4, &zero_budget).is_none());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn linked_git_worktree_invalidates_cache_on_new_commit() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_git_meta_cache();
    let main_repo = setup_repo_with_history();
    let wt_dir = temp_dir("linked_wt");
    let _ = fs::remove_dir_all(&wt_dir);

    run_git_at(
        &main_repo,
        &["worktree", "add", "-q", "-b", "wt-branch", wt_dir.to_str().unwrap()],
        "alice",
        2,
    );
    assert!(wt_dir.join(".git").is_file(), "linked worktree must use .git pointer file");
    assert_eq!(has_git_root(&wt_dir).as_deref(), Some(wt_dir.as_path()));

    let budget = GitBudget::new(Duration::from_millis(1500), Duration::from_millis(3000));
    let before = file_churn_and_latest(&wt_dir, "src/low.rs", &budget).expect("before");
    let before_hash = before.latest.hash.clone();

    fs::write(wt_dir.join("src/low.rs"), "pub fn low() -> i32 {\n    2\n}\n").unwrap();
    run_git_at(&wt_dir, &["commit", "-q", "-am", "bump low in worktree"], "bob", 1);

    // Must NOT serve stale cached commit from before the new worktree commit!
    let after = file_churn_and_latest(&wt_dir, "src/low.rs", &budget).expect("after");
    assert_ne!(
        after.latest.hash, before_hash,
        "linked worktree GIT_CACHE returned stale HEAD commit after new commit"
    );
    assert_eq!(after.latest.subject, "bump low in worktree");
    assert_eq!(after.file_churn_30d, 1);

    let _ = fs::remove_dir_all(&wt_dir);
    let _ = fs::remove_dir_all(&main_repo);
}

#[test]
fn is_file_dirty_detects_clean_unstaged_staged_and_non_git() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_git_meta_cache();
    let repo = setup_repo_with_history();
    let budget = GitBudget::new(Duration::from_millis(1500), Duration::from_millis(3000));
    assert!(!aice_ast_engine::git_meta::is_file_dirty(&repo, "src/low.rs", &budget));
    fs::write(repo.join("src/low.rs"), "pub fn low() -> i32 {\n    99\n}\n").unwrap();
    clear_git_meta_cache();
    assert!(aice_ast_engine::git_meta::is_file_dirty(&repo, "src/low.rs", &budget));
    run_git_at(&repo, &["add", "src/low.rs"], "alice", 1);
    clear_git_meta_cache();
    assert!(aice_ast_engine::git_meta::is_file_dirty(&repo, "src/low.rs", &budget));
    let _ = fs::remove_dir_all(&repo);
    let nongit = temp_dir("dirty_nongit");
    fs::write(nongit.join("a.rs"), "fn a() {}\n").unwrap();
    assert!(!aice_ast_engine::git_meta::is_file_dirty(&nongit, "a.rs", &budget));
    let _ = fs::remove_dir_all(&nongit);
}

#[test]
fn b3_nb5_is_file_dirty_literal_pathspec_and_tracks_git_index_without_cache_clear() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_git_meta_cache();
    let repo = setup_repo_with_history();
    let budget = GitBudget::new(Duration::from_millis(1500), Duration::from_millis(3000));

    // B3: literal pathspec — dirty `routes/i/page.ts` must NOT mark clean `routes/[id]/page.ts` dirty.
    fs::create_dir_all(repo.join("routes/[id]")).unwrap();
    fs::create_dir_all(repo.join("routes/i")).unwrap();
    fs::write(repo.join("routes/[id]/page.ts"), "export const x = 1;\n").unwrap();
    fs::write(repo.join("routes/i/page.ts"), "export const y = 1;\n").unwrap();
    run_git_at(&repo, &["add", "-A"], "alice", 1);
    run_git_at(&repo, &["commit", "-q", "-m", "add bracket route"], "alice", 1);
    fs::write(repo.join("routes/i/page.ts"), "export const y = 2;\n").unwrap();
    assert!(aice_ast_engine::git_meta::is_file_dirty(&repo, "routes/i/page.ts", &budget));
    assert!(!aice_ast_engine::git_meta::is_file_dirty(&repo, "routes/[id]/page.ts", &budget));

    // NB5: `.git/index` mutation (`git rm --cached` then `git reset HEAD`) invalidates cache
    // WITHOUT calling `clear_git_meta_cache()`, even when file mtime/size and HEAD are unchanged.
    assert!(!aice_ast_engine::git_meta::is_file_dirty(&repo, "src/low.rs", &budget));
    run_git_at(&repo, &["rm", "--cached", "-q", "src/low.rs"], "alice", 1);
    assert!(
        aice_ast_engine::git_meta::is_file_dirty(&repo, "src/low.rs", &budget),
        "stale GIT_CACHE missed git rm --cached index mutation"
    );
    run_git_at(&repo, &["reset", "-q", "HEAD", "--", "src/low.rs"], "alice", 1);
    assert!(
        !aice_ast_engine::git_meta::is_file_dirty(&repo, "src/low.rs", &budget),
        "stale GIT_CACHE missed git reset HEAD index restoration"
    );
    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn git_meta_source_respects_audit_constraints() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/git_meta.rs");
    let src = fs::read_to_string(&path).expect("read src/git_meta.rs");
    let lines = src.lines().count();
    assert!(lines <= 280, "git_meta.rs is {lines} lines (> 280)");
    assert!(src.contains("Command::new(\"git\")"), "must invoke literal git");
    assert!(src.contains("\"--no-pager\""), "must pass --no-pager");
    for forbidden in ["\"sh\"", "\"bash\"", "\"cmd\"", "println!", "print!"] {
        assert!(!src.contains(forbidden), "forbidden token {forbidden} in git_meta.rs");
    }
}
