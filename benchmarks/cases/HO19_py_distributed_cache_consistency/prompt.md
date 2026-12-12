# Task: Distributed Cache Consistency Fixes & Anti-Entropy Reconciliation (`cachemesh`)

You are working on `cachemesh`, a multi-shard distributed in-memory cache in Python (`src/cachemesh/`) with consistent hashing, fencing-token leases, bounded LRU/TTL shard storage, a write-behind journal, an audit log, and a quorum coordinator.

The baseline test suite passes for happy-path flows, but production testing uncovered **4 interrelated consistency bugs** and one missing **cluster consistency audit & reconciliation** contract across `src/cachemesh/models.py`, `src/cachemesh/leases.py`, `src/cachemesh/shard.py`, `src/cachemesh/journal.py`, `src/cachemesh/coordinator.py`, `src/cachemesh/metrics.py`, and `src/cachemesh/mesh.py`.

## Requirements

### 1. Strict Monotonic Fencing-Token Enforcement (`leases.py`, `coordinator.py`, `shard.py`)
- `FencingLeaseTable` tracks `_high_water_token[key]` (the highest fencing token ever issued by `acquire()` or recorded via `record_accepted_token()` for `key`; default `0`).
- Releasing or letting a lease expire MUST NOT reset or lower `_high_water_token[key]`.
- `FencingLeaseTable.validate_token(key, fencing_token)`:
  - If `fencing_token is None`: returns `True` only when `high_water_token(key) == 0`; returns `False` once any fencing token has ever been issued or accepted for `key`.
  - If `fencing_token is not None`: returns `True` iff `fencing_token >= 1` and `fencing_token >= high_water_token(key)`.
- `QuorumCoordinator.put()` and `QuorumCoordinator.delete()` MUST validate fencing tokens across BOTH `leases.high_water_token(key)` and the maximum `fencing_token` among all existing entries (including tombstones) on responding healthy replica shards (`required_min = max(leases.high_water_token(key), max_shard_token)`):
  - If `fencing_token is None` and `required_min > 0`, or if `fencing_token is not None` and (`fencing_token < 1` or `fencing_token < required_min`): log an audit event with `event_type="stale_token_rejected"` (recording `key` and `details={"provided": fencing_token, "required_min": required_min}`) and raise `StaleFencingTokenError` **before** mutating any shard or appending to the journal.
  - When a write achieves `write_quorum` with a positive `fencing_token`, call `leases.record_accepted_token(key, fencing_token)`.
  - Compute the next entry `version` as `max_existing_version_on_responding_shards + 1` (considering all raw entries including tombstones).
- `ShardStore.put_entry(entry)` MUST enforce monotonic rank ordering `(entry.fencing_token, entry.version)`:
  - If `entry.key` already exists in the shard (live or tombstone) and `(entry.fencing_token, entry.version) < (existing.fencing_token, existing.version)`, reject the stale write without mutating state and return `False`.
  - At equal rank `(fencing_token, version)`, a tombstone takes precedence over a live entry; otherwise an identical rank is an idempotent no-op returning `True`.

### 2. Bounded Shard Memory Eviction, Pin Protection & Boundary TTLs (`models.py`, `shard.py`, `coordinator.py`)
- Boundary TTL contract in `CacheEntry.is_expired(now)`:
  - Tombstones NEVER expire (`is_expired` always returns `False` when `tombstone=True`).
  - Live entries expire when `expires_at is not None and now >= expires_at` (boundary-equal `now == expires_at` IS expired).
- `ShardStore.evict_expired()` removes all expired live entries (including expired pinned entries) while keeping tombstones untouched, and returns the count removed.
- `ShardStore.put_entry(entry)` and `ShardStore.evict_to_fit(required_bytes, incoming_key=None)`:
  - Tombstones occupy `size_bytes = 0`, are never pinned, never trigger capacity eviction, and are NEVER evicted for memory pressure.
  - A live entry whose `is_expired(now)` is already `True` MUST NOT be inserted as live (return `False` without evicting existing keys).
  - Before evicting any unpinned live entries, purge expired live entries first, then verify capacity atomically: let `pinned_bytes` be the sum of `size_bytes` of all non-tombstone pinned entries currently in the shard (excluding `incoming_key` / `entry.key`). If `required_bytes > max_bytes` or `pinned_bytes + required_bytes > max_bytes`, raise `ShardCapacityError` **without** evicting any existing unpinned or pinned entries.
  - Evict strictly least-recently-used (LRU) unpinned live entries (never pinned entries, never tombstones, never `incoming_key`) until the new entry fits within `max_bytes`.
  - `evict_to_fit()` returns `EvictionStats(evicted_keys, bytes_freed, pinned_skipped)` accurately.
- In `QuorumCoordinator.put()`: if every healthy attempted replica fails with `ShardCapacityError` (0 acked), raise `ShardCapacityError`; if some succeed but `len(acked_shards) < write_quorum`, raise `QuorumNotMetError`; only append to the journal and update lease high-water token when `len(acked_shards) >= write_quorum`.

### 3. Tombstone-Aware Journal Compaction & Idempotent Replay (`journal.py`, `mesh.py`)
- `WriteBehindJournal.compact()` MUST:
  - Keep exactly one winning record per key: the record maximizing `(rec.fencing_token, rec.version, rec.seq)`.
  - Preserve `"DELETE"` tombstone records (never drop tombstones during compaction, so deleted keys cannot be resurrected when replayed onto lagging shards).
  - Order the compacted records by ascending `seq` and replace the internal record list in-place, returning a list copy.
