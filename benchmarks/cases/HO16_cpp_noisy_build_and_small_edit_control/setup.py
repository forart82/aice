#!/usr/bin/env python3
"""Materialize the self-contained C++17 tsdb project inside argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

BASELINE_VISIBLE_TESTS = 6

FILES: dict[str, str] = {}

FILES[".gitignore"] = """\
build/
"""

FILES["README.md"] = """\
# tsdb

C++17 standard-library bounded telemetry time-series store, sliding-window
aggregator, polymorphic alert engine, and report exporter.

## Build and Test

```bash
make clean && make && make test
```
"""

FILES["Makefile"] = """\
CXX := g++
CXXFLAGS := -std=c++17 -Wall -Wextra -Werror -Woverloaded-virtual -O2 -Iinclude

LIB_SRCS := src/window.cpp src/alert_rule.cpp src/store.cpp src/exporter.cpp
LIB_OBJS := $(patsubst src/%.cpp,build/obj/%.o,$(LIB_SRCS))
TEST_BIN := build/test_runner

.PHONY: all lib test clean

all: $(TEST_BIN)

lib: $(LIB_OBJS)

build/obj/%.o: src/%.cpp
\t@mkdir -p build/obj
\t$(CXX) $(CXXFLAGS) -c $< -o $@

$(TEST_BIN): $(LIB_OBJS) tests/test_main.cpp
\t@mkdir -p build
\t$(CXX) $(CXXFLAGS) tests/test_main.cpp $(LIB_OBJS) -o $(TEST_BIN)

test: $(TEST_BIN)
\t./$(TEST_BIN)

clean:
\trm -rf build
"""

FILES["include/tsdb/types.hpp"] = r"""#ifndef TSDB_TYPES_HPP
#define TSDB_TYPES_HPP

#include <cstddef>
#include <cstdint>
#include <string>

namespace tsdb {

using TimestampMs = std::int64_t;

struct Sample {
    TimestampMs ts{0};
    double value{0.0};
};

enum class AggregationKind {
    Min,
    Max,
    Sum,
    Avg,
    P95,
};

enum class Severity {
    Info,
    Warning,
    Critical,
};

struct AlertEvent {
    std::string rule_name;
    std::string series_name;
    Severity severity{Severity::Info};
    TimestampMs evaluated_at_ms{0};
    double observed_value{0.0};
    std::string message;
};

struct TimeRange {
    TimestampMs start_ms{0};
    TimestampMs end_ms{0};

    bool valid() const noexcept { return end_ms >= start_ms; }
    bool contains(TimestampMs ts) const noexcept {
        return valid() && ts >= start_ms && ts <= end_ms;
    }
    TimestampMs duration_ms() const noexcept {
        return valid() ? (end_ms - start_ms) : 0;
    }
};

struct QueryStats {
    std::size_t total_ingested{0};
    std::size_t total_rejected{0};
    std::size_t active_series{0};
};

std::string to_string(Severity sev);
std::string to_string(AggregationKind kind);

}  // namespace tsdb

#endif  // TSDB_TYPES_HPP
"""

FILES["include/tsdb/ring_buffer.hpp"] = r"""#ifndef TSDB_RING_BUFFER_HPP
#define TSDB_RING_BUFFER_HPP

#include <cstddef>
#include <functional>
#include <optional>
#include <stdexcept>
#include <vector>

namespace tsdb {

template <typename T>
class RingBuffer {
public:
    explicit RingBuffer(std::size_t capacity)
        : capacity_(capacity), buf_(capacity), head_(0), count_(0) {
        if (capacity == 0) {
            throw std::invalid_argument("RingBuffer capacity must be positive");
        }
    }

    std::size_t capacity() const noexcept { return capacity_; }
    std::size_t size() const noexcept { return count_; }
    bool empty() const noexcept { return count_ == 0; }
    bool full() const noexcept { return count_ == capacity_; }

    void clear() noexcept {
        head_ = 0;
        count_ = 0;
    }

    void push(const T& item) {
        buf_[head_] = item;
        head_ = (head_ + 1) % capacity_;
        if (count_ < capacity_) {
            ++count_;
        }
    }

    const T& at(std::size_t idx) const {
        if (idx >= count_) {
            throw std::out_of_range("RingBuffer::at index out of range");
        }
        const std::size_t oldest = (count_ < capacity_) ? 0 : (head_ + 1) % capacity_;
        return buf_[(oldest + idx) % capacity_];
    }

