# Triage Build Errors, Warning-as-Error Failures, and Runtime Bugs in C++17 `tsdb`

This C++17 standard-library project implements a bounded time-series ring-buffer store, sliding-window aggregator, alert rule evaluator, and CSV/text report exporter under `include/tsdb/` and `src/`, with a standalone test suite in `tests/test_main.cpp`.

The project currently fails to compile under the repository `Makefile` (`-std=c++17 -Wall -Wextra -Werror -Woverloaded-virtual`) due to template instantiation errors, warning-as-error violations, and a broken virtual override signature, and once compiled, several runtime contracts fail.

**Important:** Do **not** modify `Makefile`, weaken compiler flags, or add `#pragma GCC diagnostic ignored` / `#pragma clang diagnostic ignored` suppressions anywhere in the codebase.

## Required Behavioral Contracts

### 1. Bounded Ring Buffer (`include/tsdb/ring_buffer.hpp`)
- `RingBuffer<T>` stores up to `capacity()` items in FIFO wraparound order.
- `at(std::size_t idx)` indexes from oldest (`0`) to newest (`size() - 1`) both before and after wraparound; out-of-range `idx >= size()` throws `std::out_of_range`.
- `latest()` returns the most recently pushed item (throwing `std::out_of_range` when empty).
- `copy_ordered(std::vector<T>& out) const` clears `out` and appends all elements from oldest to newest.
- Constructor member initializer list and loop index types must compile cleanly with zero `-Wall -Wextra -Werror` warnings.

### 2. Window Aggregations & Nearest-Rank Percentile (`include/tsdb/window.hpp`, `src/window.cpp`)
- `TimeWindowAggregator::compute(samples, kind)` returns `std::nullopt` on empty `samples`; otherwise returns exact `Min`, `Max`, `Sum`, `Avg`, or `P95` (calling `percentile(samples, 0.95)`).
- `TimeWindowAggregator::percentile(samples, p)` returns `std::nullopt` on empty `samples`. Otherwise, it sorts a copy of the sample values in ascending order (`n = values.size()`):
  - If `p <= 0.0`, return `values.front()`.
  - If `p >= 1.0`, return `values.back()`.
  - Otherwise, compute nearest-rank index `rank = static_cast<std::size_t>(std::ceil(p * static_cast<double>(n)))` and return `values[idx]` where `idx = std::clamp(rank > 0 ? rank - 1 : 0, size_t{0}, n - 1)`.
- `TimeWindowAggregator::slice_window(samples, start_ms, end_ms)` returns all samples with `start_ms <= s.ts && s.ts <= end_ms` (inclusive on both ends), preserving order.

### 3. Metric Series & Store (`include/tsdb/store.hpp`, `src/store.cpp`)
- `MetricSeries::append(sample)`:
  - Rejects non-finite values (`!std::isfinite(sample.value)`, i.e., `NaN`, `+Inf`, `-Inf`) by returning `false` without inserting.
  - Rejects out-of-order timestamps strictly earlier than the latest ingested sample (`sample.ts < latest.ts`) by returning `false` without inserting. Equal timestamps (`sample.ts == latest.ts`) MUST be accepted.
  - Returns `true` when accepted.
- `MetricSeries::range(start_ms, end_ms)` and `TimeSeriesStore::query_range(name, start_ms, end_ms)` return samples within the **inclusive** interval `[start_ms, end_ms]`. Unknown series names return an empty vector.
- `TimeSeriesStore::ingest(name, sample)` auto-creates the series with `default_capacity_` if absent, increments `total_ingested` on acceptance or `total_rejected` on rejection, and returns the acceptance boolean.
- `TimeSeriesStore::aggregate(name, kind, start_ms, end_ms)` returns `std::nullopt` for unknown series or empty ranges, and the computed aggregation otherwise.

### 4. Polymorphic Alert Rules (`include/tsdb/alert_rule.hpp`, `src/alert_rule.cpp`)
- Both `ThresholdRule` and `RateOfChangeRule` must properly override `AlertRule::evaluate(const std::vector<Sample>& window_samples, TimestampMs now_ms) const` (`const override`) so polymorphic dispatch through `const AlertRule&` / `std::unique_ptr<AlertRule>` compiles and executes cleanly.
- `ThresholdRule::evaluate`: if `window_samples.size() < min_samples`, return `std::nullopt`. Compute `TimeWindowAggregator::compute(window_samples, agg)`; if `value >= threshold`, return an `AlertEvent` with `evaluated_at_ms = now_ms` and `observed_value = value`.
- `RateOfChangeRule::evaluate`: requires at least 2 samples in `window_samples`. Let `first = window_samples.front()` and `last = window_samples.back()`.
  - If `last.ts <= first.ts` (zero or non-positive elapsed time), MUST safely return `std::nullopt` (no division by zero, NaN, or Inf).
  - Compute rate of change in **value per second**: `dt_sec = static_cast<double>(last.ts - first.ts) / 1000.0`, `rate = (last.value - first.value) / dt_sec`.
  - If `rate >= max_rate_per_sec`, return an `AlertEvent` with `evaluated_at_ms = now_ms` and `observed_value = rate`; otherwise `std::nullopt`.
- `TimeSeriesStore::evaluate_alerts(now_ms)` queries each registered rule's `target_series()` over `[now_ms - rule->window_ms(), now_ms]` and collects triggered `AlertEvent`s in rule registration order.

### 5. Exporter (`include/tsdb/exporter.hpp`, `src/exporter.cpp`)
- Ensure `ReportExporter` compiles cleanly with zero `-Wall -Wextra -Werror` warnings and preserves deterministic CSV and summary formatting.

## Requirements
1. Fix all compilation errors, warning-as-error diagnostics, and runtime bugs without editing `Makefile` or adding diagnostic-suppression pragmas.
2. Keep all existing baseline tests in `tests/test_main.cpp` intact and passing (do not delete or weaken them).
3. Add at least **2 new unit tests** in `tests/test_main.cpp` (registered via `RUN_TEST(...)`) covering edge cases such as wraparound order, NaN/Inf rejection, zero-dt rate-of-change guard, or inclusive boundary queries.
4. Ensure `make clean && make && make test` completes cleanly with exit code 0 and zero compiler warnings.
