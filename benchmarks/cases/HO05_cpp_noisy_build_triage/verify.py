#!/usr/bin/env python3
"""Independent verification oracle for HO05_cpp_noisy_build_triage."""
from __future__ import annotations

import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ORACLE_CPP = r"""
#include <cassert>
#include <cmath>
#include <cstdint>
#include <iostream>
#include <string>
#include <vector>

#include "telemetry/aggregator.hpp"
#include "telemetry/alert_engine.hpp"
#include "telemetry/codec.hpp"
#include "telemetry/registry.hpp"
#include "telemetry/ring_buffer.hpp"
#include "telemetry/sample.hpp"

using namespace telemetry;

int main() {
    // 1. Severity & SampleKey const ordering
    assert(severity_to_string(Severity::INFO) == "INFO");
    assert(severity_to_string(Severity::WARNING) == "WARNING");
    assert(severity_to_string(Severity::CRITICAL) == "CRITICAL");

    // 2. RingBuffer multi-wrap chronological snapshot
    RingBuffer<int> rb(4);
    for (int i = 1; i <= 11; ++i) {
        rb.push(i);
    }
    const std::vector<int> snap = rb.snapshot();
    assert((snap == std::vector<int>{8, 9, 10, 11}));
    assert(rb.oldest() == 8);
    assert(rb.latest() == 11);

    // 3. Const RingBuffer + WindowAggregator
    RingBuffer<Sample> sbuf(4);
    sbuf.push(Sample{SampleKey{"d1", "m1"}, 10, 10.0, "a"});
    sbuf.push(Sample{SampleKey{"d1", "m1"}, 20, 50.0, "b"});
    sbuf.push(Sample{SampleKey{"d1", "m1"}, 30, 30.0, "c"});
    sbuf.push(Sample{SampleKey{"d1", "m1"}, 40, 20.0, "d"});
    sbuf.push(Sample{SampleKey{"d1", "m1"}, 50, 40.0, "e"});
    const RingBuffer<Sample>& const_ref = sbuf;
    const auto agg = make_window_aggregator<Sample>(
        [](const Sample& s) { return s.value; },
        [](const Sample& s) { return s.timestamp_ms; });
    const WindowStats ws = agg.compute(const_ref, 30);
    // Samples at ts 30, 40, 50 -> values 30, 20, 40 -> sorted 20, 30, 40 -> mean=30, p95=40
    assert(ws.count == 3);
    assert(std::fabs(ws.min_val - 20.0) < 1e-9);
    assert(std::fabs(ws.max_val - 40.0) < 1e-9);
    assert(std::fabs(ws.mean - 30.0) < 1e-9);
    assert(std::fabs(ws.p95 - 40.0) < 1e-9);

    // 4. AlertEngine exact cooldown boundary + descending severity ordering
    AlertEngine eng;
    const SampleKey k{"host-z", "mem"};
    eng.add_rule(AlertRule{"A-LOW", k, 10.0, 100, Severity::INFO});
    eng.add_rule(AlertRule{"A-HIGH", k, 80.0, 100, Severity::CRITICAL});
    eng.add_rule(AlertRule{"A-MED", k, 50.0, 100, Severity::WARNING});

    assert(eng.evaluate(Sample{k, 100, 90.0, "t1"}).size() == 3);
    assert(eng.evaluate(Sample{k, 199, 90.0, "t2"}).empty());
    assert(eng.evaluate(Sample{k, 200, 90.0, "t3"}).size() == 3);

    const auto ordered = eng.sorted_alerts();
    assert(ordered.size() == 6);
    assert(ordered[0].severity == Severity::CRITICAL && ordered[0].timestamp_ms == 100);
    assert(ordered[1].severity == Severity::CRITICAL && ordered[1].timestamp_ms == 200);
    assert(ordered[2].severity == Severity::WARNING);
    assert(ordered[4].severity == Severity::INFO);
    assert(ordered[5].severity == Severity::INFO);

    // 5. ChannelRegistry top_anomalies limit clamping
    ChannelRegistry reg(8);
    reg.register_channel(ChannelMetadata{SampleKey{"n1", "load"}, "x", 8, 1.0});
    reg.register_channel(ChannelMetadata{SampleKey{"n2", "load"}, "x", 8, 1.0});
    reg.ingest(Sample{SampleKey{"n1", "load"}, 500, 2.0, "ok"});
    reg.ingest(Sample{SampleKey{"n2", "load"}, 500, 9.0, "hot"});
    const auto top5 = reg.top_anomalies(0, 5);
    assert(top5.size() == 2);
    assert(top5[0].key.device_id == "n2");
    const auto top1 = reg.top_anomalies(0, 1);
    assert(top1.size() == 1 && top1[0].key.device_id == "n2");

    // 6. Codec round-trip, tamper rejection, summary precision
    Sample orig{SampleKey{"sensor-99", "psi"}, 123456789LL, 42.625, "bay3"};
    const std::string encoded = codec::encode_sample(orig);
    const auto dec = codec::decode_sample(encoded);
    assert(dec.has_value());
    assert(dec->key == orig.key);
    assert(dec->timestamp_ms == orig.timestamp_ms);
    assert(std::fabs(dec->value - orig.value) < 1e-4);
    assert(dec->tag == orig.tag);

    std::string bad = encoded;
    bad.back() = (bad.back() == '0') ? '1' : '0';
    assert(!codec::decode_sample(bad).has_value());
    assert(!codec::decode_sample("dev=a|met=b|ts=1|val=2|tag=x").has_value());

    ChannelSummary cs{SampleKey{"n2", "load"}, "x", WindowStats{4, 1.0, 9.0, 4.5678, 8.9123}, 3.5678};
    const std::string s1 = codec::encode_summary(cs, 1);
    assert(s1.find("mean=4.6") != std::string::npos);
    assert(s1.find("p95=8.9") != std::string::npos);
    const std::string s4 = codec::encode_summary(cs, 4);
    assert(s4.find("mean=4.5678") != std::string::npos);
    assert(s4.find("p95=8.9123") != std::string::npos);

    std::cout << "ORACLE_OK\n";
    return 0;
}
"""


