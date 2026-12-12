#!/usr/bin/env python3
"""Independent quality-hardened verification oracle for HO19 (Python cachemesh)."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 14
MIN_NEW_TESTS = 4
HIDDEN_TESTS_EXPECTED = 7

BASELINE_TEST_NAMES = {
    "test_ring_preference_list_is_deterministic_and_distinct",
    "test_ring_skips_unhealthy_nodes_unless_requested",
    "test_ring_node_removal_updates_membership",
    "test_lease_acquire_conflict_and_monotonic_tokens",
    "test_lease_renew_and_release_lifecycle",
    "test_shard_put_get_and_lru_eviction_order",
    "test_shard_ttl_expiry_hides_entry_after_deadline",
    "test_journal_jsonl_round_trip_and_corruption_detection",
    "test_journal_basic_replay_populates_empty_shards",
    "test_mesh_put_get_and_delete_round_trip",
    "test_mesh_tolerates_single_unhealthy_shard_within_quorum",
    "test_mesh_raises_quorum_not_met_when_too_many_shards_down",
    "test_mesh_active_lease_blocks_write_without_token",
    "test_mesh_stats_and_metrics_snapshot",
}

HIDDEN_CONTRACT_TEST = r'''
from __future__ import annotations

import unittest

from src.cachemesh import (
    CacheEntry,
    CacheMesh,
    ClusterConfig,
    ShardCapacityError,
    ShardStore,
    StaleFencingTokenError,
    WriteBehindJournal,
)


class FakeClock:
    def __init__(self, start: float = 100.0) -> None:
        self.now = start

    def __call__(self) -> float:
        return self.now

    def advance(self, delta: float) -> float:
        self.now += delta
        return self.now


class HiddenCacheMeshContractTests(unittest.TestCase):
    def _make_mesh(
        self,
        clock: FakeClock,
        *,
        shard_max_bytes: int = 512,
    ) -> CacheMesh:
        cfg = ClusterConfig(
            replication_factor=3,
            read_quorum=2,
            write_quorum=2,
            shard_max_bytes=shard_max_bytes,
            virtual_nodes=16,
            lease_ttl=10.0,
        )
        return CacheMesh(
            config=cfg,
            shard_ids=["s1", "s2", "s3", "s4"],
            clock=clock,
        )

    def test_hidden_stale_fencing_token_after_expiry_and_release_rejected(self) -> None:
        clock = FakeClock(10.0)
        mesh = self._make_mesh(clock)

        lease_a = mesh.acquire_lease("acct:42", "worker-a", ttl=10.0)
        self.assertEqual(lease_a.fencing_token, 1)

        # Lease A expires; worker B acquires higher token, writes, then releases lease.
        clock.advance(10.0)
        lease_b = mesh.acquire_lease("acct:42", "worker-b", ttl=10.0)
        self.assertGreater(lease_b.fencing_token, lease_a.fencing_token)
        wr_b = mesh.put("acct:42", "from-b", fencing_token=lease_b.fencing_token)
        self.assertEqual(wr_b.version, 1)
        self.assertTrue(mesh.release_lease("acct:42", "worker-b"))
        self.assertIsNone(mesh.leases.get_lease("acct:42"))

        journal_len_before = len(mesh.journal)

        # Stale worker A wakes up after lease release: must be rejected on put and delete.
        with self.assertRaises(StaleFencingTokenError):
            mesh.put("acct:42", "stale-a", fencing_token=lease_a.fencing_token)
        with self.assertRaises(StaleFencingTokenError):
            mesh.delete("acct:42", fencing_token=lease_a.fencing_token)
        # Unfenced write (None) or non-positive token on a fenced key must also fail.
        with self.assertRaises(StaleFencingTokenError):
            mesh.put("acct:42", "unfenced")
        with self.assertRaises(StaleFencingTokenError):
            mesh.put("acct:42", "zero-token", fencing_token=0)

        self.assertEqual(len(mesh.journal), journal_len_before)
        self.assertEqual(mesh.get("acct:42").value, "from-b")
        self.assertEqual(mesh.audit.count("stale_token_rejected"), 4)

        # Direct shard-level rank protection must refuse older (fencing_token, version).
        target_sid = mesh.ring.get_preference_list("acct:42", 1)[0]
        stale_entry = CacheEntry(
            key="acct:42",
            value="regressed",
            version=99,
            fencing_token=lease_a.fencing_token,
            created_at=clock(),
            updated_at=clock(),
            expires_at=None,
            size_bytes=9,
        )
        self.assertFalse(mesh.shards[target_sid].put_entry(stale_entry))
        self.assertEqual(mesh.shards[target_sid].get("acct:42").value, "from-b")  # type: ignore[union-attr]

        # Even if lease table is fresh (e.g. coordinator restart), shard high-water token blocks stale writes.
        fresh_clock = FakeClock(50.0)
        restarted = self._make_mesh(fresh_clock)
        prefs = restarted.ring.get_preference_list("persisted:k", 3)
        seeded = CacheEntry(
            key="persisted:k",
            value="seeded",
            version=4,
            fencing_token=7,
            created_at=50.0,
            updated_at=50.0,
            expires_at=None,
            size_bytes=6,
        )
        for sid in prefs:
            self.assertTrue(restarted.shards[sid].put_entry(seeded))
        with self.assertRaises(StaleFencingTokenError):
            restarted.put("persisted:k", "stale", fencing_token=6)
        ok_wr = restarted.put("persisted:k", "updated", fencing_token=7)
        self.assertEqual(ok_wr.version, 5)

    def test_hidden_quorum_read_repair_live_and_tombstone_convergence(self) -> None:
        clock = FakeClock(100.0)
        mesh = self._make_mesh(clock)

        prefs = mesh.ring.get_preference_list("doc:9", 3)
        self.assertEqual(len(prefs), 3)
        lag_live = prefs[0]
        lag_tomb = prefs[1]

        mesh.put("doc:9", "v1")
        mesh.set_shard_health(lag_live, False)
        wr2 = mesh.put("doc:9", "v2")
        self.assertEqual(wr2.version, 2)
        mesh.set_shard_health(lag_live, True)

        # Primary shard (lag_live) holds stale v1 while others hold v2.
        self.assertEqual(mesh.shards[lag_live].get_raw("doc:9").version, 1)  # type: ignore[union-attr]
        rd = mesh.get("doc:9")
        self.assertTrue(rd.found)
        self.assertEqual(rd.value, "v2")
        self.assertEqual(rd.version, 2)
        self.assertEqual(rd.repaired_shards, [lag_live])
        self.assertEqual(mesh.shards[lag_live].get_raw("doc:9").value, "v2")  # type: ignore[union-attr]
        self.assertEqual(mesh.audit.count("read_repair"), 1)

        # Second read requires zero repairs.
        rd_clean = mesh.get("doc:9")
        self.assertEqual(rd_clean.repaired_shards, [])

        # Tombstone read-repair: take lag_tomb offline, delete doc:9, bring lag_tomb back.
        mesh.set_shard_health(lag_tomb, False)
        dr = mesh.delete("doc:9")
        self.assertEqual(dr.version, 3)
        mesh.set_shard_health(lag_tomb, True)
        self.assertFalse(mesh.shards[lag_tomb].get_raw("doc:9").tombstone)  # type: ignore[union-attr]

        rd_del = mesh.get("doc:9")
        self.assertFalse(rd_del.found)
        self.assertIsNone(rd_del.value)
        self.assertEqual(rd_del.version, 3)
        self.assertEqual(rd_del.repaired_shards, [lag_tomb])
        repaired_raw = mesh.shards[lag_tomb].get_raw("doc:9")
        self.assertIsNotNone(repaired_raw)
        self.assertTrue(repaired_raw.tombstone)  # type: ignore[union-attr]
        self.assertEqual(repaired_raw.version, 3)  # type: ignore[union-attr]
        self.assertEqual(mesh.audit.count("read_repair"), 2)

        # Subsequent read is fully converged.
        self.assertEqual(mesh.get("doc:9").repaired_shards, [])

    def test_hidden_tombstone_journal_compaction_and_idempotent_replay(self) -> None:
        clock = FakeClock(200.0)
        src_mesh = self._make_mesh(clock)

        l_del = src_mesh.acquire_lease("k_del", "w1")
        src_mesh.put("k_del", "v1", fencing_token=l_del.fencing_token)
        src_mesh.put("k_del", "v2", fencing_token=l_del.fencing_token)
        src_mesh.delete("k_del", fencing_token=l_del.fencing_token)

        src_mesh.put("k_live", "a")
        src_mesh.put("k_live", "b")
        src_mesh.put("k_exp", "ephemeral", ttl=5.0)

        compacted = src_mesh.compact_journal()
        by_key = {rec.key: rec for rec in compacted}
        self.assertEqual(set(by_key.keys()), {"k_del", "k_live", "k_exp"})
        self.assertEqual(by_key["k_del"].op, "DELETE")
        self.assertEqual(by_key["k_del"].version, 3)
        self.assertEqual(by_key["k_live"].value, "b")
        self.assertEqual([r.seq for r in compacted], sorted(r.seq for r in compacted))

        # Round-trip compacted journal through JSONL into a lagging target cluster.
        serialized = src_mesh.journal.to_jsonl()
        dst_clock = FakeClock(205.0)  # Exact expiry boundary for k_exp (200.0 + 5.0).
        dst_mesh = self._make_mesh(dst_clock)
        reloaded = WriteBehindJournal.from_jsonl(serialized, clock=dst_clock)

        # Seed lagging zombie data for k_del and newer data for k_live on target shards.
        for sid in dst_mesh.ring.get_preference_list("k_del", 3):
            dst_mesh.shards[sid].put_entry(
                CacheEntry("k_del", "zombie", 1, 0, 190.0, 190.0, None, 6)
            )
        for sid in dst_mesh.ring.get_preference_list("k_live", 3):
            dst_mesh.shards[sid].put_entry(
                CacheEntry("k_live", "newer", 9, 5, 204.0, 204.0, None, 5)
            )

        summary1 = dst_mesh.replay_journal(reloaded, now=205.0)
        self.assertEqual(summary1.records_processed, 3)
        self.assertEqual(summary1.applied, 1)
        self.assertEqual(summary1.tombstones_applied, 1)
        self.assertEqual(summary1.skipped_stale, 1)
        self.assertEqual(summary1.skipped_expired, 1)

        # k_del MUST be a tombstone (not resurrected), k_live MUST keep "newer", k_exp absent.
        self.assertFalse(dst_mesh.get("k_del").found)
        self.assertEqual(dst_mesh.get("k_live").value, "newer")
        self.assertFalse(dst_mesh.get("k_exp").found)
        self.assertGreaterEqual(dst_mesh.leases.high_water_token("k_del"), l_del.fencing_token)

        # Replaying the exact same journal again must be a pure idempotent no-op.
        summary2 = dst_mesh.replay_journal(reloaded, now=205.0)
        self.assertEqual(summary2.records_processed, 3)
        self.assertEqual(summary2.applied, 0)
        self.assertEqual(summary2.tombstones_applied, 0)
        self.assertEqual(summary2.skipped_stale, 2)
        self.assertEqual(summary2.skipped_expired, 1)

    def test_hidden_bounded_shard_eviction_pin_protection_and_atomic_capacity(self) -> None:
        clock = FakeClock(10.0)
        shard = ShardStore("s1", max_bytes=30, clock=clock)

        self.assertTrue(shard.put_entry(CacheEntry("p1", "x" * 12, 1, 0, 10.0, 10.0, None, 12, pinned=True)))
        self.assertTrue(shard.put_entry(CacheEntry("p2", "y" * 12, 1, 0, 10.0, 10.0, None, 12, pinned=True)))
        self.assertTrue(shard.put_entry(CacheEntry("u1", "z" * 5, 1, 0, 10.0, 10.0, None, 5, pinned=False)))
        self.assertTrue(shard.put_entry(CacheEntry("tomb", None, 2, 1, 10.0, 10.0, None, 0, tombstone=True)))
        self.assertEqual(shard.used_bytes, 29)

        # Inserting 6-byte unpinned key evicts u1, keeps pinned p1/p2 and tombstone.
        self.assertTrue(shard.put_entry(CacheEntry("u2", "w" * 6, 1, 0, 10.0, 10.0, None, 6)))
        self.assertIsNone(shard.get("u1"))
        self.assertIsNotNone(shard.get("p1"))
        self.assertIsNotNone(shard.get("p2"))
        self.assertIsNotNone(shard.get("u2"))
        self.assertIsNotNone(shard.get_raw("tomb"))
        self.assertEqual(shard.used_bytes, 30)

        # Requesting 8 bytes when 24 bytes are pinned must fail atomically without evicting u2.
        with self.assertRaises(ShardCapacityError):
            shard.put_entry(CacheEntry("u3", "q" * 8, 1, 0, 10.0, 10.0, None, 8))
        self.assertIsNotNone(shard.get("u2"))
        self.assertIsNotNone(shard.get("p1"))
        self.assertIsNotNone(shard.get("p2"))
        self.assertEqual(shard.used_bytes, 30)

        # Oversized single entry (> max_bytes) must also fail atomically without wiping entries.
        with self.assertRaises(ShardCapacityError):
            shard.put_entry(CacheEntry("huge", "h" * 40, 1, 0, 10.0, 10.0, None, 40))
        self.assertIsNotNone(shard.get("u2"))
        self.assertEqual(shard.used_bytes, 30)

        # Coordinator capacity behavior: 1 full shard out of 3 still meets W=2; all full raises ShardCapacityError.
        mesh = self._make_mesh(clock, shard_max_bytes=20)
        prefs = mesh.ring.get_preference_list("cap:k", 3)
        mesh.shards[prefs[0]].put_entry(
            CacheEntry("blocker", "b" * 18, 1, 0, 10.0, 10.0, None, 18, pinned=True)
        )
        wr = mesh.put("cap:k", "12345")
        self.assertEqual(len(wr.acked_shards), 2)
        self.assertEqual(wr.failed_shards, [prefs[0]])

        jlen = len(mesh.journal)
        with self.assertRaises(ShardCapacityError):
            mesh.put("too:big", "x" * 25)
        self.assertEqual(len(mesh.journal), jlen)

    def test_hidden_boundary_ttl_and_expired_pinned_eviction(self) -> None:
        clock = FakeClock(100.0)
        shard = ShardStore("s1", max_bytes=25, clock=clock)
        pinned_exp = CacheEntry("pin_ttl", "a" * 20, 1, 0, 100.0, 100.0, 110.0, 20, pinned=True)
        self.assertTrue(shard.put_entry(pinned_exp))

        # Just before deadline: still live and blocks capacity.
        clock.now = 109.999
        self.assertFalse(pinned_exp.is_expired(clock()))
        self.assertIsNotNone(shard.get("pin_ttl"))
        with self.assertRaises(ShardCapacityError):
            shard.put_entry(CacheEntry("other", "b" * 10, 1, 0, clock(), clock(), None, 10))

        # Exact boundary now == expires_at: MUST be expired and purged before checking capacity.
        clock.now = 110.0
        self.assertTrue(pinned_exp.is_expired(110.0))
        self.assertTrue(shard.put_entry(CacheEntry("other", "b" * 10, 1, 0, 110.0, 110.0, None, 10)))
        self.assertIsNone(shard.get("pin_ttl"))
        self.assertEqual(shard.used_bytes, 10)

        # Tombstones never expire even if expires_at is in the past.
        tomb = CacheEntry("t1", None, 1, 0, 50.0, 50.0, 60.0, 0, tombstone=True)
        self.assertFalse(tomb.is_expired(500.0))

        # Coordinator read on expired live key returns missing and performs no revival repair.
        mesh = self._make_mesh(clock)
        mesh.put("short", "val", ttl=5.0)
        clock.advance(5.0)
        rd = mesh.get("short")
        self.assertFalse(rd.found)
        self.assertEqual(rd.repaired_shards, [])

    def test_hidden_consistency_report_is_readonly_and_accurate(self) -> None:
        clock = FakeClock(10.0)
        mesh = self._make_mesh(clock)

        mesh.put("k_conv", "pinned-ok", pinned=True)

        p_live = mesh.ring.get_preference_list("k_div_live", 3)
        mesh.put("k_div_live", "v1")
        mesh.set_shard_health(p_live[2], False)
        mesh.put("k_div_live", "v2")
        mesh.set_shard_health(p_live[2], True)

        p_tomb = mesh.ring.get_preference_list("k_div_tomb", 3)
        mesh.put("k_div_tomb", "old")
        mesh.set_shard_health(p_tomb[0], False)
        mesh.delete("k_div_tomb")
        mesh.set_shard_health(p_tomb[0], True)

        mesh.put("k_exp", "temp", ttl=5.0)
        lease = mesh.acquire_lease("k_conv", "w1")
        with self.assertRaises(StaleFencingTokenError):
            mesh.put("k_conv", "bad", fencing_token=lease.fencing_token - 1)

        # Expire k_exp at exact boundary.
        clock.advance(5.0)

        rep1 = mesh.consistency_report()
        self.assertEqual(rep1.total_keys, 3)
        self.assertEqual(rep1.converged_keys, 1)
        self.assertEqual(rep1.tombstone_keys, 1)
        self.assertEqual(rep1.pinned_keys, 1)
        self.assertEqual(rep1.stale_rejections, 1)
        self.assertEqual(
            rep1.divergent_keys,
            {"k_div_live": [p_live[2]], "k_div_tomb": [p_tomb[0]]},
        )

        # Must be strictly read-only: calling a second time returns identical divergence.
        rep2 = mesh.consistency_report()
        self.assertEqual(rep2.divergent_keys, rep1.divergent_keys)
        self.assertEqual(mesh.shards[p_live[2]].get_raw("k_div_live").value, "v1")  # type: ignore[union-attr]

    def test_hidden_reconcile_cluster_converges_live_and_tombstones(self) -> None:
        clock = FakeClock(50.0)
        mesh = self._make_mesh(clock)

        mesh.put("k_conv", "steady")

        p_live = mesh.ring.get_preference_list("k_live", 3)
        mesh.put("k_live", "v1")
        mesh.set_shard_health(p_live[1], False)
        mesh.put("k_live", "v2")
        mesh.set_shard_health(p_live[1], True)

        p_del = mesh.ring.get_preference_list("k_del", 3)
        mesh.put("k_del", "alive")
        mesh.set_shard_health(p_del[2], False)
        mesh.delete("k_del")
        mesh.set_shard_health(p_del[2], True)

        mesh.put("k_expired", "gone", ttl=4.0)
        clock.advance(4.0)

        repaired = mesh.reconcile_cluster()
        self.assertEqual(
            repaired,
            {"k_del": [p_del[2]], "k_live": [p_live[1]]},
        )
        self.assertEqual(mesh.audit.count("reconcile"), 2)

        post_report = mesh.consistency_report()
        self.assertEqual(post_report.divergent_keys, {})
        self.assertEqual(post_report.total_keys, 3)
        self.assertEqual(post_report.converged_keys, 3)
        self.assertEqual(post_report.tombstone_keys, 1)

        # Reconcile is idempotent and reads now need zero read-repairs.
        self.assertEqual(mesh.reconcile_cluster(), {})
        rd_live = mesh.get("k_live")
        self.assertTrue(rd_live.found)
        self.assertEqual(rd_live.value, "v2")
        self.assertEqual(rd_live.repaired_shards, [])
        rd_del = mesh.get("k_del")
        self.assertFalse(rd_del.found)
        self.assertEqual(rd_del.repaired_shards, [])
'''


def _parse_unittest_results(stderr: str) -> tuple[set[str], int, int, int]:
    """Return (passed_test_names, total_ran, passed_count, skipped_count)."""
    passed_names: set[str] = set()
    skipped = 0
    for line in stderr.splitlines():
        m = re.match(
            r"^([A-Za-z0-9_]+)\s+\([^)]+\)\s+\.\.\.\s+(ok|FAIL|ERROR|skipped)",
            line.strip(),
        )
        if m:
            name, status = m.group(1), m.group(2)
            if status == "ok":
                passed_names.add(name)
            elif status == "skipped":
                skipped += 1
    ran_m = re.search(r"Ran\s+(\d+)\s+test", stderr)
    total = int(ran_m.group(1)) if ran_m else len(passed_names)
    return passed_names, total, len(passed_names), skipped


def _run_ruff(sandbox: Path) -> tuple[bool, int, list[str]]:
    if not shutil.which("ruff"):
        return False, 1, ["ruff binary not found on PATH"]
    proc = subprocess.run(
        ["ruff", "check", "--output-format", "json", "src", "tests"],
        cwd=sandbox,
        capture_output=True,
        text=True,
        timeout=30,
    )
    issues = json.loads(proc.stdout) if proc.stdout.strip().startswith("[") else []
    errs = [
        f"ruff:{i.get('code')} {i.get('filename')}:{i.get('location', {}).get('row')}: "
        f"{i.get('message')}"
        for i in issues[:5]
    ]
    return proc.returncode == 0 and len(issues) == 0, len(issues), errs


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    with tempfile.TemporaryDirectory(prefix="oracle_ho19_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(
            workspace,
            sandbox,
            ignore=shutil.ignore_patterns(".git", ".agents", "__pycache__", ".pytest_cache"),
        )

        # 1. Visible repository test suite
        vis_proc = subprocess.run(
            ["python3", "-m", "unittest", "discover", "-s", "tests", "-v"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
        )
        vis_passed_names, vis_total, vis_passed, vis_skipped = _parse_unittest_results(
            vis_proc.stderr
        )
        missing_baseline = sorted(BASELINE_TEST_NAMES - vis_passed_names)
        vis_ok = (
            vis_proc.returncode == 0
            and vis_skipped == 0
            and len(missing_baseline) == 0
            and vis_passed >= BASELINE_VISIBLE_TESTS
        )
        if not vis_ok:
            if missing_baseline:
                errors.append(
                    f"Missing or failing baseline tests: {', '.join(missing_baseline[:6])}"
                )
            if vis_skipped > 0:
                errors.append(f"Skipped tests are not allowed (found {vis_skipped})")
            if vis_proc.returncode != 0:
                snippet = (vis_proc.stderr or vis_proc.stdout).strip()[:300]
                errors.append(f"Visible unittest failed: {snippet}")

        new_tests_added = max(0, vis_passed - BASELINE_VISIBLE_TESTS)
        if new_tests_added < MIN_NEW_TESTS:
            errors.append(
                f"Expected >= {MIN_NEW_TESTS} newly added passing tests, found {new_tests_added}"
            )

        # 2. Hidden anti-tamper contract test suite inside isolated sandbox
        hidden_path = sandbox / "tests" / "_oracle_hidden_contract.py"
        hidden_path.write_text(HIDDEN_CONTRACT_TEST, encoding="utf-8")
        try:
            hid_proc = subprocess.run(
                ["python3", "-m", "unittest", "tests._oracle_hidden_contract", "-v"],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=60,
            )
            _, hid_ran, hid_passed, hid_skipped = _parse_unittest_results(hid_proc.stderr)
            hid_total = max(HIDDEN_TESTS_EXPECTED, hid_ran)
            hid_ok = (
                hid_proc.returncode == 0
                and hid_skipped == 0
                and hid_passed >= HIDDEN_TESTS_EXPECTED
            )
            if not hid_ok:
                snippet = (hid_proc.stderr or hid_proc.stdout).strip()[-350:]
                errors.append(
                    f"Hidden contract tests failed ({hid_passed}/{hid_total}): {snippet}"
                )
        finally:
            hidden_path.unlink(missing_ok=True)

        # 3. Zero-warning ruff check on agent workspace (without hidden test file)
        lint_ok, lint_warnings, lint_errs = _run_ruff(sandbox)
        if not lint_ok:
            errors.extend(lint_errs or [f"ruff reported {lint_warnings} warning(s)"])

    passed = vis_ok and hid_ok and lint_ok and new_tests_added >= MIN_NEW_TESTS
    compiler_ok = (vis_total > 0) or (hid_ran > 0)
    return {
        "oracle_passed": passed,
        "compiler_ok": compiler_ok,
        "tests_passed": vis_passed + hid_passed,
        "tests_total": vis_total + hid_total,
        "visible_tests_passed": vis_passed,
        "visible_tests_total": vis_total,
        "hidden_tests_passed": hid_passed,
        "hidden_tests_total": hid_total,
        "new_tests_added": new_tests_added,
        "lint_ok": lint_ok,
        "lint_warnings": lint_warnings,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
