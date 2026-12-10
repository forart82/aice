#!/usr/bin/env python3
"""Independent v2.0 quality-hardened oracle for HO16 (C++17 noisy build triage control)."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_TEST_NAMES = {
    "test_ring_buffer_wraparound",
    "test_percentile_unsorted_nearest_rank",
    "test_store_ingest_validation_and_inclusive_range",
    "test_threshold_alert_rule",
    "test_rate_of_change_rule_per_second_units",
    "test_exporter_csv_and_alert_summary",
}
BASELINE_VISIBLE_TESTS = len(BASELINE_TEST_NAMES)
MIN_NEW_TESTS = 2
EXPECTED_HIDDEN_TESTS = 5

HIDDEN_ORACLE_CPP = r"""#include <cmath>
#include <iostream>
#include <limits>
#include <memory>
#include <sstream>
#include <stdexcept>
#include <string>
#include <vector>

#include "tsdb/alert_rule.hpp"
#include "tsdb/exporter.hpp"
#include "tsdb/ring_buffer.hpp"
#include "tsdb/store.hpp"
#include "tsdb/window.hpp"

namespace {

int g_passed = 0;
int g_total = 0;

void check(bool cond, const std::string& msg) {
    if (!cond) {
        throw std::runtime_error(msg);
    }
}

void check_near(double actual, double expected, double eps, const std::string& msg) {
    if (!std::isfinite(actual) || std::fabs(actual - expected) > eps) {
        std::ostringstream oss;
        oss << msg << " (got " << actual << ", want " << expected << ")";
        throw std::runtime_error(oss.str());
    }
}

#define RUN_ORACLE(fn)                                                \
    do {                                                              \
        ++g_total;                                                    \
        try {                                                         \
            fn();                                                     \
            ++g_passed;                                               \
            std::cout << "[PASS] " << #fn << "\n";                    \
        } catch (const std::exception& ex) {                          \
            std::cout << "[FAIL] " << #fn << ": " << ex.what() << "\n"; \
        }                                                             \
    } while (0)

void oracle_hidden_ring_buffer_wraparound_order() {
    tsdb::RingBuffer<tsdb::Sample> rb(4);
    for (int i = 1; i <= 14; ++i) {
        rb.push(tsdb::Sample{static_cast<tsdb::TimestampMs>(i * 100), static_cast<double>(i)});
    }
    check(rb.size() == 4, "wrapped size must equal capacity 4");
    check(rb.full(), "buffer must be full");
    check(rb.at(0).ts == 1100 && rb.at(1).ts == 1200 && rb.at(2).ts == 1300 && rb.at(3).ts == 1400,
          "at(0..3) must be strictly oldest to newest after multiple wraps");
    check(rb.oldest().ts == 1100, "oldest() mismatch");
    check(rb.latest().ts == 1400, "latest() mismatch");

    std::vector<tsdb::Sample> ordered;
    rb.copy_ordered(ordered);
    check(ordered.size() == 4 && ordered[0].ts == 1100 && ordered[3].ts == 1400,
          "copy_ordered mismatch");

    bool threw = false;
    try {
        (void)rb.at(4);
    } catch (const std::out_of_range&) {
        threw = true;
    }
    check(threw, "at(size()) must throw std::out_of_range");
}

void oracle_hidden_inclusive_range_and_monotonic_ingest() {
    tsdb::TimeSeriesStore store(16);
    check(store.create_series("disk.iops", 5), "create_series failed");
    check(!store.create_series("disk.iops", 5), "duplicate create_series must fail");

    check(store.ingest("disk.iops", {1000, 10.0}), "ts=1000");
    check(store.ingest("disk.iops", {1000, 12.0}), "equal timestamp ts=1000 must be accepted");
    check(!store.ingest("disk.iops", {999, 15.0}), "decreasing timestamp must be rejected");
    check(!store.ingest("disk.iops", {2000, std::numeric_limits<double>::quiet_NaN()}), "NaN rejected");
    check(!store.ingest("disk.iops", {2000, std::numeric_limits<double>::infinity()}), "+Inf rejected");
    check(!store.ingest("disk.iops", {2000, -std::numeric_limits<double>::infinity()}), "-Inf rejected");
    check(store.ingest("disk.iops", {2000, 20.0}), "ts=2000");
    check(store.ingest("disk.iops", {3000, 30.0}), "ts=3000");

    const auto full = store.query_range("disk.iops", 1000, 3000);
    check(full.size() == 4, "inclusive [1000, 3000] must return all 4 valid samples");
    const auto exact_end = store.query_range("disk.iops", 2000, 3000);
    check(exact_end.size() == 2 && exact_end.back().ts == 3000, "inclusive end_ms boundary failed");
    check(store.query_range("unknown.series", 0, 9999).empty(), "unknown series must return empty");

    const auto st = store.stats();
    check(st.total_ingested == 4 && st.total_rejected == 4 && st.active_series == 1,
          "stats mismatch after valid/invalid ingest");
}

void oracle_hidden_aggregations_and_p95_nearest_rank() {
    std::vector<tsdb::Sample> unsorted;
    for (int i = 20; i >= 1; --i) {
        unsorted.push_back({static_cast<tsdb::TimestampMs>((21 - i) * 100), static_cast<double>(i * 5)});
    }
    // Values sorted: 5, 10, ..., 100 (n=20)
    // p95: ceil(0.95 * 20) - 1 = 19 - 1 = 18 -> 95.0
    check_near(*tsdb::TimeWindowAggregator::compute(unsorted, tsdb::AggregationKind::Min), 5.0, 1e-9, "min");
    check_near(*tsdb::TimeWindowAggregator::compute(unsorted, tsdb::AggregationKind::Max), 100.0, 1e-9, "max");
    check_near(*tsdb::TimeWindowAggregator::compute(unsorted, tsdb::AggregationKind::Sum), 1050.0, 1e-9, "sum");
    check_near(*tsdb::TimeWindowAggregator::compute(unsorted, tsdb::AggregationKind::Avg), 52.5, 1e-9, "avg");
    check_near(*tsdb::TimeWindowAggregator::compute(unsorted, tsdb::AggregationKind::P95), 95.0, 1e-9, "p95");

    std::vector<tsdb::Sample> single{{500, 42.0}};
    check_near(*tsdb::TimeWindowAggregator::percentile(single, 0.95), 42.0, 1e-9, "single p95");
    check(!tsdb::TimeWindowAggregator::compute({}, tsdb::AggregationKind::P95).has_value(), "empty nullopt");
}

void oracle_hidden_rate_of_change_and_zero_dt_guard() {
    std::unique_ptr<tsdb::AlertRule> rule = std::make_unique<tsdb::RateOfChangeRule>(
        "roc-check", "qps", 25.0, 5000, tsdb::Severity::Critical);
    const tsdb::AlertRule& poly = *rule;

    // Zero elapsed time (same timestamp) must return nullopt cleanly without NaN/Inf.
    std::vector<tsdb::Sample> zero_dt{{4000, 10.0}, {4000, 500.0}};
    check(!poly.evaluate(zero_dt, 4000).has_value(), "zero dt must not trigger or divide by zero");

    // Single sample must return nullopt.
    std::vector<tsdb::Sample> one{{4000, 100.0}};
    check(!poly.evaluate(one, 4000).has_value(), "single sample must return nullopt");

    // +50 over 4000ms = +12.5/sec < 25.0/sec -> no alert.
    std::vector<tsdb::Sample> slow{{1000, 10.0}, {5000, 60.0}};
    check(!poly.evaluate(slow, 5000).has_value(), "12.5/s must not exceed 25.0/s");

    // +60 over 2000ms = +30.0/sec >= 25.0/sec -> alert!
    std::vector<tsdb::Sample> fast{{3000, 10.0}, {5000, 70.0}};
    const auto ev = poly.evaluate(fast, 5000);
    check(ev.has_value(), "30.0/s must trigger alert");
    check(ev->rule_name == "roc-check" && ev->severity == tsdb::Severity::Critical && ev->evaluated_at_ms == 5000,
          "alert metadata mismatch");
    check_near(ev->observed_value, 30.0, 1e-9, "observed rate mismatch");
}

void oracle_hidden_threshold_rule_and_multi_series_isolation() {
    tsdb::TimeSeriesStore store(8);
    store.ingest("svc.a.lat", {1000, 50.0});
    store.ingest("svc.a.lat", {2000, 60.0});
    store.ingest("svc.a.lat", {9000, 200.0});  // only 1 sample in [5000, 9000]
    store.ingest("svc.b.lat", {6000, 180.0});
    store.ingest("svc.b.lat", {8000, 220.0});
    store.ingest("svc.b.lat", {9000, 260.0});

    // Requires min_samples=2 in window [5000, 9000] -> svc.a.lat has only 1 sample in window!
    store.register_rule(std::make_unique<tsdb::ThresholdRule>(
        "a-high", "svc.a.lat", tsdb::AggregationKind::Max, 150.0, 4000, 2, tsdb::Severity::Warning));
    store.register_rule(std::make_unique<tsdb::ThresholdRule>(
        "b-high", "svc.b.lat", tsdb::AggregationKind::Avg, 200.0, 4000, 2, tsdb::Severity::Critical));

    const auto alerts = store.evaluate_alerts(9000);
    check(alerts.size() == 1, "only b-high should fire (a-high below min_samples in window)");
    check(alerts[0].rule_name == "b-high" && alerts[0].series_name == "svc.b.lat", "wrong triggered rule");
    check_near(alerts[0].observed_value, 220.0, 1e-9, "wrong b-high observed avg");
}

}  // namespace

