use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock, TryLockError};
use std::time::Instant;

use crate::problems::{
    CentralTelemetryCache, CentralTelemetrySnapshot, bulk_solve_problems_before_version,
    bulk_solve_problems_before_version_scoped, compute_snapshot_key, create_manual_problem,
    load_central_problems_snapshot, load_central_problems_snapshot_core, patch_problem_state,
};
use crate::problems_cache::{DEFAULT_TRANSCRIPT_RESCAN_TTL, SnapshotKey};
use crate::problems_filter_ext::BulkSolveResult;
use crate::problems_scope::BulkSolveScope;
use crate::problems_transcripts::BACKFILL_CHUNK_SIZE;
use crate::problems_types::{ManualProblemInput, ProblemStatePatch, ProblemSummary};

/// Low-contention shared cache for HTTP/concurrent callers (e.g. `aice-monitor`).
/// Fast reads validate `SnapshotKey` + TTL under a shared `RwLock::read` without
/// blocking on the rebuild `Mutex`; stale-while-revalidate avoids stalling readers
/// during incremental refreshes.
#[derive(Debug, Default)]
pub struct SharedTelemetryCache {
    latest: RwLock<Option<(SnapshotKey, Instant, CentralTelemetrySnapshot)>>,
    builder: Mutex<CentralTelemetryCache>,
}