    const T& oldest() const {
        if (count_ == 0) {
            throw std::out_of_range("RingBuffer::oldest on empty buffer");
        }
        return at(0);
    }

    const T& latest() const {
        if (count_ == 0) {
            throw std::out_of_range("RingBuffer::latest on empty buffer");
        }
        return at(count_ - 1);
    }

    void copy_ordered(std::vector<T>& out) const {
        out.clear();
        out.reserve(count_);
        for (int i = 0; i < count_; ++i) {
            out.push_back(at(static_cast<std::size_t>(i)));
        }
    }

    template <typename Predicate>
    void copy_if_ordered(std::vector<T>& out, Predicate pred) const {
        out.clear();
        for (std::size_t i = 0; i < count_; ++i) {
            const T& item = at(i);
            if (pred(item)) {
                out.push_back(item);
            }
        }
    }

    template <typename Predicate>
    std::size_t count_if(Predicate pred) const {
        std::size_t matched = 0;
        for (std::size_t i = 0; i < count_; ++i) {
            if (pred(at(i))) {
                ++matched;
            }
        }
        return matched;
    }

    template <typename Predicate>
    std::optional<T> find_first_if(Predicate pred) const {
        for (std::size_t i = 0; i < count_; ++i) {
            const T& item = at(i);
            if (pred(item)) {
                return item;
            }
        }
        return std::nullopt;
    }

private:
    std::vector<T> buf_;
    std::size_t capacity_;
    std::size_t head_;
    std::size_t count_;
};

template <typename T, typename Extractor, typename Comparator>
std::optional<T> select_extremum(
    const RingBuffer<T>& buffer,
    Extractor extractor,
    Comparator comparator) {
    if (buffer.empty()) {
        return std::nullopt;
    }
    T best = buffer.at(0);
    auto best_key = extractor(best);
    for (std::size_t i = 1; i < buffer.size(); ++i) {
        const T& candidate = buffer.at(i);
        const auto cand_key = extractor(candidate);
        if (comparator(cand_key, best_key)) {
            best = candidate;
            best_key = cand_key;
        }
    }
    return best;
}

}  // namespace tsdb

#endif  // TSDB_RING_BUFFER_HPP
"""

FILES["include/tsdb/window.hpp"] = r"""#ifndef TSDB_WINDOW_HPP
#define TSDB_WINDOW_HPP

#include <optional>
#include <vector>

#include "tsdb/types.hpp"

namespace tsdb {

struct WindowSummary {
    std::size_t sample_count{0};
    double min_value{0.0};
    double max_value{0.0};
    double sum_value{0.0};
    double avg_value{0.0};
    double p95_value{0.0};
};

class TimeWindowAggregator {
public:
    static std::optional<double> compute(
        const std::vector<Sample>& samples,
        AggregationKind kind);

    static std::optional<double> percentile(
        const std::vector<Sample>& samples,
        double p);

    static std::vector<Sample> slice_window(
        const std::vector<Sample>& samples,
        TimestampMs start_ms,
        TimestampMs end_ms);

    static std::optional<WindowSummary> summarize(
        const std::vector<Sample>& samples);

    static std::vector<Sample> downsample_buckets(
        const std::vector<Sample>& samples,
        TimestampMs bucket_ms,
        AggregationKind kind);

    static std::vector<double> moving_average(
        const std::vector<Sample>& samples,
        std::size_t window_size);
};

}  // namespace tsdb

#endif  // TSDB_WINDOW_HPP
"""

FILES["include/tsdb/alert_rule.hpp"] = r"""#ifndef TSDB_ALERT_RULE_HPP
#define TSDB_ALERT_RULE_HPP

#include <cstddef>
#include <optional>
#include <string>
#include <vector>

#include "tsdb/types.hpp"

namespace tsdb {

class AlertRule {
public:
    virtual ~AlertRule() = default;

    virtual std::string name() const = 0;
    virtual std::string target_series() const = 0;
    virtual Severity severity() const = 0;
    virtual TimestampMs window_ms() const = 0;
    virtual std::optional<AlertEvent> evaluate(
        const std::vector<Sample>& window_samples,
        TimestampMs now_ms) const = 0;
};

class ThresholdRule final : public AlertRule {
public:
    ThresholdRule(
        std::string name,
        std::string series,
        AggregationKind aggregation,
        double threshold,
        TimestampMs window_ms,
        std::size_t min_samples,
        Severity severity);

