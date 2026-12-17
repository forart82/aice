use std::fs;
use std::path::PathBuf;

use crate::tx_fs::remove_temp_file_safe;

/// Rolls back ONLY the staged temporary artifacts and newly created empty parent
/// directories belonging to a single failed file commit.
pub(crate) fn cleanup_failed_file_stage(created_dirs: Vec<PathBuf>, temps: Vec<PathBuf>) {
    for t in temps {
        remove_temp_file_safe(&t);
    }
    for dir in created_dirs.into_iter().rev() {
        let _ = fs::remove_dir(dir);
    }
}
