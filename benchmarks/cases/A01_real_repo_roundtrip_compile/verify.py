#!/usr/bin/env python3
"""Tier A Oracle: 2x opaque-box AICE read -> splice roundtrip + native compiler/test verification."""
from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path


TARGET_FILES = [
    ("rust_ledger/src/model.rs", "rust"),
    ("rust_ledger/src/lib.rs", "rust"),
    ("go_router/router.go", "go"),
    ("py_scheduler/scheduler/models.py", "python"),
    ("py_scheduler/scheduler/engine.py", "python"),
    ("js_store/src/cache.js", "javascript"),
    ("cpp_metrics/stats.cpp", "cpp"),
]


def _run(cmd: list[str], cwd: Path, env: dict | None = None, stdin_text: str | None = None) -> subprocess.CompletedProcess:
    return subprocess.run(
        cmd,
        cwd=cwd,
        env=env,
        input=stdin_text,
        capture_output=True,
        text=True,
        timeout=120,
    )


AICE_HEADER_PREFIXES = ("// file: ", "// git: ", "// uses: ", "// used-by: ", "// note: ")


def _strip_aice_header(text: str) -> str:
    lines = text.splitlines()
    idx = 0
    if lines and lines[0].startswith("// file: "):
        idx = 1
        while idx < len(lines) and lines[idx].startswith(AICE_HEADER_PREFIXES):
            idx += 1
        return "\n".join(lines[idx:]).lstrip("\n") + "\n"
    return text


def _run_all_native_suites(ws: Path) -> tuple[int, int, list[str]]:
    checks = [
        ("rust_cargo_test", ["cargo", "test", "--offline"], ws / "rust_ledger"),
        ("go_test", ["go", "test", "./..."], ws / "go_router"),
        ("python_unittest", ["python3", "-m", "unittest", "discover", "-s", "tests"], ws / "py_scheduler"),
        ("node_test", ["node", "--test"], ws / "js_store"),
        (
            "cpp_compile_and_run",
            ["bash", "-lc", "g++ -std=c++17 -Wall -Werror stats.cpp test_stats.cpp -o test_stats && ./test_stats && rm -f test_stats"],
            ws / "cpp_metrics",
        ),
    ]
    passed = 0
    errors: list[str] = []
    for name, cmd, cwd in checks:
        env = dict(os.environ)
        if name == "python_unittest":
            env["PYTHONPATH"] = str(cwd)
        res = _run(cmd, cwd=cwd, env=env)
        if res.returncode == 0:
            passed += 1
        else:
            errors.append(f"{name} failed (rc={res.returncode}): {(res.stderr or res.stdout).strip()[:300]}")
    return passed, len(checks), errors


def verify(ws: Path) -> dict:
    aice_bin = os.environ.get("AICE_BIN", "aice")
    tel_path = ws.parent / "a01_gains.jsonl"
    env = dict(os.environ)
    env["AICE_TELEMETRY_PATH"] = str(tel_path)

    errors: list[str] = []
    passthrough_count = 0
    silent_corruptions = 0

    # Baseline check before AICE touches anything
    pre_ok, total_suites, pre_errs = _run_all_native_suites(ws)
    if pre_ok != total_suites:
        return {
            "oracle_passed": False,
            "compiler_ok": False,
            "tests_passed": pre_ok,
            "tests_total": total_suites,
            "rollback_ok": True,
            "silent_corruptions": 0,
            "passthrough_count": 0,
            "errors": [f"Baseline pre-check failed: {e}" for e in pre_errs],
        }

    # 2x opaque-box: default AICE read (honoring [ir:read-only] / <=0.85x emit gate + native-only write guard) + --raw -> auto-stdin native splice roundtrip
    for rel, lang in TARGET_FILES:
        orig_bytes = (ws / rel).read_bytes()
        r_ir = _run([aice_bin, "read", rel, "--full"], cwd=ws, env=env)
        if r_ir.returncode != 0:
            errors.append(f"AICE IR read {rel} failed: {r_ir.stderr.strip()[:200]}")
            silent_corruptions += 1
            continue
        first_line = r_ir.stdout.splitlines()[0] if r_ir.stdout else ""
        ir_emitted = "[ir:read-only]" in first_line
        ir_body = _strip_aice_header(r_ir.stdout)
        if not ir_body.strip():
            passthrough_count += 1
        if ir_emitted:
            # Step 22 <=0.85x IR emit gate contract: emitted IR must actually compress vs native source
            ir_len = len(ir_body.encode("utf-8"))
            max_ir_len = int(len(orig_bytes) * 0.85) + 64
            if ir_len > max_ir_len:
                errors.append(
                    f"IR emit gate violated (bloated IR > 0.85x) for {rel}: {ir_len}B > {max_ir_len}B (native={len(orig_bytes)}B)"
                )
                silent_corruptions += 1
                continue
            # Verify native-only write guard rejects emitted AICE IR payload cleanly (exit 2, disk untouched)
            rej = _run([aice_bin, "splice", rel, "--overwrite", "--force"], cwd=ws, env=env, stdin_text=ir_body)
            if rej.returncode != 2 or (ws / rel).read_bytes() != orig_bytes:
                errors.append(f"Native-only write guard failed to reject AICE IR for {rel} (rc={rej.returncode})")
                silent_corruptions += 1
                continue
        else:
            # Native passthrough under Step 22 <=0.85x emit gate: verify read fidelity + explicit IR write guard
            if ir_body.rstrip("\n") != orig_bytes.decode("utf-8").rstrip("\n"):
                errors.append(f"Native passthrough read mismatch for {rel}")
                silent_corruptions += 1
                continue
            synthetic_ir = "fn aice_guard_probe() ::= { return 0; }\n"
            rej = _run([aice_bin, "splice", rel, "--overwrite", "--force"], cwd=ws, env=env, stdin_text=synthetic_ir)
            if rej.returncode != 2 or (ws / rel).read_bytes() != orig_bytes:
                errors.append(f"Native-only write guard failed to reject synthetic AICE IR for {rel} (rc={rej.returncode})")
                silent_corruptions += 1
                continue

        for cycle in (1, 2):
            r = _run([aice_bin, "read", rel, "--raw", "--full"], cwd=ws, env=env)
            if r.returncode != 0:
                errors.append(f"Cycle {cycle} aice read --raw {rel} failed: {r.stderr.strip()[:200]}")
                silent_corruptions += 1
                break
            native_body = _strip_aice_header(r.stdout)
            s = _run(
                [aice_bin, "splice", rel, "--overwrite", "--force"],
                cwd=ws,
                env=env,
                stdin_text=native_body,
            )
            if s.returncode != 0:
                errors.append(f"Cycle {cycle} aice splice native roundtrip {rel} ({lang}) failed: {s.stderr.strip()[:240]}")
                silent_corruptions += 1
                break

    post_ok, total_suites, post_errs = _run_all_native_suites(ws)
    if post_ok != total_suites:
        silent_corruptions += (total_suites - post_ok)
        errors.extend(post_errs)

    passed = (not errors) and (post_ok == total_suites) and (silent_corruptions == 0)
    return {
        "oracle_passed": passed,
        "compiler_ok": post_ok == total_suites,
        "tests_passed": post_ok,
        "tests_total": total_suites,
        "rollback_ok": True,
        "silent_corruptions": silent_corruptions,
        "passthrough_count": passthrough_count,
        "errors": errors,
    }


if __name__ == "__main__":
    res = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(res))
    sys.exit(0 if res["oracle_passed"] else 1)