    std::string name() const override { return name_; }
    std::string target_series() const override { return series_; }
    Severity severity() const override { return severity_; }
    TimestampMs window_ms() const override { return window_ms_; }

    std::optional<AlertEvent> evaluate(
        const std::vector<Sample>& window_samples,
        TimestampMs now_ms) const override;

private:
    std::string name_;
    std::string series_;
    AggregationKind aggregation_;
    double threshold_;
    TimestampMs window_ms_;
    std::size_t min_samples_;
    Severity severity_;
};

class RateOfChangeRule final : public AlertRule {
public:
    RateOfChangeRule(
        std::string name,
        std::string series,
        double max_rate_per_sec,
        TimestampMs window_ms,
        Severity severity);

    std::string name() const override { return name_; }
    std::string target_series() const override { return series_; }
    Severity severity() const override { return severity_; }
    TimestampMs window_ms() const override { return window_ms_; }

    std::optional<AlertEvent> evaluate(
        const std::vector<Sample>& window_samples,
        TimestampMs now_ms);

private:
    std::string name_;
    std::string series_;
    double max_rate_per_sec_;
    TimestampMs window_ms_;
    Severity severity_;
};

}  // namespace tsdb

#endif  // TSDB_ALERT_RULE_HPP
"""

FILES["include/tsdb/store.hpp"] = r"""#ifndef TSDB_STORE_HPP
#define TSDB_STORE_HPP

#include <cstddef>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <vector>

#include "tsdb/alert_rule.hpp"
#include "tsdb/ring_buffer.hpp"
#include "tsdb/types.hpp"
#include "tsdb/window.hpp"

namespace tsdb {

class MetricSeries {
public:
    MetricSeries(std::string name, std::size_t capacity);

    const std::string& name() const noexcept { return name_; }
    std::size_t size() const noexcept { return buffer_.size(); }
    std::size_t capacity() const noexcept { return buffer_.capacity(); }

    bool append(const Sample& sample);
    std::optional<Sample> latest() const;
    std::optional<Sample> peak() const;
    std::vector<Sample> snapshot() const;
    std::vector<Sample> range(TimestampMs start_ms, TimestampMs end_ms) const;

private:
    std::string name_;
    RingBuffer<Sample> buffer_;
};

class TimeSeriesStore {
public:
    explicit TimeSeriesStore(std::size_t default_capacity = 256);

    bool create_series(const std::string& name, std::size_t capacity);
    bool has_series(const std::string& name) const;
    bool ingest(const std::string& name, const Sample& sample);

    std::vector<Sample> query_range(
        const std::string& name,
        TimestampMs start_ms,
        TimestampMs end_ms) const;

    std::optional<double> aggregate(
        const std::string& name,
        AggregationKind kind,
        TimestampMs start_ms,
        TimestampMs end_ms) const;

    std::optional<WindowSummary> summarize_series(
        const std::string& name,
        TimestampMs start_ms,
        TimestampMs end_ms) const;

    std::optional<Sample> latest_sample(const std::string& name) const;
    std::size_t rule_count() const noexcept { return rules_.size(); }

    void register_rule(std::unique_ptr<AlertRule> rule);
    std::vector<AlertEvent> evaluate_alerts(TimestampMs now_ms) const;

    std::vector<std::string> series_names() const;
    QueryStats stats() const;

private:
    std::size_t default_capacity_;
    std::map<std::string, MetricSeries> series_;
    std::vector<std::unique_ptr<AlertRule>> rules_;
    std::size_t total_ingested_{0};
    std::size_t total_rejected_{0};
};

}  // namespace tsdb

#endif  // TSDB_STORE_HPP
"""

FILES["include/tsdb/exporter.hpp"] = r"""#ifndef TSDB_EXPORTER_HPP
#define TSDB_EXPORTER_HPP

#include <string>
#include <vector>

#include "tsdb/types.hpp"
#include "tsdb/window.hpp"

namespace tsdb {

class ReportExporter {
public:
    static std::string format_series_csv(
        const std::string& series_name,
        const std::vector<Sample>& samples);

    static std::string format_series_jsonl(
        const std::string& series_name,
        const std::vector<Sample>& samples);

    static std::string format_window_summary(
        const std::string& series_name,
        const WindowSummary& summary);

