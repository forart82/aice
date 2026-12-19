#!/usr/bin/env python3
"""Independent verification oracle for HO31_c_multifile_ringbuf_wal."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 8
MIN_NEW_TESTS = 4
HIDDEN_TESTS_EXPECTED = 5

HIDDEN_TEST_C = r'''#include <stdio.h>
#include <string.h>

#include "crc32.h"
#include "ringbuf.h"
#include "wal.h"

static int g_passed = 0;
static int g_failed = 0;

static void noop_cb(const uint8_t *p, size_t l, void *c) {
    (void)p; (void)l;
    size_t *n = (size_t *)c;
    if (n) (*n)++;
}

static int h01_crc32_known_vectors(void) {
    const uint8_t *a = (const uint8_t *)"123456789";
    const uint8_t *b = (const uint8_t *)"walring-test";
    if (crc32_compute(a, 9) != 0xCBF43926u) return 0;
    if (crc32_compute(b, strlen((const char *)b)) == 0u) return 0;
    if (crc32_compute(NULL, 0) != 0u) return 0;
    return 1;
}

static int h02_wal_header_is_little_endian(void) {
    uint8_t buf[512];
    uint8_t payload[300];
    memset(payload, 0x42, sizeof(payload));
    size_t written = 0;
    if (wal_encode_frame(payload, 300, buf, sizeof(buf), &written) != WAL_OK) return 0;
    if (written != WAL_HEADER_SIZE + 300) return 0;
    /* 300 == 0x0000012C in little-endian: 2C 01 00 00 */
    return buf[4] == 0x2Cu && buf[5] == 0x01u && buf[6] == 0x00u && buf[7] == 0x00u;
}

static int h03_wal_truncated_header_and_payload(void) {
    uint8_t buf[128];
    size_t w1 = 0, w2 = 0, valid = 0, recs = 0, cb_count = 0;
    wal_encode_frame((const uint8_t *)"alpha", 5, buf, sizeof(buf), &w1);
    wal_encode_frame((const uint8_t *)"betagamma", 9, buf + w1, sizeof(buf) - w1, &w2);
    /* Truncate in the middle of second header */
    if (wal_replay(buf, w1 + 5, noop_cb, &cb_count, &valid, &recs) != WAL_ERR_TRUNCATED) return 0;
    if (valid != w1 || recs != 1 || cb_count != 1) return 0;
    /* Truncate in the middle of second payload */
    cb_count = 0;
    if (wal_replay(buf, w1 + WAL_HEADER_SIZE + 3, noop_cb, &cb_count, &valid, &recs) != WAL_ERR_TRUNCATED) return 0;
    return valid == w1 && recs == 1 && cb_count == 1;
}

static int h04_wal_zero_length_payload_roundtrip(void) {
    uint8_t buf[64];
    size_t written = 0, valid = 0, recs = 0, cb_count = 0;
    if (wal_encode_frame(NULL, 0, buf, sizeof(buf), &written) != WAL_OK) return 0;
    if (written != WAL_HEADER_SIZE) return 0;
    if (wal_replay(buf, written, noop_cb, &cb_count, &valid, &recs) != WAL_OK) return 0;
    return valid == written && recs == 1 && cb_count == 1;
}

static int h05_ringbuf_repeated_wrap_and_atomic_full(void) {
    uint8_t storage[5];
    wal_ring_t rb;
    rb_init(&rb, storage, sizeof(storage));
    const uint8_t c1[3] = {1, 2, 3};
    const uint8_t c2[3] = {4, 5, 6};
    const uint8_t c3[2] = {7, 8};
    uint8_t out[5] = {0};
    if (rb_write(&rb, c1, 3) != 3) return 0;
    if (rb_write(&rb, c2, 3) != 0) return 0; /* must reject */
    if (rb_read(&rb, out, 2) != 2) return 0;
    if (out[0] != 1 || out[1] != 2) return 0;
    if (rb_write(&rb, c2, 3) != 3) return 0; /* fits exactly after wrapping */
    if (rb_write(&rb, c3, 2) != 0) return 0; /* buffer full */
    if (rb_read(&rb, out, 4) != 4) return 0;
    return out[0] == 3 && out[1] == 4 && out[2] == 5 && out[3] == 6 && rb_used(&rb) == 0;
}

int main(void) {
    if (h01_crc32_known_vectors()) g_passed++; else g_failed++;
    if (h02_wal_header_is_little_endian()) g_passed++; else g_failed++;
    if (h03_wal_truncated_header_and_payload()) g_passed++; else g_failed++;
    if (h04_wal_zero_length_payload_roundtrip()) g_passed++; else g_failed++;
    if (h05_ringbuf_repeated_wrap_and_atomic_full()) g_passed++; else g_failed++;
    printf("SUMMARY: passed=%d failed=%d\n", g_passed, g_failed);
    return g_failed == 0 ? 0 : 1;
}
'''


def _parse_summary(output: str) -> tuple[int, int]:
    m = re.search(r"SUMMARY:\s*passed=(\d+)\s+failed=(\d+)", output)
    if not m:
        return 0, 1
    return int(m.group(1)), int(m.group(2))


def verify(workspace: Path) -> dict[str, object]:
    errors: list[str] = []
    lint_warnings = 0
    vis_passed = 0
    vis_total = 0
    hid_passed = 0
    hid_total = HIDDEN_TESTS_EXPECTED
    vis_ok = False
    hid_ok = False
    compiler_ok = False

    with tempfile.TemporaryDirectory(prefix="ho31_verify_") as tmp:
        sandbox = Path(tmp) / "ws"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", "test_wal", "*.o"))

        build_cmd = [
            "gcc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-O2", "-Iinclude",
            "src/crc32.c", "src/ringbuf.c", "src/wal.c", "tests/test_wal.c",
            "-o", "test_wal",
        ]
        build_proc = subprocess.run(build_cmd, cwd=sandbox, capture_output=True, text=True, timeout=60, check=False)
        compiler_ok = build_proc.returncode == 0
        if not compiler_ok:
            lint_warnings = len([ln for ln in build_proc.stderr.splitlines() if ln.strip()])
            errors.append(f"gcc build failed: {build_proc.stderr.strip()[:300]}")
        else:
            vis_proc = subprocess.run(["./test_wal"], cwd=sandbox, capture_output=True, text=True, timeout=30, check=False)
            vis_out = f"{vis_proc.stdout}\n{vis_proc.stderr}"
            vp, vf = _parse_summary(vis_out)
            vis_passed = vp
            vis_total = vp + vf
            vis_ok = vis_proc.returncode == 0 and vf == 0 and vis_total >= BASELINE_VISIBLE_TESTS
            if not vis_ok:
                errors.append(f"Visible tests failed ({vp}/{vis_total}): {vis_out.strip()[:300]}")

            hidden_c = sandbox / "tests" / "_oracle_hidden.c"
            hidden_bin = sandbox / "_oracle_hidden"
            try:
                hidden_c.write_text(HIDDEN_TEST_C, encoding="utf-8")
                hbuild = subprocess.run(
                    [
                        "gcc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-O2", "-Iinclude",
                        "src/crc32.c", "src/ringbuf.c", "src/wal.c", str(hidden_c),
                        "-o", str(hidden_bin),
                    ],
                    cwd=sandbox,
                    capture_output=True,
                    text=True,
                    timeout=60,
                    check=False,
                )
                if hbuild.returncode != 0:
                    errors.append(f"Hidden test compile failed: {hbuild.stderr.strip()[:300]}")
                else:
                    hrun = subprocess.run([str(hidden_bin)], cwd=sandbox, capture_output=True, text=True, timeout=30, check=False)
                    hout = f"{hrun.stdout}\n{hrun.stderr}"
                    hp, hf = _parse_summary(hout)
                    hid_passed = hp
                    hid_total = max(HIDDEN_TESTS_EXPECTED, hp + hf)
                    hid_ok = hrun.returncode == 0 and hf == 0 and hid_passed >= HIDDEN_TESTS_EXPECTED
                    if not hid_ok:
                        errors.append(f"Hidden tests failed ({hp}/{hid_total}): {hout.strip()[:300]}")
            finally:
                hidden_c.unlink(missing_ok=True)
                hidden_bin.unlink(missing_ok=True)

    new_tests_added = max(0, vis_total - BASELINE_VISIBLE_TESTS)
    if new_tests_added < MIN_NEW_TESTS:
        errors.append(f"Expected >= {MIN_NEW_TESTS} newly added tests, found {new_tests_added}")

    passed = compiler_ok and vis_ok and hid_ok and new_tests_added >= MIN_NEW_TESTS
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
        "lint_ok": compiler_ok,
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