impl SharedTelemetryCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(
        &self,
        telemetry_path_or_dir: Option<&Path>,
        transcripts_dir: Option<&Path>,
    ) -> Result<CentralTelemetrySnapshot, String> {
        let (key, explicit_tr) = compute_snapshot_key(telemetry_path_or_dir, transcripts_dir, true);
        if let Ok(guard) = self.latest.read()
            && let Some((ref old_key, at, ref snap)) = *guard
            && *old_key == key
            && (explicit_tr || at.elapsed() < DEFAULT_TRANSCRIPT_RESCAN_TTL)
        {
            return Ok(snap.clone());
        }
        let mut cache = self
            .builder
            .lock()
            .map_err(|_| "telemetry cache lock poisoned".to_string())?;
        let snap = load_central_problems_snapshot(&mut cache, telemetry_path_or_dir, transcripts_dir);
        if let Ok(mut w) = self.latest.write() {
            *w = Some((key, Instant::now(), snap.clone()));
        }
        Ok(snap)
    }

    /// Returns a fresh cached snapshot under `RwLock::read`, or if a rebuild is already
    /// running on another thread, serves the latest cached snapshot immediately instead of
    /// stalling concurrent readers on the global mutex.
    pub fn snapshot_prefer_cached(
        &self,
        telemetry_path_or_dir: Option<&Path>,
        transcripts_dir: Option<&Path>,
    ) -> Result<CentralTelemetrySnapshot, String> {
        let (key, explicit_tr) = compute_snapshot_key(telemetry_path_or_dir, transcripts_dir, true);
        let fallback = {
            let guard = self
                .latest
                .read()
                .map_err(|_| "telemetry snapshot read lock poisoned".to_string())?;
            if let Some((ref old_key, at, ref snap)) = *guard {
                if *old_key == key && (explicit_tr || at.elapsed() < DEFAULT_TRANSCRIPT_RESCAN_TTL) {
                    return Ok(snap.clone());
                }
                Some(snap.clone())
            } else {
                None
            }
        };
        let mut cache = match self.builder.try_lock() {
            Ok(g) => g,
            Err(TryLockError::WouldBlock) => {
                if let Some(stale) = fallback {
                    return Ok(stale);
                }
                self.builder
                    .lock()
                    .map_err(|_| "telemetry cache lock poisoned".to_string())?
            }
            Err(TryLockError::Poisoned(_)) => return Err("telemetry cache lock poisoned".to_string()),
        };
        let snap = load_central_problems_snapshot(&mut cache, telemetry_path_or_dir, transcripts_dir);
        if let Ok(mut w) = self.latest.write() {
            *w = Some((key, Instant::now(), snap.clone()));
        }
        Ok(snap)
    }

    fn invalidate_latest(&self) {
        if let Ok(mut w) = self.latest.write() {
            *w = None;
        }
    }

    pub fn patch_problem_state(
        &self,
        telemetry_path_or_dir: Option<&Path>,
        transcripts_dir: Option<&Path>,
        id_or_fp: &str,
        patch: &ProblemStatePatch,
    ) -> Result<ProblemSummary, String> {
        let mut cache = self
            .builder
            .lock()
            .map_err(|_| "telemetry cache lock poisoned".to_string())?;
        let res = patch_problem_state(&mut cache, telemetry_path_or_dir, transcripts_dir, id_or_fp, patch);
        self.invalidate_latest();
        res
    }

    pub fn create_manual_problem(
        &self,
        telemetry_path_or_dir: Option<&Path>,
        transcripts_dir: Option<&Path>,
        input: &ManualProblemInput,
    ) -> Result<ProblemSummary, String> {
        let mut cache = self
            .builder
            .lock()
            .map_err(|_| "telemetry cache lock poisoned".to_string())?;
        let res = create_manual_problem(&mut cache, telemetry_path_or_dir, transcripts_dir, input);
        self.invalidate_latest();
        res
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bulk_solve_problems_before_version(
        &self,
        telemetry_path_or_dir: Option<&Path>,
        transcripts_dir: Option<&Path>,
        target_version: &str,
        hide_ephemeral: bool,
        before_ts_ms: Option<u64>,
        resolution_note: Option<&str>,
    ) -> Result<BulkSolveResult, String> {
        let mut cache = self
            .builder
            .lock()
            .map_err(|_| "telemetry cache lock poisoned".to_string())?;
        let res = bulk_solve_problems_before_version(
            &mut cache,
            telemetry_path_or_dir,
            transcripts_dir,
            target_version,
            hide_ephemeral,
            before_ts_ms,
            resolution_note,
        );
        self.invalidate_latest();
        res
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bulk_solve_problems_before_version_scoped(
        &self,
        telemetry_path_or_dir: Option<&Path>,
        transcripts_dir: Option<&Path>,
        target_version: &str,
        scope: &BulkSolveScope,
        before_ts_ms: Option<u64>,
        resolution_note: Option<&str>,
    ) -> Result<BulkSolveResult, String> {
        let mut cache = self
            .builder
            .lock()
            .map_err(|_| "telemetry cache lock poisoned".to_string())?;
        let res = bulk_solve_problems_before_version_scoped(
            &mut cache,
            telemetry_path_or_dir,
            transcripts_dir,
            target_version,
            scope,
            before_ts_ms,
            resolution_note,
        );
        self.invalidate_latest();
        res
    }

    /// Runs a single bounded transcript-index backfill chunk (`chunk_budget` uncached misses),
    /// saves `transcript_index.v1.jsonl` atomically, publishes the updated snapshot, and returns
    /// the remaining uncached real transcript count (`0` when 100% complete).
    pub fn run_transcript_backfill_step(
        &self,
        telemetry_path_or_dir: Option<&Path>,
        transcripts_dir: Option<&Path>,
        chunk_budget: usize,
    ) -> Result<usize, String> {
        let budget = chunk_budget.max(1);
        let (key, _) = compute_snapshot_key(telemetry_path_or_dir, transcripts_dir, true);
        let mut cache = self
            .builder
            .lock()
            .map_err(|_| "telemetry cache lock poisoned".to_string())?;
        let snap = load_central_problems_snapshot_core(
            &mut cache,
            telemetry_path_or_dir,
            transcripts_dir,
            true,
            Some(budget),
        );
        let pending = snap.history_coverage.transcripts_pending;
        if let Ok(mut w) = self.latest.write() {
            *w = Some((key, Instant::now(), snap));
        }
        Ok(pending)
    }

    /// Runs finite one-shot background backfill chunks until all real transcripts are indexed
    /// (`pending == 0`) or `shutdown` is requested, then exits cleanly to `0.000%` idle CPU.
    pub fn run_background_transcript_backfill(
        &self,
        telemetry_path_or_dir: Option<&Path>,
        transcripts_dir: Option<&Path>,
        shutdown: &AtomicBool,
    ) -> Result<usize, String> {
        let (init_key, _) = compute_snapshot_key(telemetry_path_or_dir, transcripts_dir, true);
        if let Ok(guard) = self.latest.read()
            && let Some((ref old_key, _, ref snap)) = *guard
            && *old_key == init_key
            && snap.history_coverage.transcripts_pending == 0
        {
            return Ok(0);
        }
        let mut prev_pending = usize::MAX;
        loop {
            if shutdown.load(Ordering::Acquire) {
                let current = self
                    .latest
                    .read()
                    .ok()
                    .and_then(|g| g.as_ref().map(|(_, _, s)| s.history_coverage.transcripts_pending))
                    .unwrap_or(0);
                return Ok(current);
            }
            let pending = self.run_transcript_backfill_step(
                telemetry_path_or_dir,
                transcripts_dir,
                BACKFILL_CHUNK_SIZE,
            )?;
            if pending == 0 || pending >= prev_pending {
                return Ok(pending);
            }
            prev_pending = pending;
        }
    }
}

/// Finite one-shot detached transcript backfill runner for `aice-monitor`:
/// indexes remaining uncached real sessions into `transcript_index.v1.jsonl` in bounded chunks
/// and returns remaining count (`0` when 100% complete) so the warmup thread exits to `0.000%` idle CPU.
pub fn run_background_transcript_backfill(
    cache: &SharedTelemetryCache,
    telemetry_path_or_dir: Option<&Path>,
    transcripts_dir: Option<&Path>,
    shutdown: &AtomicBool,
) -> Result<usize, String> {
    cache.run_background_transcript_backfill(telemetry_path_or_dir, transcripts_dir, shutdown)
}