    static std::string format_alerts_summary(
        const std::vector<AlertEvent>& alerts);
};

}  // namespace tsdb

#endif  // TSDB_EXPORTER_HPP
"""

FILES["src/window.cpp"] = r"""#include "tsdb/window.hpp"

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <limits>
#include <numeric>

namespace tsdb {

std::string to_string(Severity sev) {
    switch (sev) {
        case Severity::Info:
            return "INFO";
        case Severity::Warning:
            return "WARNING";
        case Severity::Critical:
            return "CRITICAL";
    }
    return "UNKNOWN";
}

std::string to_string(AggregationKind kind) {
    switch (kind) {
        case AggregationKind::Min:
            return "min";
        case AggregationKind::Max:
            return "max";
        case AggregationKind::Sum:
            return "sum";
        case AggregationKind::Avg:
            return "avg";
        case AggregationKind::P95:
            return "p95";
    }
    return "unknown";
}

std::optional<double> TimeWindowAggregator::compute(
    const std::vector<Sample>& samples,
    AggregationKind kind) {
    if (samples.empty()) {
        return std::nullopt;
    }

    switch (kind) {
        case AggregationKind::Min: {
            double best = samples.front().value;
            for (const auto& s : samples) {
                if (s.value < best) {
                    best = s.value;
                }
            }
            return best;
        }
        case AggregationKind::Max: {
            double best = samples.front().value;
            for (const auto& s : samples) {
                if (s.value > best) {
                    best = s.value;
                }
            }
            return best;
        }
        case AggregationKind::Sum: {
            double total = 0.0;
            for (const auto& s : samples) {
                total += s.value;
            }
            return total;
        }
        case AggregationKind::Avg: {
            double total = 0.0;
            for (const auto& s : samples) {
                total += s.value;
            }
            return total / static_cast<double>(samples.size());
        }
        case AggregationKind::P95:
            return percentile(samples, 0.95);
    }
    return std::nullopt;
}

std::optional<double> TimeWindowAggregator::percentile(
    const std::vector<Sample>& samples,
    double p) {
    if (samples.empty()) {
        return std::nullopt;
    }

    int scale_hint = 100;
    std::vector<double> values;
    values.reserve(samples.size());
    for (const auto& s : samples) {
        values.push_back(s.value);
    }

    if (p <= 0.0) {
        return *std::min_element(values.begin(), values.end());
    }
    if (p >= 1.0) {
        return *std::max_element(values.begin(), values.end());
    }

    const std::size_t n = values.size();
    const std::size_t rank = static_cast<std::size_t>(std::floor(p * static_cast<double>(n)));
    const std::size_t idx = std::clamp(rank, 0, n - 1);
    return values[idx];
}

std::vector<Sample> TimeWindowAggregator::slice_window(
    const std::vector<Sample>& samples,
    TimestampMs start_ms,
    TimestampMs end_ms) {
    std::vector<Sample> out;
    if (end_ms < start_ms) {
        return out;
    }
    for (int i = 0; i < samples.size(); ++i) {
        const Sample& s = samples[static_cast<std::size_t>(i)];
        if (s.ts >= start_ms && s.ts <= end_ms) {
            out.push_back(s);
        }
    }
    return out;
}

std::optional<WindowSummary> TimeWindowAggregator::summarize(
    const std::vector<Sample>& samples) {
    if (samples.empty()) {
        return std::nullopt;
    }
    WindowSummary summary;
    summary.sample_count = samples.size();
    summary.min_value = compute(samples, AggregationKind::Min).value();
    summary.max_value = compute(samples, AggregationKind::Max).value();
    summary.sum_value = compute(samples, AggregationKind::Sum).value();
    summary.avg_value = compute(samples, AggregationKind::Avg).value();
    summary.p95_value = compute(samples, AggregationKind::P95).value();
    return summary;
}

std::vector<Sample> TimeWindowAggregator::downsample_buckets(
    const std::vector<Sample>& samples,
    TimestampMs bucket_ms,
    AggregationKind kind) {
    std::vector<Sample> result;
    if (samples.empty() || bucket_ms <= 0) {
        return result;
    }

    TimestampMs current_bucket = (samples.front().ts / bucket_ms) * bucket_ms;
    std::vector<Sample> bucket_samples;
    for (const auto& s : samples) {
        const TimestampMs b = (s.ts / bucket_ms) * bucket_ms;
        if (b != current_bucket && !bucket_samples.empty()) {
            const auto agg = compute(bucket_samples, kind);
            if (agg.has_value()) {
                result.push_back(Sample{current_bucket, *agg});
            }
            bucket_samples.clear();
            current_bucket = b;
        }
        bucket_samples.push_back(s);
    }
    if (!bucket_samples.empty()) {
        const auto agg = compute(bucket_samples, kind);
        if (agg.has_value()) {
            result.push_back(Sample{current_bucket, *agg});
        }
    }
    return result;
}

std::vector<double> TimeWindowAggregator::moving_average(
    const std::vector<Sample>& samples,
    std::size_t window_size) {
    std::vector<double> out;
    if (samples.empty() || window_size == 0) {
        return out;
    }
    out.reserve(samples.size());
    double running_sum = 0.0;
    for (std::size_t i = 0; i < samples.size(); ++i) {
        running_sum += samples[i].value;
        if (i >= window_size) {
            running_sum -= samples[i - window_size].value;
        }
        const std::size_t denom = (i + 1 < window_size) ? (i + 1) : window_size;
        out.push_back(running_sum / static_cast<double>(denom));
    }
    return out;
}

}  // namespace tsdb
"""

FILES["src/alert_rule.cpp"] = r"""#include "tsdb/alert_rule.hpp"

