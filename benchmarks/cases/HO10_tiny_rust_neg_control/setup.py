#!/usr/bin/env python3
"""Materialize the self-contained offline Rust ringwin crate inside argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

CARGO_TOML = r"""[package]
name = "ringwin"
version = "0.1.0"
edition = "2021"

[dependencies]
"""

GITIGNORE = """/target/
Cargo.lock
"""

SRC_LIB_RS = r"""use std::collections::VecDeque;

/// Sliding-window rate limiter using millisecond timestamps.
///
/// Permits at most `max_requests` events within the half-open window
/// `(now_ms - window_ms, now_ms]`: an event recorded at `t` expires
/// once `now_ms - t >= window_ms`.
#[derive(Debug, Clone)]
pub struct SlidingWindow {
    window_ms: u64,
    max_requests: usize,
    timestamps: VecDeque<u64>,
}

impl SlidingWindow {
    pub fn new(window_ms: u64, max_requests: usize) -> Self {
        assert!(window_ms > 0, "window_ms must be positive");
        assert!(max_requests > 0, "max_requests must be positive");
        Self {
            window_ms,
            max_requests,
            timestamps: VecDeque::with_capacity(max_requests),
        }
    }

    fn prune(&mut self, now_ms: u64) {
        while let Some(&oldest) = self.timestamps.front() {
            if now_ms.saturating_sub(oldest) > self.window_ms {
                self.timestamps.pop_front();
            } else {
                break;
            }
        }
    }

    pub fn allow(&mut self, now_ms: u64) -> bool {
        self.prune(now_ms);
        if self.timestamps.len() >= self.max_requests {
            return false;
        }
        self.timestamps.push_back(now_ms);
        true
    }

    pub fn remaining(&mut self, now_ms: u64) -> usize {
        self.prune(now_ms);
        self.max_requests.saturating_sub(self.timestamps.len())
    }

    pub fn next_retry_ms(&mut self, now_ms: u64) -> Option<u64> {
        self.prune(now_ms);
        if self.timestamps.len() < self.max_requests {
            return None;
        }
        self.timestamps
            .front()
            .map(|&oldest| oldest.saturating_add(self.window_ms).saturating_sub(now_ms))
    }
}
"""

TESTS_WINDOW_RS = r"""use ringwin::SlidingWindow;

#[test]
fn allows_up_to_limit_within_window() {
    let mut limiter = SlidingWindow::new(1000, 3);
    assert!(limiter.allow(100));
    assert!(limiter.allow(120));
    assert!(limiter.allow(150));
    assert!(!limiter.allow(200));
    assert_eq!(limiter.remaining(200), 0);
    assert_eq!(limiter.next_retry_ms(200), Some(900));
}

#[test]
fn expires_entries_past_window() {
    let mut limiter = SlidingWindow::new(1000, 2);
    assert!(limiter.allow(100));
    assert!(limiter.allow(200));
    assert!(!limiter.allow(500));
    assert_eq!(limiter.remaining(1101), 1);
    assert!(limiter.allow(1101));
    assert_eq!(limiter.remaining(1101), 0);
}

#[test]
fn handles_out_of_order_timestamps() {
    let mut limiter = SlidingWindow::new(500, 2);
    assert!(limiter.allow(1000));
    assert!(limiter.allow(900));
    assert!(!limiter.allow(950));
    assert_eq!(limiter.remaining(950), 0);
}
"""

FILES: dict[str, str] = {
    "Cargo.toml": CARGO_TOML,
    ".gitignore": GITIGNORE,
    "src/lib.rs": SRC_LIB_RS,
    "tests/window_test.rs": TESTS_WINDOW_RS,
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel_path, content in FILES.items():
        target = workspace / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
