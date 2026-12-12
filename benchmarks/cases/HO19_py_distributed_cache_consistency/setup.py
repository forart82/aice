#!/usr/bin/env python3
"""Materializes the HO19 baseline repository (cachemesh) in a clean git directory."""
from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

FILES: dict[str, str] = {
    "pyproject.toml": '''[project]
name = "cachemesh"
version = "0.4.0"
description = "Distributed sharded in-memory cache with leases, quorum replication, and journaling"
requires-python = ">=3.11"

[tool.ruff]
target-version = "py312"
line-length = 100

[tool.ruff.lint]
select = ["E", "F", "W", "I", "B", "UP"]
''',
    "README.md": '''# cachemesh

A lightweight, stdlib-only distributed in-memory cache engine supporting:

- Consistent hashing with deterministic virtual nodes (`src/cachemesh/ring.py`)
- Fencing-token lease management (`src/cachemesh/leases.py`)
- Bounded LRU/TTL shard storage with entry pinning (`src/cachemesh/shard.py`)
- Append-only write-behind journal with JSONL export, compaction, and replay (`src/cachemesh/journal.py`)
- Quorum replication coordinator (`src/cachemesh/coordinator.py`)
- Structured audit log and metrics aggregation (`src/cachemesh/metrics.py`)
- High-level cluster facade (`src/cachemesh/mesh.py`)

## Commands

```bash
python3 -m unittest discover -s tests -v
ruff check src tests
```
''',
    "src/__init__.py": '"""Top-level source package for cachemesh."""\n',
    "src/cachemesh/__init__.py": '''"""Public API for cachemesh."""
from __future__ import annotations

from src.cachemesh.coordinator import QuorumCoordinator
from src.cachemesh.journal import WriteBehindJournal
from src.cachemesh.leases import FencingLeaseTable
from src.cachemesh.mesh import CacheMesh
from src.cachemesh.metrics import AuditLog, MetricsSnapshot
from src.cachemesh.models import (
    AuditEvent,
    CacheEntry,
    CacheMeshError,
    ClusterConfig,
    ConsistencyReport,
    EvictionStats,
    JournalCorruptionError,
    JournalRecord,
    LeaseConflictError,
    LeaseNotFoundError,
    LeaseRecord,
    QuorumNotMetError,
    ReadResult,
    ReplaySummary,
    ShardCapacityError,
    StaleFencingTokenError,
    WriteResult,
    estimate_value_bytes,
)
from src.cachemesh.ring import ConsistentHashRing
from src.cachemesh.shard import ShardStore

__all__ = [
    "AuditEvent",
    "AuditLog",
    "CacheEntry",
    "CacheMesh",
    "CacheMeshError",
    "ClusterConfig",
    "ConsistencyReport",
    "ConsistentHashRing",
    "EvictionStats",
    "FencingLeaseTable",
    "JournalCorruptionError",
    "JournalRecord",
    "LeaseConflictError",
    "LeaseNotFoundError",
    "LeaseRecord",
    "MetricsSnapshot",
    "QuorumCoordinator",
    "QuorumNotMetError",
    "ReadResult",
    "ReplaySummary",
    "ShardCapacityError",
    "ShardStore",
    "StaleFencingTokenError",
    "WriteBehindJournal",
    "WriteResult",
    "estimate_value_bytes",
]
''',
    "src/cachemesh/models.py": '''"""Core domain models, configuration, and exceptions for cachemesh."""
from __future__ import annotations

import copy
import json
from dataclasses import dataclass, field
from typing import Any


class CacheMeshError(Exception):
    """Base exception for all cachemesh failures."""


class StaleFencingTokenError(CacheMeshError):
    """Raised when a write or delete carries a stale or missing fencing token."""


class LeaseConflictError(CacheMeshError):
    """Raised when another active owner already holds a lease for a key."""


class LeaseNotFoundError(CacheMeshError):
    """Raised when attempting to renew a missing or expired lease."""


class QuorumNotMetError(CacheMeshError):
    """Raised when fewer than the required quorum of shards respond or succeed."""


class ShardCapacityError(CacheMeshError):
    """Raised when an entry cannot fit within a shard's configured byte budget."""


class JournalCorruptionError(CacheMeshError):
    """Raised when a serialized journal record is malformed or fails validation."""


def estimate_value_bytes(value: Any) -> int:
    """Return a deterministic positive byte-size estimate for a cache value."""
    if isinstance(value, bytes):
        return max(1, len(value))
    if isinstance(value, str):
        return max(1, len(value.encode("utf-8")))
    encoded = json.dumps(value, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return max(1, len(encoded))


@dataclass
class CacheEntry:
    """Versioned cache record stored inside a ShardStore."""

    key: str
    value: Any
    version: int
    fencing_token: int
    created_at: float
    updated_at: float
    expires_at: float | None
    size_bytes: int
    pinned: bool = False
    tombstone: bool = False

    def is_expired(self, now: float) -> bool:
        """Return True if the entry has passed its expiration timestamp."""
        return self.expires_at is not None and now > self.expires_at

    def is_live(self, now: float) -> bool:
        """Return True when the entry is neither a tombstone nor expired."""
        return (not self.tombstone) and (not self.is_expired(now))

    def rank(self) -> tuple[int, int]:
        """Ordering key used to compare entry recency across replicas."""
        return (self.fencing_token, self.version)

    def clone(self) -> CacheEntry:
        """Return a deep copy of the entry safe to store independently."""
        return CacheEntry(
            key=self.key,
            value=copy.deepcopy(self.value),
            version=self.version,
            fencing_token=self.fencing_token,
            created_at=self.created_at,
            updated_at=self.updated_at,
            expires_at=self.expires_at,
            size_bytes=self.size_bytes,
            pinned=self.pinned,
            tombstone=self.tombstone,
        )


@dataclass
class LeaseRecord:
    """Exclusive client lease carrying a strictly monotonic fencing token."""

    key: str
    owner_id: str
    fencing_token: int
    acquired_at: float
    expires_at: float

    def is_active(self, now: float) -> bool:
        """Return True while the lease has not yet expired."""
        return now < self.expires_at


@dataclass
class JournalRecord:
    """Single write-behind journal mutation entry."""

    seq: int
    op: str
    key: str
    value: Any
    version: int
    fencing_token: int
    timestamp: float
    expires_at: float | None
    size_bytes: int
    pinned: bool = False

    def to_dict(self) -> dict[str, Any]:
        """Serialize record into a JSON-compatible dictionary."""
        return {
            "seq": self.seq,
            "op": self.op,
            "key": self.key,
            "value": self.value,
            "version": self.version,
            "fencing_token": self.fencing_token,
            "timestamp": self.timestamp,
            "expires_at": self.expires_at,
            "size_bytes": self.size_bytes,
            "pinned": self.pinned,
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> JournalRecord:
        """Validate and deserialize a dictionary into a JournalRecord."""
        if not isinstance(data, dict):
            raise JournalCorruptionError("Journal record must be a JSON object")
        required = (
            "seq",
            "op",
            "key",
            "version",
            "fencing_token",
            "timestamp",
            "size_bytes",
        )
        for field_name in required:
            if field_name not in data:
                raise JournalCorruptionError(f"Missing required field: {field_name}")
        op = data["op"]
        if op not in ("PUT", "DELETE"):
            raise JournalCorruptionError(f"Unsupported journal op: {op!r}")
        if not isinstance(data["seq"], int) or data["seq"] < 1:
            raise JournalCorruptionError("Field 'seq' must be a positive integer")
        if not isinstance(data["key"], str) or not data["key"]:
            raise JournalCorruptionError("Field 'key' must be a non-empty string")
        if not isinstance(data["version"], int) or data["version"] < 1:
            raise JournalCorruptionError("Field 'version' must be a positive integer")
        if not isinstance(data["fencing_token"], int) or data["fencing_token"] < 0:
            raise JournalCorruptionError("Field 'fencing_token' must be a non-negative integer")
        if not isinstance(data["size_bytes"], int) or data["size_bytes"] < 0:
            raise JournalCorruptionError("Field 'size_bytes' must be a non-negative integer")
        return cls(
            seq=data["seq"],
            op=op,
            key=data["key"],
            value=data.get("value"),
            version=data["version"],
            fencing_token=data["fencing_token"],
            timestamp=float(data["timestamp"]),
            expires_at=None if data.get("expires_at") is None else float(data["expires_at"]),
            size_bytes=data["size_bytes"],
            pinned=bool(data.get("pinned", False)),
        )


@dataclass
class ReplaySummary:
    """Outcome counters produced when replaying journal records into shards."""

    records_processed: int = 0
    applied: int = 0
    skipped_stale: int = 0
    skipped_expired: int = 0
    tombstones_applied: int = 0


@dataclass
class AuditEvent:
    """Immutable-style structured audit event recorded by the cluster."""

    seq: int
    timestamp: float
    event_type: str
    key: str | None
    shard_id: str | None
    details: dict[str, Any] = field(default_factory=dict)


@dataclass
class ClusterConfig:
    """Replication, quorum, TTL, and shard capacity settings."""

    replication_factor: int = 3
    read_quorum: int = 2
    write_quorum: int = 2
    default_ttl: float | None = None
    shard_max_bytes: int = 4096
    virtual_nodes: int = 32
    lease_ttl: float = 30.0

    def validate(self) -> None:
        """Validate configuration invariants."""
        if self.replication_factor < 1:
            raise ValueError("replication_factor must be >= 1")
        if self.read_quorum < 1 or self.read_quorum > self.replication_factor:
            raise ValueError("read_quorum must be within [1, replication_factor]")
        if self.write_quorum < 1 or self.write_quorum > self.replication_factor:
            raise ValueError("write_quorum must be within [1, replication_factor]")
        if self.shard_max_bytes < 1:
            raise ValueError("shard_max_bytes must be >= 1")
        if self.virtual_nodes < 1:
            raise ValueError("virtual_nodes must be >= 1")
        if self.lease_ttl <= 0:
            raise ValueError("lease_ttl must be > 0")
        if self.default_ttl is not None and self.default_ttl <= 0:
            raise ValueError("default_ttl must be > 0 when set")


@dataclass
class ReadResult:
    """Result returned from a quorum read operation."""

    key: str
    found: bool
    value: Any
    version: int
    fencing_token: int
    repaired_shards: list[str] = field(default_factory=list)
    responding_shards: list[str] = field(default_factory=list)


@dataclass
class WriteResult:
    """Result returned from a quorum write or delete operation."""

    key: str
    version: int
    fencing_token: int
    acked_shards: list[str] = field(default_factory=list)
    failed_shards: list[str] = field(default_factory=list)


@dataclass
class EvictionStats:
    """Summary of an eviction sweep performed to make room on a shard."""

    evicted_keys: list[str] = field(default_factory=list)
    bytes_freed: int = 0
    pinned_skipped: int = 0


@dataclass
class ConsistencyReport:
    """Cluster-wide replica consistency audit snapshot."""

    total_keys: int
    converged_keys: int
    divergent_keys: dict[str, list[str]]
    tombstone_keys: int
    pinned_keys: int
    stale_rejections: int
    read_repairs: int
''',
    "src/cachemesh/ring.py": '''"""Deterministic consistent hashing ring with virtual nodes and node health."""
from __future__ import annotations

import hashlib
from bisect import bisect_right


class ConsistentHashRing:
    """Maps keys to ordered preference lists of physical shard nodes."""

    def __init__(self, virtual_nodes: int = 32) -> None:
        if virtual_nodes < 1:
            raise ValueError("virtual_nodes must be >= 1")
        self._virtual_nodes = virtual_nodes
        self._ring_positions: list[int] = []
        self._ring_map: dict[int, str] = {}
        self._nodes: dict[str, bool] = {}

    @staticmethod
    def _hash_bytes(label: str) -> int:
        digest = hashlib.sha256(label.encode("utf-8")).digest()
        return int.from_bytes(digest[:8], "big")

    def add_node(self, node_id: str, *, healthy: bool = True) -> None:
        """Add a shard node and its virtual replicas to the ring."""
        if not node_id or not isinstance(node_id, str):
            raise ValueError("node_id must be a non-empty string")
        if node_id in self._nodes:
            self._nodes[node_id] = healthy
            return
        self._nodes[node_id] = healthy
        for vnode_idx in range(self._virtual_nodes):
            pos = self._hash_bytes(f"{node_id}#vn{vnode_idx}")
            while pos in self._ring_map:
                pos = (pos + 1) & 0xFFFFFFFFFFFFFFFF
            self._ring_map[pos] = node_id
        self._ring_positions = sorted(self._ring_map.keys())

    def remove_node(self, node_id: str) -> bool:
        """Remove a shard node and all its virtual tokens from the ring."""
        if node_id not in self._nodes:
            return False
        del self._nodes[node_id]
        to_delete = [pos for pos, owner in self._ring_map.items() if owner == node_id]
        for pos in to_delete:
            del self._ring_map[pos]
        self._ring_positions = sorted(self._ring_map.keys())
        return True

    def set_node_health(self, node_id: str, healthy: bool) -> None:
        """Mark an existing shard node healthy or unhealthy."""
        if node_id not in self._nodes:
            raise KeyError(f"Unknown shard node: {node_id}")
        self._nodes[node_id] = healthy

    def is_healthy(self, node_id: str) -> bool:
        """Return True if node_id exists and is currently marked healthy."""
        return bool(self._nodes.get(node_id, False))

    def all_nodes(self) -> list[str]:
        """Return all registered shard node IDs sorted deterministically."""
        return sorted(self._nodes.keys())

    def healthy_nodes(self) -> list[str]:
        """Return all currently healthy shard node IDs sorted deterministically."""
        return sorted(nid for nid, ok in self._nodes.items() if ok)

    def get_preference_list(
        self,
        key: str,
        count: int,
        *,
        include_unhealthy: bool = False,
    ) -> list[str]:
        """Return up to `count` distinct physical shard IDs responsible for `key`."""
        if count < 1 or not self._ring_positions:
            return []
        key_hash = self._hash_bytes(key)
        start_idx = bisect_right(self._ring_positions, key_hash)
        total_positions = len(self._ring_positions)
        selected: list[str] = []
        seen: set[str] = set()
        for offset in range(total_positions):
            pos = self._ring_positions[(start_idx + offset) % total_positions]
            node_id = self._ring_map[pos]
            if node_id in seen:
                continue
            if not include_unhealthy and not self._nodes.get(node_id, False):
                continue
            seen.add(node_id)
            selected.append(node_id)
            if len(selected) >= count:
                break
        return selected

    def distribution_summary(
        self,
        keys: list[str],
        replication_factor: int = 1,
    ) -> dict[str, int]:
        """Count how many keys map to each healthy shard node."""
        counts: dict[str, int] = {nid: 0 for nid in self.all_nodes()}
        for key in keys:
            for shard_id in self.get_preference_list(key, replication_factor):
                counts[shard_id] = counts.get(shard_id, 0) + 1
        return counts
''',
    "src/cachemesh/leases.py": '''"""Fencing-token lease table coordinating exclusive key writers."""
from __future__ import annotations

import time
from collections.abc import Callable

from src.cachemesh.models import (
    LeaseConflictError,
    LeaseNotFoundError,
    LeaseRecord,
)


class FencingLeaseTable:
    """Issues monotonic fencing tokens and tracks active per-key writer leases."""

    def __init__(
        self,
        default_ttl: float = 30.0,
        clock: Callable[[], float] | None = None,
    ) -> None:
        if default_ttl <= 0:
            raise ValueError("default_ttl must be > 0")
        self._default_ttl = default_ttl
        self._clock = clock or time.monotonic
        self._next_token: int = 1
        self._leases: dict[str, LeaseRecord] = {}
        self._high_water_token: dict[str, int] = {}

    @property
    def next_token(self) -> int:
        """Next monotonic fencing token that will be issued."""
        return self._next_token

    def high_water_token(self, key: str) -> int:
        """Return the highest fencing token ever issued or accepted for `key`."""
        return self._high_water_token.get(key, 0)

    def acquire(
        self,
        key: str,
        owner_id: str,
        ttl: float | None = None,
    ) -> LeaseRecord:
        """Acquire a lease for `key`, issuing a strictly higher fencing token."""
        if not key:
            raise ValueError("key must be non-empty")
        if not owner_id:
            raise ValueError("owner_id must be non-empty")
        effective_ttl = self._default_ttl if ttl is None else ttl
        if effective_ttl <= 0:
            raise ValueError("lease ttl must be > 0")
        now = self._clock()
        existing = self._leases.get(key)
        if existing is not None and existing.is_active(now) and existing.owner_id != owner_id:
            raise LeaseConflictError(
                f"Key {key!r} is currently leased by {existing.owner_id!r}"
            )
        token = self._next_token
        self._next_token += 1
        record = LeaseRecord(
            key=key,
            owner_id=owner_id,
            fencing_token=token,
            acquired_at=now,
            expires_at=now + effective_ttl,
        )
        self._leases[key] = record
        self._high_water_token[key] = max(self._high_water_token.get(key, 0), token)
        return record

    def renew(
        self,
        key: str,
        owner_id: str,
        ttl: float | None = None,
    ) -> LeaseRecord:
        """Extend the expiration time of an active lease held by `owner_id`."""
        effective_ttl = self._default_ttl if ttl is None else ttl
        if effective_ttl <= 0:
            raise ValueError("lease ttl must be > 0")
        now = self._clock()
        existing = self._leases.get(key)
        if existing is None or not existing.is_active(now):
            self._leases.pop(key, None)
            raise LeaseNotFoundError(f"No active lease found for key {key!r}")
        if existing.owner_id != owner_id:
            raise LeaseConflictError(
                f"Lease for key {key!r} is owned by {existing.owner_id!r}, not {owner_id!r}"
            )
        renewed = LeaseRecord(
            key=key,
            owner_id=owner_id,
            fencing_token=existing.fencing_token,
            acquired_at=existing.acquired_at,
            expires_at=now + effective_ttl,
        )
        self._leases[key] = renewed
        return renewed

    def release(self, key: str, owner_id: str) -> bool:
        """Release an active lease owned by `owner_id`."""
        now = self._clock()
        existing = self._leases.get(key)
        if existing is None:
            return False
        if existing.is_active(now) and existing.owner_id != owner_id:
            raise LeaseConflictError(
                f"Cannot release lease for {key!r} owned by {existing.owner_id!r}"
            )
        del self._leases[key]
        return True

    def get_lease(self, key: str) -> LeaseRecord | None:
        """Return the active LeaseRecord for `key`, or None if expired/absent."""
        now = self._clock()
        existing = self._leases.get(key)
        if existing is None or not existing.is_active(now):
            return None
        return existing

    def active_leases(self) -> list[LeaseRecord]:
        """Return all currently active leases sorted by key."""
        now = self._clock()
        return [
            rec
            for _, rec in sorted(self._leases.items())
            if rec.is_active(now)
        ]

    def expire_stale(self) -> int:
        """Remove expired lease records while keeping token history intact."""
        now = self._clock()
        expired_keys = [k for k, rec in self._leases.items() if not rec.is_active(now)]
        for key in expired_keys:
            del self._leases[key]
        return len(expired_keys)

    def record_accepted_token(self, key: str, fencing_token: int) -> None:
        """Advance high-water fencing state after an accepted write or replay."""
        if fencing_token <= 0:
            return
        prev = self._high_water_token.get(key, 0)
        if fencing_token > prev:
            self._high_water_token[key] = fencing_token
        if fencing_token >= self._next_token:
            self._next_token = fencing_token + 1

    def validate_token(self, key: str, fencing_token: int | None) -> bool:
        """Validate whether `fencing_token` may mutate `key`."""
        active = self.get_lease(key)
        if active is None:
            return True
        if fencing_token is None:
            return False
        return fencing_token >= active.fencing_token
''',
    "src/cachemesh/shard.py": '''"""Bounded LRU/TTL shard storage node with pinning and tombstones."""
from __future__ import annotations

import time
from collections import OrderedDict
from collections.abc import Callable
from typing import Any

from src.cachemesh.models import (
    CacheEntry,
    EvictionStats,
    ShardCapacityError,
)


class ShardStore:
    """Single-node key-value cache shard enforcing byte budget and LRU eviction."""

    def __init__(
        self,
        shard_id: str,
        max_bytes: int = 4096,
        clock: Callable[[], float] | None = None,
    ) -> None:
        if not shard_id:
            raise ValueError("shard_id must be non-empty")
        if max_bytes < 1:
            raise ValueError("max_bytes must be >= 1")
        self.shard_id = shard_id
        self.max_bytes = max_bytes
        self._clock = clock or time.monotonic
        self._entries: OrderedDict[str, CacheEntry] = OrderedDict()
        self._used_bytes: int = 0
        self._eviction_count: int = 0

    @property
    def used_bytes(self) -> int:
        """Total bytes currently consumed by live entries on this shard."""
        return self._used_bytes

    @property
    def available_bytes(self) -> int:
        """Remaining byte headroom on this shard."""
        return max(0, self.max_bytes - self._used_bytes)

    @property
    def eviction_count(self) -> int:
        """Cumulative count of entries evicted due to memory pressure."""
        return self._eviction_count

    def get_raw(self, key: str) -> CacheEntry | None:
        """Return a clone of the stored entry (including tombstones), without mutating LRU."""
        entry = self._entries.get(key)
        return None if entry is None else entry.clone()

    def get(self, key: str) -> CacheEntry | None:
        """Fetch a live, non-expired entry and refresh its LRU recency."""
        entry = self._entries.get(key)
        if entry is None or entry.tombstone:
            return None
        now = self._clock()
        if entry.is_expired(now):
            self._remove_entry(key)
            return None
        self._entries.move_to_end(key)
        return entry.clone()

    def _remove_entry(self, key: str) -> CacheEntry | None:
        removed = self._entries.pop(key, None)
        if removed is not None and not removed.tombstone:
            self._used_bytes = max(0, self._used_bytes - removed.size_bytes)
        return removed

    def evict_expired(self) -> int:
        """Purge all expired live entries and return how many were removed."""
        now = self._clock()
        expired = [
            key
            for key, entry in self._entries.items()
            if not entry.tombstone and entry.is_expired(now)
        ]
        for key in expired:
            self._remove_entry(key)
        return len(expired)

    def evict_to_fit(
        self,
        required_bytes: int,
        incoming_key: str | None = None,
    ) -> EvictionStats:
        """Evict least-recently-used entries until `required_bytes` fit in budget."""
        stats = EvictionStats()
        if required_bytes < 0:
            raise ValueError("required_bytes must be >= 0")
        existing = self._entries.get(incoming_key) if incoming_key is not None else None
        existing_bytes = 0 if (existing is None or existing.tombstone) else existing.size_bytes

        while (self._used_bytes - existing_bytes + required_bytes) > self.max_bytes:
            candidate_key: str | None = None
            for key in self._entries:
                if key == incoming_key:
                    continue
                candidate_key = key
                break
            if candidate_key is None:
                raise ShardCapacityError(
                    f"Shard {self.shard_id} cannot fit {required_bytes} bytes "
                    f"(max_bytes={self.max_bytes})"
                )
            removed = self._remove_entry(candidate_key)
            if removed is not None:
                stats.evicted_keys.append(candidate_key)
                stats.bytes_freed += removed.size_bytes
                self._eviction_count += 1
        return stats

    def put_entry(self, entry: CacheEntry) -> bool:
        """Store or overwrite an entry on this shard."""
        if entry.tombstone:
            tombstone = entry.clone()
            tombstone.value = None
            tombstone.size_bytes = 0
            tombstone.expires_at = None
            tombstone.pinned = False
            self._remove_entry(entry.key)
            self._entries[entry.key] = tombstone
            return True

        if entry.size_bytes > self.max_bytes:
            self.evict_to_fit(entry.size_bytes, incoming_key=entry.key)
        else:
            self.evict_to_fit(entry.size_bytes, incoming_key=entry.key)

        self._remove_entry(entry.key)
        stored = entry.clone()
        self._entries[entry.key] = stored
        self._entries.move_to_end(entry.key)
        self._used_bytes += stored.size_bytes
        return True

    def remove_key(self, key: str) -> bool:
        """Hard-delete a key from local storage without leaving a tombstone."""
        return self._remove_entry(key) is not None

    def pin(self, key: str) -> bool:
        """Mark a live entry as pinned so LRU eviction preserves it."""
        entry = self._entries.get(key)
        if entry is None or entry.tombstone or entry.is_expired(self._clock()):
            return False
        entry.pinned = True
        return True

    def unpin(self, key: str) -> bool:
        """Clear the pinned flag on a live entry."""
        entry = self._entries.get(key)
        if entry is None or entry.tombstone:
            return False
        entry.pinned = False
        return True

    def snapshot_entries(self) -> list[CacheEntry]:
        """Return clones of all stored entries (including tombstones) in LRU order."""
        return [entry.clone() for entry in self._entries.values()]

    def live_keys(self) -> list[str]:
        """Return sorted keys for live, non-expired entries."""
        now = self._clock()
        return sorted(
            key
            for key, entry in self._entries.items()
            if entry.is_live(now)
        )

    def stats(self) -> dict[str, Any]:
        """Return diagnostic counters for this shard."""
        now = self._clock()
        live = sum(1 for entry in self._entries.values() if entry.is_live(now))
        tombstones = sum(1 for entry in self._entries.values() if entry.tombstone)
        pinned = sum(
            1 for entry in self._entries.values() if entry.is_live(now) and entry.pinned
        )
        return {
            "shard_id": self.shard_id,
            "max_bytes": self.max_bytes,
            "used_bytes": self._used_bytes,
            "available_bytes": self.available_bytes,
            "live_entries": live,
            "tombstones": tombstones,
            "pinned_entries": pinned,
            "eviction_count": self._eviction_count,
        }
''',
    "src/cachemesh/journal.py": '''"""Append-only write-behind journal with JSONL persistence, compaction, and replay."""
from __future__ import annotations

import json
import time
from collections.abc import Callable
from typing import Any

from src.cachemesh.leases import FencingLeaseTable
from src.cachemesh.models import (
    CacheEntry,
    JournalCorruptionError,
    JournalRecord,
    ReplaySummary,
    estimate_value_bytes,
)
from src.cachemesh.ring import ConsistentHashRing
from src.cachemesh.shard import ShardStore


class WriteBehindJournal:
    """Durable-style sequential log of committed cache mutations."""

    def __init__(self, clock: Callable[[], float] | None = None) -> None:
        self._clock = clock or time.monotonic
        self._records: list[JournalRecord] = []
        self._next_seq: int = 1

    def __len__(self) -> int:
        return len(self._records)

    @property
    def records(self) -> list[JournalRecord]:
        """Return a shallow copy of journal records in sequence order."""
        return list(self._records)

    def append_put(
        self,
        key: str,
        value: Any,
        version: int,
        fencing_token: int,
        timestamp: float,
        *,
        expires_at: float | None = None,
        size_bytes: int | None = None,
        pinned: bool = False,
    ) -> JournalRecord:
        """Append a PUT mutation record."""
        rec = JournalRecord(
            seq=self._next_seq,
            op="PUT",
            key=key,
            value=value,
            version=version,
            fencing_token=fencing_token,
            timestamp=timestamp,
            expires_at=expires_at,
            size_bytes=estimate_value_bytes(value) if size_bytes is None else size_bytes,
            pinned=pinned,
        )
        self._next_seq += 1
        self._records.append(rec)
        return rec

    def append_delete(
        self,
        key: str,
        version: int,
        fencing_token: int,
        timestamp: float,
    ) -> JournalRecord:
        """Append a DELETE tombstone mutation record."""
        rec = JournalRecord(
            seq=self._next_seq,
            op="DELETE",
            key=key,
            value=None,
            version=version,
            fencing_token=fencing_token,
            timestamp=timestamp,
            expires_at=None,
            size_bytes=0,
            pinned=False,
        )
        self._next_seq += 1
        self._records.append(rec)
        return rec

    def to_jsonl(self) -> str:
        """Serialize all journal records into newline-delimited JSON."""
        lines = [
            json.dumps(rec.to_dict(), sort_keys=True, separators=(",", ":"))
            for rec in self._records
        ]
        return "\\n".join(lines) + ("\\n" if lines else "")

    @classmethod
    def from_jsonl(
        cls,
        payload: str,
        clock: Callable[[], float] | None = None,
    ) -> WriteBehindJournal:
        """Deserialize a newline-delimited JSON log into a WriteBehindJournal."""
        journal = cls(clock=clock)
        max_seq = 0
        for line_no, raw_line in enumerate(payload.splitlines(), start=1):
            stripped = raw_line.strip()
            if not stripped:
                continue
            try:
                parsed = json.loads(stripped)
            except json.JSONDecodeError as exc:
                raise JournalCorruptionError(
                    f"Malformed JSON on journal line {line_no}: {exc}"
                ) from exc
            rec = JournalRecord.from_dict(parsed)
            journal._records.append(rec)
            if rec.seq > max_seq:
                max_seq = rec.seq
        journal._next_seq = max_seq + 1
        return journal

    def compact(self) -> list[JournalRecord]:
        """Compact redundant per-key mutations into one winning record per key."""
        latest: dict[str, JournalRecord] = {}
        for rec in self._records:
            if rec.op == "DELETE":
                latest.pop(rec.key, None)
            else:
                latest[rec.key] = rec
        compacted = sorted(latest.values(), key=lambda r: r.seq)
        self._records = compacted
        return list(compacted)

    def replay(
        self,
        shards: dict[str, ShardStore],
        ring: ConsistentHashRing,
        replication_factor: int,
        *,
        now: float | None = None,
        leases: FencingLeaseTable | None = None,
    ) -> ReplaySummary:
        """Replay logged mutations onto healthy shards selected by the hash ring."""
        _ = now if now is not None else self._clock()
        _ = leases
        summary = ReplaySummary()
        for rec in sorted(self._records, key=lambda r: r.seq):
            summary.records_processed += 1
            targets = ring.get_preference_list(
                rec.key,
                replication_factor,
                include_unhealthy=False,
            )
            if not targets:
                continue
            if rec.op == "DELETE":
                for shard_id in targets:
                    shards[shard_id].remove_key(rec.key)
                summary.applied += 1
                summary.tombstones_applied += 1
            else:
                entry = CacheEntry(
                    key=rec.key,
                    value=rec.value,
                    version=rec.version,
                    fencing_token=rec.fencing_token,
                    created_at=rec.timestamp,
                    updated_at=rec.timestamp,
                    expires_at=rec.expires_at,
                    size_bytes=rec.size_bytes,
                    pinned=rec.pinned,
                    tombstone=False,
                )
                for shard_id in targets:
                    shards[shard_id].put_entry(entry)
                summary.applied += 1
        return summary
''',
    "src/cachemesh/metrics.py": '''"""Structured audit log and metrics snapshot utilities."""
from __future__ import annotations

import time
from collections import Counter
from collections.abc import Callable
from dataclasses import dataclass, field
from typing import Any

from src.cachemesh.models import AuditEvent


@dataclass
class MetricsSnapshot:
    """Aggregated counts of key operational events in the cluster."""

    total_events: int
    event_counts: dict[str, int] = field(default_factory=dict)
    puts: int = 0
    deletes: int = 0
    read_repairs: int = 0
    stale_token_rejections: int = 0
    reconciles: int = 0


class AuditLog:
    """Append-only structured audit trail for cluster operations."""

    def __init__(self, clock: Callable[[], float] | None = None) -> None:
        self._clock = clock or time.monotonic
        self._events: list[AuditEvent] = []
        self._counts: Counter[str] = Counter()
        self._next_seq: int = 1

    def record(
        self,
        event_type: str,
        *,
        key: str | None = None,
        shard_id: str | None = None,
        details: dict[str, Any] | None = None,
    ) -> AuditEvent:
        """Append a new structured audit event."""
        event = AuditEvent(
            seq=self._next_seq,
            timestamp=self._clock(),
            event_type=event_type,
            key=key,
            shard_id=shard_id,
            details=dict(details or {}),
        )
        self._next_seq += 1
        self._events.append(event)
        self._counts[event_type] += 1
        return event

    def count(self, event_type: str) -> int:
        """Return total occurrences of `event_type`."""
        return self._counts.get(event_type, 0)

    def events(self, event_type: str | None = None) -> list[AuditEvent]:
        """Return recorded events, optionally filtered by `event_type`."""
        if event_type is None:
            return list(self._events)
        return [ev for ev in self._events if ev.event_type == event_type]

    def events_for_key(self, key: str) -> list[AuditEvent]:
        """Return all recorded events referencing `key`."""
        return [ev for ev in self._events if ev.key == key]

    def snapshot(self) -> MetricsSnapshot:
        """Build an aggregated MetricsSnapshot from recorded events."""
        return MetricsSnapshot(
            total_events=len(self._events),
            event_counts=dict(sorted(self._counts.items())),
            puts=self._counts.get("put", 0),
            deletes=self._counts.get("delete", 0),
            read_repairs=self._counts.get("read_repair", 0),
            stale_token_rejections=self._counts.get("stale_token_rejected", 0),
            reconciles=self._counts.get("reconcile", 0),
        )
''',
    "src/cachemesh/coordinator.py": '''"""Quorum replication coordinator across sharded cache replicas."""
from __future__ import annotations

import copy
import time
from collections.abc import Callable
from typing import Any

from src.cachemesh.journal import WriteBehindJournal
from src.cachemesh.leases import FencingLeaseTable
from src.cachemesh.metrics import AuditLog
from src.cachemesh.models import (
    CacheEntry,
    ClusterConfig,
    QuorumNotMetError,
    ReadResult,
    StaleFencingTokenError,
    WriteResult,
    estimate_value_bytes,
)
from src.cachemesh.ring import ConsistentHashRing
from src.cachemesh.shard import ShardStore


class QuorumCoordinator:
    """Coordinates quorum reads, writes, deletes, and pin operations across shards."""

    def __init__(
        self,
        config: ClusterConfig,
        ring: ConsistentHashRing,
        shards: dict[str, ShardStore],
        leases: FencingLeaseTable,
        journal: WriteBehindJournal,
        audit: AuditLog,
        clock: Callable[[], float] | None = None,
    ) -> None:
        self._config = config
        self._ring = ring
        self._shards = shards
        self._leases = leases
        self._journal = journal
        self._audit = audit
        self._clock = clock or time.monotonic

    def _healthy_replicas(self, key: str) -> list[str]:
        return self._ring.get_preference_list(
            key,
            self._config.replication_factor,
            include_unhealthy=False,
        )

    def put(
        self,
        key: str,
        value: Any,
        *,
        ttl: float | None = None,
        fencing_token: int | None = None,
        pinned: bool = False,
    ) -> WriteResult:
        """Write a key-value entry to a write quorum of healthy shards."""
        if not key:
            raise ValueError("key must be non-empty")
        if ttl is not None and ttl <= 0:
            raise ValueError("ttl must be > 0 when specified")

        replicas = self._healthy_replicas(key)
        if len(replicas) < self._config.write_quorum:
            raise QuorumNotMetError(
                f"Write quorum {self._config.write_quorum} unavailable for key {key!r} "
                f"(healthy replicas: {len(replicas)})"
            )

        if not self._leases.validate_token(key, fencing_token):
            raise StaleFencingTokenError(
                f"Rejected stale fencing token {fencing_token!r} for key {key!r}"
            )

        primary_entry = self._shards[replicas[0]].get_raw(key)
        next_version = 1 if primary_entry is None else primary_entry.version + 1
        effective_token = 0 if fencing_token is None else fencing_token
        now = self._clock()
        effective_ttl = self._config.default_ttl if ttl is None else ttl
        expires_at = None if effective_ttl is None else now + effective_ttl
        size_bytes = estimate_value_bytes(value)

        entry = CacheEntry(
            key=key,
            value=value,
            version=next_version,
            fencing_token=effective_token,
            created_at=now,
            updated_at=now,
            expires_at=expires_at,
            size_bytes=size_bytes,
            pinned=pinned,
            tombstone=False,
        )

        acked: list[str] = []
        failed: list[str] = []
        for shard_id in replicas:
            ok = self._shards[shard_id].put_entry(entry)
            if ok:
                acked.append(shard_id)
            else:
                failed.append(shard_id)

        if len(acked) < self._config.write_quorum:
            raise QuorumNotMetError(
                f"Write achieved {len(acked)} acks, below write_quorum {self._config.write_quorum}"
            )

        self._journal.append_put(
            key=key,
            value=copy.deepcopy(value),
            version=next_version,
            fencing_token=effective_token,
            timestamp=now,
            expires_at=expires_at,
            size_bytes=size_bytes,
            pinned=pinned,
        )
        self._audit.record(
            "put",
            key=key,
            details={
                "version": next_version,
                "fencing_token": effective_token,
                "acked": list(acked),
                "pinned": pinned,
            },
        )
        return WriteResult(
            key=key,
            version=next_version,
            fencing_token=effective_token,
            acked_shards=acked,
            failed_shards=failed,
        )

    def get(self, key: str) -> ReadResult:
        """Read a key from a read quorum of healthy replica shards."""
        if not key:
            raise ValueError("key must be non-empty")
        replicas = self._healthy_replicas(key)
        if len(replicas) < self._config.read_quorum:
            raise QuorumNotMetError(
                f"Read quorum {self._config.read_quorum} unavailable for key {key!r} "
                f"(healthy replicas: {len(replicas)})"
            )

        for shard_id in replicas:
            entry = self._shards[shard_id].get(key)
            if entry is not None:
                return ReadResult(
                    key=key,
                    found=True,
                    value=copy.deepcopy(entry.value),
                    version=entry.version,
                    fencing_token=entry.fencing_token,
                    repaired_shards=[],
                    responding_shards=list(replicas),
                )

        return ReadResult(
            key=key,
            found=False,
            value=None,
            version=0,
            fencing_token=0,
            repaired_shards=[],
            responding_shards=list(replicas),
        )

    def delete(
        self,
        key: str,
        *,
        fencing_token: int | None = None,
    ) -> WriteResult:
        """Delete a key across a write quorum by writing a versioned tombstone."""
        if not key:
            raise ValueError("key must be non-empty")
        replicas = self._healthy_replicas(key)
        if len(replicas) < self._config.write_quorum:
            raise QuorumNotMetError(
                f"Delete quorum {self._config.write_quorum} unavailable for key {key!r} "
                f"(healthy replicas: {len(replicas)})"
            )

        if not self._leases.validate_token(key, fencing_token):
            raise StaleFencingTokenError(
                f"Rejected stale fencing token {fencing_token!r} for delete of {key!r}"
            )

        primary_entry = self._shards[replicas[0]].get_raw(key)
        next_version = 1 if primary_entry is None else primary_entry.version + 1
        effective_token = 0 if fencing_token is None else fencing_token
        now = self._clock()

        tombstone = CacheEntry(
            key=key,
            value=None,
            version=next_version,
            fencing_token=effective_token,
            created_at=now,
            updated_at=now,
            expires_at=None,
            size_bytes=0,
            pinned=False,
            tombstone=True,
        )

        acked: list[str] = []
        failed: list[str] = []
        for shard_id in replicas:
            if self._shards[shard_id].put_entry(tombstone):
                acked.append(shard_id)
            else:
                failed.append(shard_id)

        if len(acked) < self._config.write_quorum:
            raise QuorumNotMetError(
                f"Delete achieved {len(acked)} acks, below quorum {self._config.write_quorum}"
            )

        self._journal.append_delete(
            key=key,
            version=next_version,
            fencing_token=effective_token,
            timestamp=now,
        )
        self._audit.record(
            "delete",
            key=key,
            details={
                "version": next_version,
                "fencing_token": effective_token,
                "acked": list(acked),
            },
        )
        return WriteResult(
            key=key,
            version=next_version,
            fencing_token=effective_token,
            acked_shards=acked,
            failed_shards=failed,
        )

    def pin(self, key: str) -> bool:
        """Pin a live key on all healthy replica shards currently holding it."""
        updated = False
        for shard_id in self._healthy_replicas(key):
            if self._shards[shard_id].pin(key):
                updated = True
        return updated

    def unpin(self, key: str) -> bool:
        """Unpin a key on all healthy replica shards currently holding it."""
        updated = False
        for shard_id in self._healthy_replicas(key):
            if self._shards[shard_id].unpin(key):
                updated = True
        return updated
''',
    "src/cachemesh/mesh.py": '''"""High-level CacheMesh facade tying together ring, shards, leases, and journal."""
from __future__ import annotations

import time
from collections.abc import Callable
from typing import Any

from src.cachemesh.coordinator import QuorumCoordinator
from src.cachemesh.journal import WriteBehindJournal
from src.cachemesh.leases import FencingLeaseTable
from src.cachemesh.metrics import AuditLog, MetricsSnapshot
from src.cachemesh.models import (
    ClusterConfig,
    ConsistencyReport,
    JournalRecord,
    LeaseRecord,
    ReadResult,
    ReplaySummary,
    WriteResult,
)
from src.cachemesh.ring import ConsistentHashRing
from src.cachemesh.shard import ShardStore


class CacheMesh:
    """Top-level distributed cache cluster orchestrator."""

    def __init__(
        self,
        config: ClusterConfig | None = None,
        *,
        shard_ids: list[str] | None = None,
        clock: Callable[[], float] | None = None,
    ) -> None:
        self.config = config or ClusterConfig()
        self.config.validate()
        self._clock = clock or time.monotonic
        self.ring = ConsistentHashRing(virtual_nodes=self.config.virtual_nodes)
        self.shards: dict[str, ShardStore] = {}
        self.leases = FencingLeaseTable(
            default_ttl=self.config.lease_ttl,
            clock=self._clock,
        )
        self.journal = WriteBehindJournal(clock=self._clock)
        self.audit = AuditLog(clock=self._clock)
        self.coordinator = QuorumCoordinator(
            config=self.config,
            ring=self.ring,
            shards=self.shards,
            leases=self.leases,
            journal=self.journal,
            audit=self.audit,
            clock=self._clock,
        )
        for shard_id in shard_ids or []:
            self.add_shard(shard_id)

    def add_shard(self, shard_id: str, *, max_bytes: int | None = None) -> ShardStore:
        """Register a new shard node and add it to the consistent hash ring."""
        budget = self.config.shard_max_bytes if max_bytes is None else max_bytes
        store = ShardStore(shard_id=shard_id, max_bytes=budget, clock=self._clock)
        self.shards[shard_id] = store
        self.ring.add_node(shard_id, healthy=True)
        return store

    def remove_shard(self, shard_id: str) -> bool:
        """Remove a shard node from both the ring and shard registry."""
        removed = self.ring.remove_node(shard_id)
        self.shards.pop(shard_id, None)
        return removed

    def set_shard_health(self, shard_id: str, healthy: bool) -> None:
        """Toggle health status of an existing shard node."""
        self.ring.set_node_health(shard_id, healthy)

    def acquire_lease(
        self,
        key: str,
        owner_id: str,
        ttl: float | None = None,
    ) -> LeaseRecord:
        """Acquire a fenced lease for `key`."""
        return self.leases.acquire(key, owner_id, ttl=ttl)

    def renew_lease(
        self,
        key: str,
        owner_id: str,
        ttl: float | None = None,
    ) -> LeaseRecord:
        """Renew an active lease held by `owner_id`."""
        return self.leases.renew(key, owner_id, ttl=ttl)

    def release_lease(self, key: str, owner_id: str) -> bool:
        """Release an active lease held by `owner_id`."""
        return self.leases.release(key, owner_id)

    def put(
        self,
        key: str,
        value: Any,
        *,
        ttl: float | None = None,
        fencing_token: int | None = None,
        pinned: bool = False,
    ) -> WriteResult:
        """Write a key-value pair through the quorum coordinator."""
        return self.coordinator.put(
            key,
            value,
            ttl=ttl,
            fencing_token=fencing_token,
            pinned=pinned,
        )

    def get(self, key: str) -> ReadResult:
        """Read a key through the quorum coordinator."""
        return self.coordinator.get(key)

    def delete(
        self,
        key: str,
        *,
        fencing_token: int | None = None,
    ) -> WriteResult:
        """Delete a key through the quorum coordinator."""
        return self.coordinator.delete(key, fencing_token=fencing_token)

    def pin(self, key: str) -> bool:
        """Pin a live key across its healthy replica shards."""
        return self.coordinator.pin(key)

    def unpin(self, key: str) -> bool:
        """Unpin a key across its healthy replica shards."""
        return self.coordinator.unpin(key)

    def compact_journal(self) -> list[JournalRecord]:
        """Compact the write-behind journal and record an audit event."""
        before = len(self.journal)
        compacted = self.journal.compact()
        self.audit.record(
            "journal_compacted",
            details={"before": before, "after": len(compacted)},
        )
        return compacted

    def replay_journal(
        self,
        journal: WriteBehindJournal | None = None,
        *,
        now: float | None = None,
    ) -> ReplaySummary:
        """Replay a journal (defaults to this cluster's journal) onto healthy shards."""
        source = self.journal if journal is None else journal
        summary = source.replay(
            shards=self.shards,
            ring=self.ring,
            replication_factor=self.config.replication_factor,
            now=now,
            leases=self.leases,
        )
        self.audit.record(
            "journal_replayed",
            details={
                "records_processed": summary.records_processed,
                "applied": summary.applied,
                "skipped_stale": summary.skipped_stale,
                "skipped_expired": summary.skipped_expired,
                "tombstones_applied": summary.tombstones_applied,
            },
        )
        return summary

    def metrics(self) -> MetricsSnapshot:
        """Return aggregated cluster event metrics."""
        return self.audit.snapshot()

    def cluster_stats(self) -> dict[str, Any]:
        """Return per-shard and ring summary diagnostics."""
        return {
            "healthy_shards": self.ring.healthy_nodes(),
            "all_shards": self.ring.all_nodes(),
            "journal_records": len(self.journal),
            "active_leases": len(self.leases.active_leases()),
            "shards": {
                sid: self.shards[sid].stats()
                for sid in sorted(self.shards.keys())
            },
        }

    def consistency_report(self) -> ConsistencyReport:
        """Audit replica convergence across all healthy shards without mutating state."""
        raise NotImplementedError("consistency_report is not yet implemented")

    def reconcile_cluster(self) -> dict[str, list[str]]:
        """Run an anti-entropy sweep to converge lagging healthy replicas."""
        raise NotImplementedError("reconcile_cluster is not yet implemented")
''',
    "tests/__init__.py": '"""Test suite for cachemesh."""\n',
    "tests/test_ring_and_leases.py": '''"""Baseline unit tests for ConsistentHashRing and FencingLeaseTable."""
from __future__ import annotations

import unittest

from src.cachemesh import (
    ConsistentHashRing,
    FencingLeaseTable,
    LeaseConflictError,
    LeaseNotFoundError,
)


class FakeClock:
    """Deterministic controllable clock for unit testing."""

    def __init__(self, start: float = 100.0) -> None:
        self.now = start

    def __call__(self) -> float:
        return self.now

    def advance(self, delta: float) -> float:
        self.now += delta
        return self.now


class TestRingAndLeases(unittest.TestCase):
    def test_ring_preference_list_is_deterministic_and_distinct(self) -> None:
        ring = ConsistentHashRing(virtual_nodes=16)
        for sid in ("shard-a", "shard-b", "shard-c", "shard-d"):
            ring.add_node(sid)
        prefs_1 = ring.get_preference_list("user:42", 3)
        prefs_2 = ring.get_preference_list("user:42", 3)
        self.assertEqual(prefs_1, prefs_2)
        self.assertEqual(len(prefs_1), 3)
        self.assertEqual(len(set(prefs_1)), 3)

    def test_ring_skips_unhealthy_nodes_unless_requested(self) -> None:
        ring = ConsistentHashRing(virtual_nodes=16)
        for sid in ("shard-a", "shard-b", "shard-c"):
            ring.add_node(sid)
        ring.set_node_health("shard-b", False)
        healthy_prefs = ring.get_preference_list("order:99", 3)
        self.assertNotIn("shard-b", healthy_prefs)
        self.assertEqual(len(healthy_prefs), 2)
        all_prefs = ring.get_preference_list("order:99", 3, include_unhealthy=True)
        self.assertEqual(len(all_prefs), 3)

    def test_ring_node_removal_updates_membership(self) -> None:
        ring = ConsistentHashRing(virtual_nodes=8)
        ring.add_node("s1")
        ring.add_node("s2")
        self.assertTrue(ring.remove_node("s1"))
        self.assertFalse(ring.remove_node("s1"))
        self.assertEqual(ring.all_nodes(), ["s2"])
        self.assertEqual(ring.get_preference_list("k1", 2), ["s2"])

    def test_lease_acquire_conflict_and_monotonic_tokens(self) -> None:
        clock = FakeClock(10.0)
        leases = FencingLeaseTable(default_ttl=15.0, clock=clock)
        rec1 = leases.acquire("acct:1", "worker-a")
        self.assertEqual(rec1.fencing_token, 1)
        with self.assertRaises(LeaseConflictError):
            leases.acquire("acct:1", "worker-b")
        clock.advance(20.0)
        rec2 = leases.acquire("acct:1", "worker-b")
        self.assertGreater(rec2.fencing_token, rec1.fencing_token)

    def test_lease_renew_and_release_lifecycle(self) -> None:
        clock = FakeClock(50.0)
        leases = FencingLeaseTable(default_ttl=10.0, clock=clock)
        rec = leases.acquire("item:7", "w1")
        clock.advance(5.0)
        renewed = leases.renew("item:7", "w1", ttl=20.0)
        self.assertEqual(renewed.fencing_token, rec.fencing_token)
        self.assertEqual(renewed.expires_at, 75.0)
        self.assertTrue(leases.release("item:7", "w1"))
        with self.assertRaises(LeaseNotFoundError):
            leases.renew("item:7", "w1")


if __name__ == "__main__":
    unittest.main()
''',
    "tests/test_shard_and_journal.py": '''"""Baseline unit tests for ShardStore and WriteBehindJournal."""
from __future__ import annotations

import unittest

from src.cachemesh import (
    CacheEntry,
    ConsistentHashRing,
    JournalCorruptionError,
    ShardStore,
    WriteBehindJournal,
)


class FakeClock:
    """Deterministic controllable clock for unit testing."""

    def __init__(self, start: float = 0.0) -> None:
        self.now = start

    def __call__(self) -> float:
        return self.now

    def advance(self, delta: float) -> float:
        self.now += delta
        return self.now


class TestShardAndJournal(unittest.TestCase):
    def test_shard_put_get_and_lru_eviction_order(self) -> None:
        clock = FakeClock(100.0)
        shard = ShardStore("s1", max_bytes=20, clock=clock)
        e1 = CacheEntry("k1", "a" * 8, 1, 0, 100.0, 100.0, None, 8)
        e2 = CacheEntry("k2", "b" * 8, 1, 0, 100.0, 100.0, None, 8)
        shard.put_entry(e1)
        shard.put_entry(e2)
        # Touch k1 so k2 becomes least-recently-used.
        self.assertIsNotNone(shard.get("k1"))
        e3 = CacheEntry("k3", "c" * 8, 1, 0, 100.0, 100.0, None, 8)
        shard.put_entry(e3)
        self.assertIsNotNone(shard.get("k1"))
        self.assertIsNone(shard.get("k2"))
        self.assertIsNotNone(shard.get("k3"))

    def test_shard_ttl_expiry_hides_entry_after_deadline(self) -> None:
        clock = FakeClock(10.0)
        shard = ShardStore("s1", max_bytes=128, clock=clock)
        entry = CacheEntry("temp", "val", 1, 0, 10.0, 10.0, 20.0, 3)
        shard.put_entry(entry)
        self.assertEqual(shard.get("temp").value, "val")  # type: ignore[union-attr]
        clock.advance(15.0)
        self.assertIsNone(shard.get("temp"))
        self.assertEqual(shard.used_bytes, 0)

    def test_journal_jsonl_round_trip_and_corruption_detection(self) -> None:
        journal = WriteBehindJournal()
        journal.append_put("k1", {"x": 1}, 1, 2, 10.0, expires_at=50.0, size_bytes=7)
        journal.append_delete("k2", 2, 3, 12.0)
        raw = journal.to_jsonl()
        restored = WriteBehindJournal.from_jsonl(raw)
        self.assertEqual(len(restored), 2)
        self.assertEqual(restored.records[0].key, "k1")
        self.assertEqual(restored.records[1].op, "DELETE")
        with self.assertRaises(JournalCorruptionError):
            WriteBehindJournal.from_jsonl("{not-valid-json}\\n")

    def test_journal_basic_replay_populates_empty_shards(self) -> None:
        clock = FakeClock(5.0)
        ring = ConsistentHashRing(virtual_nodes=8)
        shards = {
            sid: ShardStore(sid, max_bytes=256, clock=clock)
            for sid in ("s1", "s2", "s3")
        }
        for sid in shards:
            ring.add_node(sid)
        journal = WriteBehindJournal(clock=clock)
        journal.append_put("alpha", "one", 1, 0, 5.0, size_bytes=3)
        journal.append_put("beta", "two", 1, 0, 6.0, size_bytes=3)
        summary = journal.replay(shards, ring, replication_factor=2, now=6.0)
        self.assertEqual(summary.records_processed, 2)
        self.assertEqual(summary.applied, 2)
        for sid in ring.get_preference_list("alpha", 2):
            self.assertEqual(shards[sid].get("alpha").value, "one")  # type: ignore[union-attr]


if __name__ == "__main__":
    unittest.main()
''',
    "tests/test_coordinator_and_mesh.py": '''"""Baseline unit tests for QuorumCoordinator and CacheMesh facade."""
from __future__ import annotations

import unittest

from src.cachemesh import (
    CacheMesh,
    ClusterConfig,
    QuorumNotMetError,
    StaleFencingTokenError,
)


class FakeClock:
    """Deterministic controllable clock for unit testing."""

    def __init__(self, start: float = 100.0) -> None:
        self.now = start

    def __call__(self) -> float:
        return self.now

    def advance(self, delta: float) -> float:
        self.now += delta
        return self.now


class TestCoordinatorAndMesh(unittest.TestCase):
    def _make_mesh(self, clock: FakeClock | None = None) -> CacheMesh:
        cfg = ClusterConfig(
            replication_factor=3,
            read_quorum=2,
            write_quorum=2,
            shard_max_bytes=512,
            virtual_nodes=16,
            lease_ttl=20.0,
        )
        return CacheMesh(
            config=cfg,
            shard_ids=["s1", "s2", "s3", "s4"],
            clock=clock or FakeClock(),
        )

    def test_mesh_put_get_and_delete_round_trip(self) -> None:
        mesh = self._make_mesh()
        wr = mesh.put("profile:1", {"name": "Ada"})
        self.assertEqual(wr.version, 1)
        self.assertEqual(len(wr.acked_shards), 3)

        rd = mesh.get("profile:1")
        self.assertTrue(rd.found)
        self.assertEqual(rd.value, {"name": "Ada"})
        self.assertEqual(rd.version, 1)

        dr = mesh.delete("profile:1")
        self.assertEqual(dr.version, 2)
        self.assertFalse(mesh.get("profile:1").found)

    def test_mesh_tolerates_single_unhealthy_shard_within_quorum(self) -> None:
        mesh = self._make_mesh()
        mesh.set_shard_health("s4", False)
        wr = mesh.put("session:9", "active")
        self.assertGreaterEqual(len(wr.acked_shards), 2)
        rd = mesh.get("session:9")
        self.assertTrue(rd.found)
        self.assertEqual(rd.value, "active")

    def test_mesh_raises_quorum_not_met_when_too_many_shards_down(self) -> None:
        mesh = self._make_mesh()
        for sid in ("s1", "s2", "s3"):
            mesh.set_shard_health(sid, False)
        with self.assertRaises(QuorumNotMetError):
            mesh.put("k1", "v1")
        with self.assertRaises(QuorumNotMetError):
            mesh.get("k1")

    def test_mesh_active_lease_blocks_write_without_token(self) -> None:
        clock = FakeClock(10.0)
        mesh = self._make_mesh(clock)
        lease = mesh.acquire_lease("lock:k", "owner-1")
        with self.assertRaises(StaleFencingTokenError):
            mesh.put("lock:k", "bad")
        wr = mesh.put("lock:k", "good", fencing_token=lease.fencing_token)
        self.assertEqual(wr.fencing_token, lease.fencing_token)

    def test_mesh_stats_and_metrics_snapshot(self) -> None:
        mesh = self._make_mesh()
        mesh.put("m1", "v1")
        mesh.put("m2", "v2", pinned=True)
        mesh.delete("m1")
        snap = mesh.metrics()
        self.assertEqual(snap.puts, 2)
        self.assertEqual(snap.deletes, 1)
        stats = mesh.cluster_stats()
        self.assertEqual(len(stats["healthy_shards"]), 4)
        self.assertEqual(stats["journal_records"], 3)


if __name__ == "__main__":
    unittest.main()
''',
}