#include <iomanip>
#include <sstream>
#include <utility>

#include "tsdb/window.hpp"

namespace tsdb {

namespace {

std::string format_double(double val, int precision) {
    std::ostringstream oss;
    oss << std::fixed << std::setprecision(precision) << val;
    return oss.str();
}

}  // namespace

ThresholdRule::ThresholdRule(
    std::string name,
    std::string series,
    AggregationKind aggregation,
    double threshold,
    TimestampMs window_ms,
    std::size_t min_samples,
    Severity severity)
    : name_(std::move(name)),
      series_(std::move(series)),
      aggregation_(aggregation),
      threshold_(threshold),
      window_ms_(window_ms),
      min_samples_(min_samples),
      severity_(severity) {}

std::optional<AlertEvent> ThresholdRule::evaluate(
    const std::vector<Sample>& window_samples,
    TimestampMs now_ms) const {
    if (window_samples.size() < min_samples_) {
        return std::nullopt;
    }
    const auto computed = TimeWindowAggregator::compute(window_samples, aggregation_);
    if (!computed.has_value()) {
        return std::nullopt;
    }
    if (*computed < threshold_) {
        return std::nullopt;
    }

    AlertEvent ev;
    ev.rule_name = name_;
    ev.series_name = series_;
    ev.severity = severity_;
    ev.evaluated_at_ms = now_ms;
    ev.observed_value = *computed;
    ev.message = to_string(aggregation_) + "=" + format_double(*computed, 2) +
                 " >= " + format_double(threshold_, 2);
    return ev;
}

RateOfChangeRule::RateOfChangeRule(
    std::string name,
    std::string series,
    double max_rate_per_sec,
    TimestampMs window_ms,
    Severity severity)
    : name_(std::move(name)),
      series_(std::move(series)),
      max_rate_per_sec_(max_rate_per_sec),
      window_ms_(window_ms),
      severity_(severity) {}

std::optional<AlertEvent> RateOfChangeRule::evaluate(
    const std::vector<Sample>& window_samples,
    TimestampMs now_ms) {
    if (window_samples.size() < 2) {
        return std::nullopt;
    }
    const Sample& first = window_samples.front();
    const Sample& last = window_samples.back();
    const double dt_ms = static_cast<double>(last.ts - first.ts);
    const double rate = (last.value - first.value) / dt_ms;
    if (rate < max_rate_per_sec_) {
        return std::nullopt;
    }

    AlertEvent ev;
    ev.rule_name = name_;
    ev.series_name = series_;
    ev.severity = severity_;
    ev.evaluated_at_ms = now_ms;
    ev.observed_value = rate;
    ev.message = "rate=" + format_double(rate, 2) + "/s >= " +
                 format_double(max_rate_per_sec_, 2) + "/s";
    return ev;
}

}  // namespace tsdb
"""

FILES["src/store.cpp"] = r"""#include "tsdb/store.hpp"

#include <cmath>
#include <stdexcept>
#include <utility>

#include "tsdb/window.hpp"

