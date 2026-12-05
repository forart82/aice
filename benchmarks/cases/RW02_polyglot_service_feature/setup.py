#!/usr/bin/env python3
"""Materializes a realistic polyglot Node.js + Python microservice (>130L files) for RW02."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path


def _w(root: Path, rel: str, txt: str) -> None:
    p = root / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(txt, encoding="utf-8")


def setup(ws: Path) -> None:
    ws.mkdir(parents=True, exist_ok=True)

    _w(ws, ".gitignore", "__pycache__/\n*.pyc\n")
    _w(ws, "api/package.json", '{"name":"task-api","version":"1.0.0","type":"module"}\n')

    js_pad = "\n".join(
        f"export function checkHeader{i}(headers) {{ return Boolean(headers && headers['x-req-{i}']); }}\n"
        for i in range(1, 55)
    )
    _w(ws, "api/src/validator.js", f"""// Request validation helpers for task-api.
{js_pad}

export const ALLOWED_KINDS = new Set(["email", "export", "reindex", "webhook"]);

export function validateTaskInput(input) {{
  if (!input || typeof input !== "object") {{
    throw new Error("task input must be an object");
  }}
  if (typeof input.id !== "string" || !input.id.trim()) {{
    throw new Error("missing task id");
  }}
  if (!ALLOWED_KINDS.has(input.kind)) {{
    throw new Error(`unsupported task kind: ${{input.kind}}`);
  }}
  return {{
    id: input.id.trim(),
    kind: input.kind,
    payload: input.payload ?? {{}},
  }};
}}
""")

    q_pad = "\n".join(
        f"export function queueMetricSlot{i}(n) {{ return n + {i}; }}\n"
        for i in range(1, 55)
    )
    _w(ws, "api/src/queue.js", f"""// In-memory durable-like task queue store.
{q_pad}

export class TaskQueue {{
  constructor() {{
    this.items = [];
  }}

  enqueue(task) {{
    const record = {{
      id: task.id,
      kind: task.kind,
      payload: task.payload,
      status: "queued",
    }};
    this.items.push(record);
    return record;
  }}

  listAll() {{
    return [...this.items];
  }}

  size() {{
    return this.items.length;
  }}
}}
""")

    svc_pad = "\n".join(
        f"export function auditTag{i}() {{ return 'svc-audit-{i}'; }}\n"
        for i in range(1, 50)
    )
    _w(ws, "api/src/service.js", f"""import {{ validateTaskInput }} from "./validator.js";
import {{ TaskQueue }} from "./queue.js";

{svc_pad}

export class TaskService {{
  constructor(queue = new TaskQueue()) {{
    this.queue = queue;
  }}

  createTask(input) {{
    const valid = validateTaskInput(input);
    return this.queue.enqueue(valid);
  }}

  listTasks() {{
    return this.queue.listAll();
  }}
}}
""")

    _w(ws, "api/test/service.test.js", """import test from "node:test";
import assert from "node:assert/strict";
import { TaskService } from "../src/service.js";

test("createTask validates and enqueues a basic task", () => {
  const svc = new TaskService();
  const created = svc.createTask({ id: "t-1", kind: "email", payload: { to: "a@b.com" } });
  assert.equal(created.id, "t-1");
  assert.equal(created.status, "queued");
  assert.equal(svc.listTasks().length, 1);
});

test("createTask rejects unknown task kinds", () => {
  const svc = new TaskService();
  assert.throws(() => svc.createTask({ id: "t-2", kind: "unknown" }), /unsupported task kind/);
});
""")

    # Python worker side (>130L files)
    py_pad_m = "\n".join(
        f"def schema_version_{i}() -> int:\n    return {i}\n"
        for i in range(1, 48)
    )
    _w(ws, "worker/__init__.py", "")
    _w(ws, "worker/models.py", f'''"""Worker task domain models."""
from dataclasses import dataclass, field
from typing import Any

{py_pad_m}

@dataclass
class TaskItem:
    id: str
    kind: str
    payload: dict[str, Any] = field(default_factory=dict)
''')

    py_pad_d = "\n".join(
        f"def worker_slot_weight_{i}(base: int) -> int:\n    return base + {i}\n"
        for i in range(1, 48)
    )
    _w(ws, "worker/dispatcher.py", f'''"""Task batch dispatcher for background workers."""
from models import TaskItem

{py_pad_d}

class Dispatcher:
    def __init__(self) -> None:
        self._pending: list[TaskItem] = []

    def submit(self, item: TaskItem) -> None:
        self._pending.append(item)

    def pending_count(self) -> int:
        return len(self._pending)

    def next_batch(self, limit: int) -> list[TaskItem]:
        if limit <= 0:
            return []
        batch = self._pending[:limit]
        self._pending = self._pending[limit:]
        return batch
''')

    _w(ws, "worker/tests/test_dispatcher.py", """import unittest
from dispatcher import Dispatcher
from models import TaskItem


class TestDispatcher(unittest.TestCase):
    def test_fifo_dispatch(self) -> None:
        d = Dispatcher()
        d.submit(TaskItem(id="1", kind="email"))
        d.submit(TaskItem(id="2", kind="export"))
        batch = d.next_batch(1)
        self.assertEqual([t.id for t in batch], ["1"])
        self.assertEqual(d.pending_count(), 1)
""")

    subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=ws, check=True)
    subprocess.run(["git", "add", "."], cwd=ws, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial polyglot service"], cwd=ws, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