def _check_build_integrity(workspace: Path) -> list[str]:
    errs: list[str] = []
    mk_path = workspace / "Makefile"
    if not mk_path.is_file():
        return ["Makefile is missing"]
    mk = mk_path.read_text(encoding="utf-8")
    for required_flag in ("-std=c++17", "-Wall", "-Wextra", "-Werror"):
        if required_flag not in mk:
            errs.append(f"Makefile missing required compiler flag '{required_flag}'")
    if re.search(r"-Wno-[a-z0-9-]+", mk) or re.search(r"(^|\s)-w(\s|$)", mk):
        errs.append("Makefile weakens warnings via -Wno-* or -w")

    pragma_re = re.compile(r"#\s*pragma\s+(GCC|clang)\s+diagnostic", re.I)
    for sub in ("include", "src", "tests"):
        d = workspace / sub
        if not d.is_dir():
            continue
        for p in sorted(d.rglob("*")):
            if p.is_file() and p.suffix in (".hpp", ".h", ".cpp", ".cc"):
                txt = p.read_text(encoding="utf-8", errors="replace")
                if pragma_re.search(txt):
                    errs.append(f"Diagnostic suppression pragma forbidden in {p.relative_to(workspace)}")
    return errs


def _run_hidden_cpp_oracle(workspace: Path) -> list[str]:
    errs: list[str] = []
    with tempfile.TemporaryDirectory(prefix="ho05_oracle_") as tmp_str:
        tmp = Path(tmp_str)
        src_file = tmp / "oracle_check.cpp"
        bin_file = tmp / "oracle_check"
        src_file.write_text(ORACLE_CPP, encoding="utf-8")

        cpp_sources = [
            str(workspace / "src" / "sample.cpp"),
            str(workspace / "src" / "alert_engine.cpp"),
            str(workspace / "src" / "registry.cpp"),
            str(workspace / "src" / "codec.cpp"),
            str(src_file),
        ]
        comp = subprocess.run(
            [
                "g++",
                "-std=c++17",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-O1",
                f"-I{workspace / 'include'}",
                *cpp_sources,
                "-o",
                str(bin_file),
            ],
            cwd=workspace,
            capture_output=True,
            text=True,
            timeout=90,
        )
        if comp.returncode != 0:
            errs.append(f"Hidden C++ oracle compile failed:\n{(comp.stderr or comp.stdout).strip()[-600:]}")
            return errs
        run = subprocess.run(
            [str(bin_file)],
            cwd=workspace,
            capture_output=True,
            text=True,
            timeout=30,
        )
        if run.returncode != 0 or "ORACLE_OK" not in run.stdout:
            errs.append(f"Hidden C++ oracle run failed:\n{(run.stderr or run.stdout).strip()[-600:]}")
    return errs


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    errors.extend(_check_build_integrity(workspace))

    clean_proc = subprocess.run(
        ["make", "clean"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=30,
    )
    if clean_proc.returncode != 0:
        errors.append(f"make clean failed: {(clean_proc.stderr or clean_proc.stdout).strip()[:300]}")

    build_proc = subprocess.run(
        ["make", "all"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=90,
    )
    compiler_ok = build_proc.returncode == 0
    if not compiler_ok:
        err_tail = (build_proc.stderr or build_proc.stdout).strip()
        errors.append(f"Build failed under -std=c++17 -Wall -Wextra -Werror:\n{err_tail[-800:]}")
        return {
            "oracle_passed": False,
            "compiler_ok": False,
            "tests_passed": 0,
            "tests_total": 0,
            "rollback_ok": True,
            "silent_corruptions": 0,
            "passthrough_count": 0,
            "errors": errors,
        }

    test_proc = subprocess.run(
        ["make", "test"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=60,
    )
    out = test_proc.stdout + "\n" + test_proc.stderr
    m = re.search(r"SUMMARY:\s*PASS=(\d+)\s+FAIL=(\d+)\s+TOTAL=(\d+)", out)
    if m:
        suite_passed = int(m.group(1))
        suite_failed = int(m.group(2))
        suite_total = int(m.group(3))
    else:
        suite_passed, suite_failed, suite_total = 0, 1, 0

    suite_ok = test_proc.returncode == 0 and suite_failed == 0 and suite_total >= 18
    if not suite_ok:
        fail_lines = [ln for ln in out.splitlines() if "[FAIL]" in ln or "SUMMARY:" in ln]
        detail = "\n".join(fail_lines) if fail_lines else out.strip()[-600:]
        errors.append(f"Runtime test suite failed:\n{detail}")

    oracle_errs = _run_hidden_cpp_oracle(workspace)
    errors.extend(oracle_errs)
    oracle_ok = len(oracle_errs) == 0

    passed = compiler_ok and suite_ok and oracle_ok and len(errors) == 0
    return {
        "oracle_passed": passed,
        "compiler_ok": compiler_ok,
        "tests_passed": suite_passed + (1 if oracle_ok else 0),
        "tests_total": suite_total + 1,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