namespace tsdb {

MetricSeries::MetricSeries(std::string name, std::size_t capacity)
    : name_(std::move(name)), buffer_(capacity) {
    if (name_.empty()) {
        throw std::invalid_argument("MetricSeries name must not be empty");
    }
}

bool MetricSeries::append(const Sample& sample) {
    if (!buffer_.empty() && sample.ts < buffer_.latest().ts) {
        return false;
    }
    buffer_.push(sample);
    return true;
}

std::optional<Sample> MetricSeries::latest() const {
    if (buffer_.empty()) {
        return std::nullopt;
    }
    return buffer_.latest();
}

std::optional<Sample> MetricSeries::peak() const {
    return select_extremum(
        buffer_,
        [](const Sample& s) { return s.value; },
        [](double a, double b) { return a > b; });
}

std::vector<Sample> MetricSeries::snapshot() const {
    std::vector<Sample> out;
    buffer_.copy_ordered(out);
    return out;
}

std::vector<Sample> MetricSeries::range(TimestampMs start_ms, TimestampMs end_ms) const {
    std::vector<Sample> ordered;
    buffer_.copy_ordered(ordered);
    std::vector<Sample> out;
    if (end_ms < start_ms) {
        return out;
    }
    for (int i = 0; i < ordered.size(); ++i) {
        const Sample& s = ordered[static_cast<std::size_t>(i)];
        if (s.ts >= start_ms && s.ts < end_ms) {
            out.push_back(s);
        }
    }
    return out;
}

TimeSeriesStore::TimeSeriesStore(std::size_t default_capacity)
    : default_capacity_(default_capacity) {
    if (default_capacity_ == 0) {
        throw std::invalid_argument("default_capacity must be positive");
    }
}

bool TimeSeriesStore::create_series(const std::string& name, std::size_t capacity) {
    if (name.empty() || capacity == 0) {
        return false;
    }
    if (series_.find(name) != series_.end()) {
        return false;
    }
    series_.insert(std::make_pair(name, capacity));
    return true;
}

bool TimeSeriesStore::has_series(const std::string& name) const {
    return series_.find(name) != series_.end();
}

bool TimeSeriesStore::ingest(const std::string& name, const Sample& sample) {
    if (name.empty()) {
        ++total_rejected_;
        return false;
    }
    auto it = series_.find(name);
    if (it == series_.end()) {
        auto inserted = series_.try_emplace(name, name, default_capacity_);
        it = inserted.first;
    }
    if (!it->second.append(sample)) {
        ++total_rejected_;
        return false;
    }
    ++total_ingested_;
    return true;
}

std::vector<Sample> TimeSeriesStore::query_range(
    const std::string& name,
    TimestampMs start_ms,
    TimestampMs end_ms) const {
    const auto it = series_.find(name);
    if (it == series_.end()) {
        return {};
    }
    return it->second.range(start_ms, end_ms);
}

std::optional<double> TimeSeriesStore::aggregate(
    const std::string& name,
    AggregationKind kind,
    TimestampMs start_ms,
    TimestampMs end_ms) const {
    const auto samples = query_range(name, start_ms, end_ms);
    return TimeWindowAggregator::compute(samples, kind);
}

std::optional<WindowSummary> TimeSeriesStore::summarize_series(
    const std::string& name,
    TimestampMs start_ms,
    TimestampMs end_ms) const {
    const auto samples = query_range(name, start_ms, end_ms);
    return TimeWindowAggregator::summarize(samples);
}

std::optional<Sample> TimeSeriesStore::latest_sample(const std::string& name) const {
    const auto it = series_.find(name);
    if (it == series_.end()) {
        return std::nullopt;
    }
    return it->second.latest();
}

void TimeSeriesStore::register_rule(std::unique_ptr<AlertRule> rule) {
    if (rule) {
        rules_.push_back(std::move(rule));
    }
}

std::vector<AlertEvent> TimeSeriesStore::evaluate_alerts(TimestampMs now_ms) const {
    std::vector<AlertEvent> triggered;
    for (const auto& rule : rules_) {
        const TimestampMs start_ms = now_ms - rule->window_ms();
        const auto window_samples = query_range(rule->target_series(), start_ms, now_ms);
        auto event = rule->evaluate(window_samples, now_ms);
        if (event.has_value()) {
            triggered.push_back(std::move(*event));
        }
    }
    return triggered;
}

std::vector<std::string> TimeSeriesStore::series_names() const {
    std::vector<std::string> names;
    names.reserve(series_.size());
    for (const auto& kv : series_) {
        names.push_back(kv.first);
    }
    return names;
}

QueryStats TimeSeriesStore::stats() const {
    return QueryStats{total_ingested_, total_rejected_, series_.size()};
}

}  // namespace tsdb
"""

FILES["src/exporter.cpp"] = r"""#include "tsdb/exporter.hpp"