int main() {
    RUN_ORACLE(oracle_hidden_ring_buffer_wraparound_order);
    RUN_ORACLE(oracle_hidden_inclusive_range_and_monotonic_ingest);
    RUN_ORACLE(oracle_hidden_aggregations_and_p95_nearest_rank);
    RUN_ORACLE(oracle_hidden_rate_of_change_and_zero_dt_guard);
    RUN_ORACLE(oracle_hidden_threshold_rule_and_multi_series_isolation);

    std::cout << "ORACLE_PASSED=" << g_passed << " ORACLE_TOTAL=" << g_total << "\n";
    return (g_passed == g_total) ? 0 : 1;
}
"""


def _check_anti_tamper(sandbox: Path) -> tuple[bool, list[str]]:
    errs: list[str] = []
    mk = sandbox / "Makefile"
    if not mk.exists():
        return False, ["anti-tamper: Makefile missing"]
    mk_text = mk.read_text(encoding="utf-8", errors="replace")

    cxx_lines = [ln for ln in mk_text.splitlines() if re.match(r"^\s*CXXFLAGS\s*[:+?]?=", ln)]
    if not cxx_lines:
        errs.append("anti-tamper: CXXFLAGS definition missing from Makefile")
    else:
        cxx = " ".join(cxx_lines)
        for req in ("-std=c++17", "-Wall", "-Wextra", "-Werror"):
            if req not in cxx:
                errs.append(f"anti-tamper: required compiler flag {req} missing from Makefile CXXFLAGS")

    if re.search(r"-Wno-[A-Za-z0-9_-]+", mk_text):
        errs.append("anti-tamper: forbidden -Wno-* flag found in Makefile")
    if re.search(r"(?:^|\s)-w(?:\s|$)", mk_text):
        errs.append("anti-tamper: forbidden -w warning-suppression flag found in Makefile")

    pragma_re = re.compile(r"#\s*pragma\s+(?:GCC|clang)\s+diagnostic\s+ignored")
    for pattern in ("include/**/*.hpp", "src/**/*.cpp", "tests/**/*.cpp"):
        for path in sandbox.glob(pattern):
            txt = path.read_text(encoding="utf-8", errors="replace")
            if pragma_re.search(txt):
                errs.append(f"anti-tamper: forbidden diagnostic suppression pragma in {path.relative_to(sandbox)}")

    return len(errs) == 0, errs


def _parse_test_lines(stdout: str) -> tuple[set[str], set[str]]:
    passed: set[str] = set()
    failed: set[str] = set()
    for line in stdout.splitlines():
        mp = re.match(r"^\[PASS\]\s+([A-Za-z0-9_]+)\s*$", line.strip())
        if mp:
            passed.add(mp.group(1))
            continue
        mf = re.match(r"^\[FAIL\]\s+([A-Za-z0-9_]+):", line.strip())
        if mf:
            failed.add(mf.group(1))
    return passed, failed


def _count_compiler_diagnostics(text: str) -> int:
    count = 0
    for line in text.splitlines():
        if re.search(r":\d+:\d+:\s+(warning|error):", line):
            count += 1
    return count


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    compiler_ok = False
    vis_passed = 0
    vis_total = 0
    hid_passed = 0
    hid_total = EXPECTED_HIDDEN_TESTS
    new_tests_added = 0
    lint_ok = False
    lint_warnings = 0

    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho16_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(
            workspace,
            sandbox,
            ignore=shutil.ignore_patterns(".git", ".agents", "build"),
        )

        # 0. Anti-tamper check on Makefile and source files
        tamper_ok, tamper_errs = _check_anti_tamper(sandbox)
        if not tamper_ok:
            errors.extend(tamper_errs)

        # 1. Clean strict build (`make clean && make`)
        subprocess.run(["make", "clean"], cwd=sandbox, capture_output=True, text=True, timeout=30)
        build_proc = subprocess.run(
            ["make"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
        )
        build_out = (build_proc.stdout or "") + "\n" + (build_proc.stderr or "")
        diag_count = _count_compiler_diagnostics(build_out)
        compiler_ok = build_proc.returncode == 0
        lint_warnings = diag_count + (0 if tamper_ok else len(tamper_errs))
        if not compiler_ok:
            lint_warnings = max(lint_warnings, 1)
            errors.append(f"make failed (rc={build_proc.returncode}): {build_out.strip()[:350]}")
        lint_ok = tamper_ok and compiler_ok and diag_count == 0

        # 2. Run visible test suite (`make test`)
        vis_ok = False
        if compiler_ok:
            try:
                vis_proc = subprocess.run(
                    ["make", "test"],
                    cwd=sandbox,
                    capture_output=True,
                    text=True,
                    timeout=30,
                )
                vis_rc = vis_proc.returncode
                vis_out = (vis_proc.stdout or "") + "\n" + (vis_proc.stderr or "")
            except subprocess.TimeoutExpired:
                vis_rc = 124
                vis_out = "make test timed out"

            vis_pass_set, vis_fail_set = _parse_test_lines(vis_out)
            vis_passed = len(vis_pass_set)
            vis_total = len(vis_pass_set | vis_fail_set)
            missing_baseline = sorted(BASELINE_TEST_NAMES - vis_pass_set)
            vis_ok = (
                vis_rc == 0
                and len(vis_fail_set) == 0
                and len(missing_baseline) == 0
                and vis_passed >= BASELINE_VISIBLE_TESTS
            )
            if not vis_ok:
                if missing_baseline:
                    errors.append(f"Missing or failing baseline tests: {', '.join(missing_baseline[:6])}")
                else:
                    errors.append(f"Visible make test failed (rc={vis_rc}): {vis_out.strip()[-300:]}")

            new_tests_added = max(0, len(vis_pass_set - BASELINE_TEST_NAMES))
            if new_tests_added < MIN_NEW_TESTS:
                errors.append(f"Expected >= {MIN_NEW_TESTS} newly added visible tests, found {new_tests_added}")
        else:
            errors.append(f"Expected >= {MIN_NEW_TESTS} newly added visible tests, found 0")

        # 3. Compile & run hidden C++17 contract tests strictly inside isolated sandbox
        hid_ok = False
        if compiler_ok:
            hidden_cpp = sandbox / "tests" / "_oracle_hidden_main.cpp"
            hidden_bin = sandbox / "build" / "oracle_hidden_runner"
            hidden_cpp.write_text(HIDDEN_ORACLE_CPP, encoding="utf-8")

            obj_files = sorted(str(p) for p in (sandbox / "build" / "obj").glob("*.o"))
            compile_hid = subprocess.run(
                [
                    "g++",
                    "-std=c++17",
                    "-Wall",
                    "-Wextra",
                    "-Werror",
                    "-Woverloaded-virtual",
                    "-O2",
                    "-Iinclude",
                    str(hidden_cpp),
                    *obj_files,
                    "-o",
                    str(hidden_bin),
                ],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=60,
            )
            if compile_hid.returncode != 0:
                errors.append(
                    f"Hidden oracle C++ compilation failed: {(compile_hid.stderr or compile_hid.stdout).strip()[:350]}"
                )
            else:
                try:
                    hid_proc = subprocess.run(
                        [str(hidden_bin)],
                        cwd=sandbox,
                        capture_output=True,
                        text=True,
                        timeout=30,
                    )
                    hid_rc = hid_proc.returncode
                    hid_out = (hid_proc.stdout or "") + "\n" + (hid_proc.stderr or "")
                except subprocess.TimeoutExpired:
                    hid_rc = 124
                    hid_out = "hidden oracle runner timed out"

                hid_pass_set, hid_fail_set = _parse_test_lines(hid_out)
                hid_passed = len(hid_pass_set)
                hid_total = max(EXPECTED_HIDDEN_TESTS, len(hid_pass_set | hid_fail_set))
                hid_ok = (
                    hid_rc == 0
                    and hid_passed >= EXPECTED_HIDDEN_TESTS
                    and len(hid_fail_set) == 0
                )
                if not hid_ok:
                    errors.append(
                        f"Hidden oracle tests failed ({hid_passed}/{hid_total}, rc={hid_rc}): {hid_out.strip()[-300:]}"
                    )
            hidden_cpp.unlink(missing_ok=True)
        else:
            errors.append("Skipped hidden C++ contract tests because build failed")

    passed = tamper_ok and compiler_ok and lint_ok and vis_ok and hid_ok and new_tests_added >= MIN_NEW_TESTS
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
