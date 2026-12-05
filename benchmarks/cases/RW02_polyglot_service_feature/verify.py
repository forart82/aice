#!/usr/bin/env python3
"""Independent verification oracle for RW02: runs Node + Python tests plus hidden contract checks."""
from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path


HIDDEN_NODE_CHECK = r"""
import assert from "node:assert/strict";
import { TaskService } from "./src/service.js";
const svc = new TaskService();
const t1 = svc.createTask({ id: "a", kind: "email" });
assert.equal(t1.priority, "normal");
assert.throws(() => svc.createTask({ id: "bad", kind: "email", priority: "urgent" }), /invalid priority/i);
svc.createTask({ id: "b", kind: "export", priority: "low" });
svc.createTask({ id: "c", kind: "reindex", priority: "high" });
svc.createTask({ id: "d", kind: "webhook", priority: "critical" });
const urgent = svc.getUrgentTasks().map((t) => t.id);
assert.deepEqual(urgent, ["c", "d"]);
const atLeastNormal = svc.queue.listByPriority("normal").map((t) => t.id);
assert.deepEqual(atLeastNormal, ["a", "c", "d"]);
console.log("NODE_ORACLE_OK");
"""

HIDDEN_PY_CHECK = r"""
from models import TaskItem
from dispatcher import Dispatcher

t_def = TaskItem(id="d", kind="email")
assert t_def.priority == "normal"

raised = False
try:
    TaskItem(id="bad", kind="email", priority="urgent")
except ValueError:
    raised = True
assert raised, "TaskItem must raise ValueError on invalid priority"

d = Dispatcher()
d.submit(TaskItem(id="n1", kind="email", priority="normal"))
d.submit(TaskItem(id="h1", kind="email", priority="high"))
d.submit(TaskItem(id="l1", kind="email", priority="low"))
d.submit(TaskItem(id="c1", kind="email", priority="critical"))
d.submit(TaskItem(id="h2", kind="email", priority="high"))
d.submit(TaskItem(id="c2", kind="email", priority="critical"))

b1 = [t.id for t in d.next_batch(3)]
assert b1 == ["c1", "c2", "h1"], f"got {b1}"
b2 = [t.id for t in d.next_batch(5)]
assert b2 == ["h2", "n1", "l1"], f"got {b2}"
assert d.pending_count() == 0
print("PY_ORACLE_OK")
"""


def verify(ws: Path) -> dict:
    errors: list[str] = []
    passed = 0
    total = 4

    r_node_test = subprocess.run(["node", "--test"], cwd=ws / "api", capture_output=True, text=True, timeout=60)
    if r_node_test.returncode == 0:
        passed += 1
    else:
        errors.append(f"node --test failed: {(r_node_test.stderr or r_node_test.stdout)[-300:]}")

    r_node_oracle = subprocess.run(
        ["node", "--input-type=module", "-e", HIDDEN_NODE_CHECK],
        cwd=ws / "api",
        capture_output=True,
        text=True,
        timeout=30,
    )
    if r_node_oracle.returncode == 0 and "NODE_ORACLE_OK" in r_node_oracle.stdout:
        passed += 1
    else:
        errors.append(f"Node contract oracle failed: {(r_node_oracle.stderr or r_node_oracle.stdout)[-300:]}")

    py_env = dict(os.environ)
    py_env["PYTHONPATH"] = str(ws / "worker")
    r_py_test = subprocess.run(
        ["python3", "-m", "unittest", "discover", "-s", "tests"],
        cwd=ws / "worker",
        env=py_env,
        capture_output=True,
        text=True,
        timeout=60,
    )
    if r_py_test.returncode == 0:
        passed += 1
    else:
        errors.append(f"python unittest failed: {(r_py_test.stderr or r_py_test.stdout)[-300:]}")

    r_py_oracle = subprocess.run(
        ["python3", "-c", HIDDEN_PY_CHECK],
        cwd=ws / "worker",
        env=py_env,
        capture_output=True,
        text=True,
        timeout=30,
    )
    if r_py_oracle.returncode == 0 and "PY_ORACLE_OK" in r_py_oracle.stdout:
        passed += 1
    else:
        errors.append(f"Python contract oracle failed: {(r_py_oracle.stderr or r_py_oracle.stdout)[-300:]}")

    ok = passed == total and not errors
    return {
        "oracle_passed": ok,
        "compiler_ok": ok,
        "tests_passed": passed,
        "tests_total": total,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    res = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(res))
    sys.exit(0 if res["oracle_passed"] else 1)