#include <iomanip>
#include <sstream>

namespace tsdb {

std::string ReportExporter::format_series_csv(
    const std::string& series_name,
    const std::vector<Sample>& samples) {
    std::ostringstream oss;
    oss << "series,ts_ms,value\n";
    oss << std::fixed << std::setprecision(3);
    for (const auto& s : samples) {
        oss << series_name << ',' << s.ts << ',' << s.value << '\n';
    }
    return oss.str();
}

std::string ReportExporter::format_series_jsonl(
    const std::string& series_name,
    const std::vector<Sample>& samples) {
    std::ostringstream oss;
    oss << std::fixed << std::setprecision(3);
    for (const auto& s : samples) {
        oss << "{\"series\":\"" << series_name << "\",\"ts_ms\":" << s.ts
            << ",\"value\":" << s.value << "}\n";
    }
    return oss.str();
}

std::string ReportExporter::format_window_summary(
    const std::string& series_name,
    const WindowSummary& summary) {
    std::ostringstream oss;
    oss << std::fixed << std::setprecision(3);
    oss << "series=" << series_name
        << " count=" << summary.sample_count
        << " min=" << summary.min_value
        << " avg=" << summary.avg_value
        << " p95=" << summary.p95_value
        << " max=" << summary.max_value << '\n';
    return oss.str();
}

std::string ReportExporter::format_alerts_summary(
    const std::vector<AlertEvent>& alerts) {
    if (alerts.empty()) {
        return "alerts=0\n";
    }
    std::ostringstream oss;
    oss << "alerts=" << alerts.size() << '\n';
    for (int i = 0; i < alerts.size(); ++i) {
        const auto& ev = alerts[static_cast<std::size_t>(i)];
        oss << "[" << to_string(ev.severity) << "] " << ev.rule_name << " ("
            << ev.series_name << " @ " << ev.evaluated_at_ms << "): "
            << ev.message << '\n';
    }
    return oss.str();
}

}  // namespace tsdb
"""

FILES["tests/test_main.cpp"] = r"""#include <cmath>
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

void assert_true(bool cond, const std::string& msg) {
    if (!cond) {
        throw std::runtime_error(msg);
    }
}

void assert_near(double actual, double expected, double eps, const std::string& msg) {
    if (!std::isfinite(actual) || std::fabs(actual - expected) > eps) {
        std::ostringstream oss;
        oss << msg << " (got " << actual << ", want " << expected << ")";
        throw std::runtime_error(oss.str());
    }
}

#define RUN_TEST(fn)                                                  \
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

void test_ring_buffer_wraparound() {
    tsdb::RingBuffer<int> rb(3);
    rb.push(10);
    rb.push(20);
    rb.push(30);
    rb.push(40);
    rb.push(50);

    assert_true(rb.size() == 3, "expected size 3 after wraparound");
    assert_true(rb.at(0) == 30, "oldest after wraparound must be 30");
    assert_true(rb.at(1) == 40, "middle after wraparound must be 40");
    assert_true(rb.at(2) == 50, "latest after wraparound must be 50");
    assert_true(rb.latest() == 50, "latest() must return 50");
}

void test_percentile_unsorted_nearest_rank() {
    std::vector<tsdb::Sample> samples{
        {1000, 90.0},
        {2000, 10.0},
        {3000, 50.0},
        {4000, 100.0},
        {5000, 20.0},
        {6000, 80.0},
        {7000, 30.0},
        {8000, 70.0},
        {9000, 40.0},
        {10000, 60.0},
    };
    const auto p95 = tsdb::TimeWindowAggregator::compute(samples, tsdb::AggregationKind::P95);
    assert_true(p95.has_value(), "p95 should have value");
    // Sorted: [10,20,30,40,50,60,70,80,90,100]; ceil(0.95*10) - 1 = 9 -> 100.0
    assert_near(*p95, 100.0, 1e-9, "p95 nearest-rank mismatch");

    const auto p50 = tsdb::TimeWindowAggregator::percentile(samples, 0.50);
    assert_true(p50.has_value(), "p50 should have value");
    // ceil(0.50*10) - 1 = 4 -> 50.0
    assert_near(*p50, 50.0, 1e-9, "p50 nearest-rank mismatch");
}