- `WriteBehindJournal.replay(shards, ring, replication_factor, *, now=None, leases=None) -> ReplaySummary` MUST:
  - Process records in ascending `seq` order using `effective_now = now if now is not None else self._clock()`.
  - If `leases is not None` and `rec.fencing_token > 0`, record `leases.record_accepted_token(rec.key, rec.fencing_token)`.
  - Skip `"PUT"` records that are already expired at `effective_now` (`rec.expires_at is not None and effective_now >= rec.expires_at`), incrementing `skipped_expired` without writing them to shards.
  - Apply `"DELETE"` records as tombstones (`tombstone=True, size_bytes=0, expires_at=None, value=None`) and live `"PUT"` records to all healthy shards in the key's preference list via `ShardStore.put_entry(...)`.
  - Be strictly **idempotent**: if every target shard already holds an equal-or-newer entry (matching rank & tombstone status, or strictly higher rank), do not mutate state and count the record as `skipped_stale` instead of `applied`. Increment `tombstones_applied` only when a `"DELETE"` record updates at least one shard.

### 4. Quorum Read-Repair & Tombstone Resolution (`coordinator.py`)
- `QuorumCoordinator.get(key) -> ReadResult`:
  - Query all healthy shards in the key's `replication_factor` preference list via `get_raw(key)`; require at least `read_quorum` responding healthy shards (else raise `QuorumNotMetError`).
  - Select the authoritative winning entry across all responding shards by maximizing `(entry.fencing_token, entry.version, 1 if entry.tombstone else 0)`.
  - If the winning entry is a **tombstone**:
    - Synchronously repair every responding shard whose stored entry is missing or lags behind the winner (`existing is None` or `existing.rank() < winner.rank()` or `(existing.rank() == winner.rank() and not existing.tombstone)`) by applying `winner.clone()`.
    - Log a `"read_repair"` audit event for each repaired shard and include the shard ID in `ReadResult.repaired_shards` (in preference-list order).
    - Return `ReadResult(key=key, found=False, value=None, version=winner.version, fencing_token=winner.fencing_token, repaired_shards=..., responding_shards=...)`.
  - If the winning entry is live and **expired** (`winner.is_expired(now)`):
    - Purge expired entries on responding shards and return `found=False, value=None, version=0, fencing_token=0, repaired_shards=[]` without reviving the value.
  - If the winning entry is live and **not expired**:
    - Touch LRU recency on shards already holding the current winner, and synchronously repair every lagging/missing responding shard by applying `winner.clone()` (if a lagging shard raises `ShardCapacityError`, skip repairing that shard without failing the read).
    - Log a `"read_repair"` audit event for each repaired shard and list them in `ReadResult.repaired_shards` (in preference-list order).
    - Return `ReadResult` with `found=True`, a deep copy of `winner.value`, `winner.version`, `winner.fencing_token`, `repaired_shards`, and `responding_shards`.

### 5. Cluster Consistency Audit & Anti-Entropy Reconciliation (`models.py`, `metrics.py`, `coordinator.py`, `mesh.py`)
- Implement `CacheMesh.consistency_report() -> ConsistencyReport` (strictly read-only; MUST NOT mutate any shard):
  - Inspect all distinct keys present across all healthy shards' raw entries.
  - For each key, examine its healthy preference list (`replication_factor`) and determine the authoritative winning entry `(fencing_token, version, 1 if tombstone else 0)`.
  - Exclude keys whose winning entry is a live entry already expired at `now`.
  - Populate `ConsistencyReport`:
    - `total_keys`: count of remaining distinct keys (live + tombstones).
    - `converged_keys`: count of keys where every healthy shard in the preference list holds the exact same `(fencing_token, version, tombstone)` as the winning entry.
    - `divergent_keys`: `dict[str, list[str]]` mapping each non-converged key to the sorted list of lagging/missing healthy shard IDs in its preference list.
    - `tombstone_keys`: count of keys whose winning entry is a tombstone.
    - `pinned_keys`: count of live non-expired keys whose winning entry has `pinned=True`.
    - `stale_rejections`: total `"stale_token_rejected"` events in `audit`.
    - `read_repairs`: total `"read_repair"` events in `audit`.
- Implement `CacheMesh.reconcile_cluster() -> dict[str, list[str]]`:
  - Anti-entropy sweep across all distinct keys present on healthy shards (in sorted key order).
  - For each key, propagate its winning entry (live non-expired or tombstone) to every lagging/missing healthy shard in its preference list (skipping a shard gracefully if `ShardCapacityError` occurs; purging expired live winners instead of copying them).
  - Log a `"reconcile"` audit event for each shard repaired.
  - Return a dictionary mapping each repaired key to its sorted list of repaired shard IDs (omitting keys with zero repairs).

## Testing & Code Quality Constraints
- Keep all existing baseline unit tests passing without deleting or weakening them.
- Add **at least 4 new unit tests** under `tests/` thoroughly covering:
  1. Stale fencing-token rejection after lease expiry/release and shard-level monotonic rank rejection.
  2. Bounded shard LRU eviction preserving pinned entries, atomic `ShardCapacityError`, and exact boundary TTL (`now == expires_at`).
  3. Tombstone-preserving journal compaction and idempotent replay (no zombie key resurrection).
  4. Quorum read-repair (live & tombstone convergence) and `consistency_report()` / `reconcile_cluster()`.
- Run `python3 -m unittest discover -s tests -v` and confirm all tests pass with zero skips.
- Run `ruff check src tests` and confirm **0 warnings / 0 errors** (line length <= 100, stdlib only).
- Restrict edits to `src/**` and `tests/**`.