def materialize(target_dir: Path) -> None:
    """Create the repository files and initialize a clean baseline git commit."""
    target_dir.mkdir(parents=True, exist_ok=True)
    for rel_path, content in FILES.items():
        full_path = target_dir / rel_path
        full_path.parent.mkdir(parents=True, exist_ok=True)
        full_path.write_text(content, encoding="utf-8")

    env = os.environ.copy()
    env.setdefault("GIT_AUTHOR_NAME", "Benchmark Setup")
    env.setdefault("GIT_AUTHOR_EMAIL", "setup@example.invalid")
    env.setdefault("GIT_COMMITTER_NAME", "Benchmark Setup")
    env.setdefault("GIT_COMMITTER_EMAIL", "setup@example.invalid")

    subprocess.run(["git", "init", "-q"], cwd=target_dir, check=True, env=env)
    subprocess.run(["git", "checkout", "-q", "-B", "main"], cwd=target_dir, check=True, env=env)
    subprocess.run(
        ["git", "config", "user.name", "Benchmark Setup"],
        cwd=target_dir,
        check=True,
        env=env,
    )
    subprocess.run(
        ["git", "config", "user.email", "setup@example.invalid"],
        cwd=target_dir,
        check=True,
        env=env,
    )
    subprocess.run(["git", "add", "-A"], cwd=target_dir, check=True, env=env)
    subprocess.run(
        ["git", "commit", "-q", "-m", "Initial cachemesh baseline"],
        cwd=target_dir,
        check=True,
        env=env,
    )


if __name__ == "__main__":
    if len(sys.argv) != 2:
        print(f"Usage: {sys.argv[0]} <target_dir>", file=sys.stderr)
        sys.exit(2)
    materialize(Path(sys.argv[1]).resolve())