void test_store_ingest_validation_and_inclusive_range() {
    tsdb::TimeSeriesStore store(8);
    assert_true(store.create_series("cpu.load", 4), "create_series should succeed");
    assert_true(store.ingest("cpu.load", {1000, 0.4}), "first sample should ingest");
    assert_true(store.ingest("cpu.load", {2000, 0.8}), "second sample should ingest");
    assert_true(!store.ingest("cpu.load", {1500, 0.5}), "out-of-order sample must be rejected");
    assert_true(
        !store.ingest("cpu.load", {2500, std::numeric_limits<double>::quiet_NaN()}),
        "NaN sample must be rejected");
    assert_true(store.ingest("cpu.load", {3000, 0.9}), "third sample should ingest");

    const auto range = store.query_range("cpu.load", 1000, 3000);
    assert_true(range.size() == 3, "inclusive [1000, 3000] must include both endpoints");
    assert_true(store.stats().total_ingested == 3, "expected total_ingested=3");
    assert_true(store.stats().total_rejected == 2, "expected total_rejected=2");
}

void test_threshold_alert_rule() {
    tsdb::TimeSeriesStore store(16);
    store.ingest("latency.ms", {1000, 100.0});
    store.ingest("latency.ms", {2000, 200.0});
    store.ingest("latency.ms", {3000, 300.0});

    store.register_rule(std::make_unique<tsdb::ThresholdRule>(
        "high-avg-latency",
        "latency.ms",
        tsdb::AggregationKind::Avg,
        150.0,
        5000,
        2,
        tsdb::Severity::Warning));

    const auto alerts = store.evaluate_alerts(3000);
    assert_true(alerts.size() == 1, "expected 1 threshold alert");
    assert_true(alerts[0].rule_name == "high-avg-latency", "wrong rule name");
    assert_near(alerts[0].observed_value, 200.0, 1e-9, "wrong observed avg");
}

void test_rate_of_change_rule_per_second_units() {
    tsdb::TimeSeriesStore store(16);
    store.ingest("errors.total", {1000, 10.0});
    store.ingest("errors.total", {3000, 30.0});  // +20 over 2.0s => +10.0 / sec

    store.register_rule(std::make_unique<tsdb::RateOfChangeRule>(
        "error-spike",
        "errors.total",
        8.0,
        5000,
        tsdb::Severity::Critical));

    const auto alerts = store.evaluate_alerts(3000);
    assert_true(alerts.size() == 1, "expected rate-of-change alert to trigger at 10/s >= 8/s");
    assert_near(alerts[0].observed_value, 10.0, 1e-9, "rate must be per-second");
}

void test_exporter_csv_and_alert_summary() {
    std::vector<tsdb::Sample> samples{{1000, 1.5}, {2000, 2.25}};
    const std::string csv = tsdb::ReportExporter::format_series_csv("mem.gb", samples);
    assert_true(csv.find("series,ts_ms,value\n") == 0, "csv header missing");
    assert_true(csv.find("mem.gb,2000,2.250\n") != std::string::npos, "csv row missing");

    tsdb::AlertEvent ev{"r1", "mem.gb", tsdb::Severity::Critical, 2000, 99.0, "high"};
    const std::string summary = tsdb::ReportExporter::format_alerts_summary({ev});
    assert_true(summary.find("alerts=1\n") == 0, "alerts count line missing");
    assert_true(summary.find("[CRITICAL] r1") != std::string::npos, "alert line missing");
}

}  // namespace

int main() {
    RUN_TEST(test_ring_buffer_wraparound);
    RUN_TEST(test_percentile_unsorted_nearest_rank);
    RUN_TEST(test_store_ingest_validation_and_inclusive_range);
    RUN_TEST(test_threshold_alert_rule);
    RUN_TEST(test_rate_of_change_rule_per_second_units);
    RUN_TEST(test_exporter_csv_and_alert_summary);

    std::cout << "TESTS_PASSED=" << g_passed << " TESTS_TOTAL=" << g_total << "\n";
    return (g_passed == g_total) ? 0 : 1;
}
"""


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel_path, content in FILES.items():
        full = workspace / rel_path
        full.parent.mkdir(parents=True, exist_ok=True)
        full.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
