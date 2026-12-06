#!/usr/bin/env python3
"""Materialize the HO05 C++17 telemetry pipeline repository inside argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

FILES: dict[str, str] = {
    ".gitignore": r"""build/
*.o
*.d
*.out
""",
    "Makefile": r"""CXX := g++
CXXFLAGS := -std=c++17 -Wall -Wextra -Werror -O1 -Iinclude
BUILD_DIR := build
TARGET := $(BUILD_DIR)/test_runner

OBJS := \
	$(BUILD_DIR)/registry.o \
	$(BUILD_DIR)/codec.o \
	$(BUILD_DIR)/alert_engine.o \
	$(BUILD_DIR)/sample.o \
	$(BUILD_DIR)/test_main.o

.PHONY: all test clean

all: $(TARGET)

$(BUILD_DIR):
	mkdir -p $(BUILD_DIR)

$(BUILD_DIR)/sample.o: src/sample.cpp include/telemetry/sample.hpp | $(BUILD_DIR)
	$(CXX) $(CXXFLAGS) -c $< -o $@

$(BUILD_DIR)/alert_engine.o: src/alert_engine.cpp include/telemetry/alert_engine.hpp include/telemetry/sample.hpp | $(BUILD_DIR)
	$(CXX) $(CXXFLAGS) -c $< -o $@

$(BUILD_DIR)/registry.o: src/registry.cpp include/telemetry/registry.hpp include/telemetry/ring_buffer.hpp include/telemetry/aggregator.hpp include/telemetry/alert_engine.hpp include/telemetry/sample.hpp | $(BUILD_DIR)
	$(CXX) $(CXXFLAGS) -c $< -o $@

$(BUILD_DIR)/codec.o: src/codec.cpp include/telemetry/codec.hpp include/telemetry/sample.hpp include/telemetry/registry.hpp | $(BUILD_DIR)
	$(CXX) $(CXXFLAGS) -c $< -o $@

$(BUILD_DIR)/test_main.o: tests/test_main.cpp include/telemetry/sample.hpp include/telemetry/ring_buffer.hpp include/telemetry/aggregator.hpp include/telemetry/alert_engine.hpp include/telemetry/registry.hpp include/telemetry/codec.hpp | $(BUILD_DIR)
	$(CXX) $(CXXFLAGS) -c $< -o $@

$(TARGET): $(OBJS)
	$(CXX) $(CXXFLAGS) $(OBJS) -o $(TARGET)

test: $(TARGET)
	./$(TARGET)

clean:
	rm -rf $(BUILD_DIR)
""",
    "README.md": r"""# ChronoStream C++17 Telemetry Pipeline

Embedded/systems telemetry library implementing fixed-capacity ring buffers,
sliding-window metric aggregation, priority alert routing, and line-protocol framing.

## Build Policy
- Compiler: `g++` with `-std=c++17 -Wall -Wextra -Werror` (zero warnings permitted).
- Build and run full test suite: `make clean && make test`.

## Module Contracts
1. `telemetry::SampleKey` (`include/telemetry/sample.hpp`, `src/sample.cpp`):
   - Strict weak ordering via `const` `operator<` (ordered by `device_id`, then `metric_name`).
   - `severity_to_string` maps `INFO`, `WARNING`, and `CRITICAL` to `"INFO"`, `"WARNING"`, `"CRITICAL"`.
2. `telemetry::RingBuffer<T>` (`include/telemetry/ring_buffer.hpp`):
   - Fixed capacity (`capacity > 0`); overwrites oldest element once full.
   - `snapshot()` and `snapshot_since(...)` MUST return buffered elements in chronological
     oldest-to-newest order even after multiple wrap-arounds.
   - `latest()` returns the most recently pushed element.
3. `telemetry::WindowAggregator<T, ValueFn, TimeFn>` (`include/telemetry/aggregator.hpp`):
   - Computes `count`, `min_val`, `max_val`, `mean`, and nearest-rank `p95`
     (`index = ceil(0.95 * n) - 1`) over all samples with `timestamp_ms >= cutoff_ms`.
4. `telemetry::AlertEngine` (`include/telemetry/alert_engine.hpp`, `src/alert_engine.cpp`):
   - Fires an alert when a matching sample breaches `threshold` (`value >= threshold`)
     and either no prior alert fired for that rule or `timestamp_ms - last_fired_ms >= cooldown_ms` (inclusive).
   - `sorted_alerts()` orders active alerts by `severity` descending (`CRITICAL` -> `WARNING` -> `INFO`),
     then `timestamp_ms` ascending, then `rule_id` ascending.
5. `telemetry::codec` (`include/telemetry/codec.hpp`, `src/codec.cpp`):
   - Line format: `dev=<device>|met=<metric>|ts=<timestamp_ms>|val=<value>|tag=<tag>|chk=<8-hex-fnv1a>`
   - Checksum is computed strictly over the payload prefix before `|chk=`.
   - `decode_sample` rejects malformed lines or mismatched checksums.
   - `encode_summary(summary, precision)` formats `mean` and `p95` with exact `precision` decimal digits.
""",
    "include/telemetry/sample.hpp": r"""#ifndef TELEMETRY_SAMPLE_HPP
#define TELEMETRY_SAMPLE_HPP

#include <cstdint>
#include <optional>
#include <ostream>
#include <string>

namespace telemetry {

enum class Severity : int {
    INFO = 1,
    WARNING = 2,
    CRITICAL = 3
};

struct SampleKey {
    std::string device_id;
    std::string metric_name;

    bool operator<(const SampleKey& other) {
        if (device_id != other.device_id) {
            return device_id < other.device_id;
        }
        return metric_name < other.metric_name;
    }

    bool operator==(const SampleKey& other) const {
        return device_id == other.device_id && metric_name == other.metric_name;
    }

    bool operator!=(const SampleKey& other) const {
        return !(*this == other);
    }

    std::string canonical_id() const {
        return device_id + ":" + metric_name;
    }
};

struct Sample {
    SampleKey key;
    std::int64_t timestamp_ms{0};
    double value{0.0};
    std::string tag;

    bool is_valid() const {
        return !key.device_id.empty() && !key.metric_name.empty() && timestamp_ms >= 0;
    }
};

struct ChannelMetadata {
    SampleKey key;
    std::string unit;
    std::size_t retention_capacity{64};
    double nominal_baseline{0.0};
};

std::string severity_to_string(Severity severity);
std::optional<Severity> parse_severity(const std::string& text);
int severity_rank(Severity severity);
std::string format_sample_brief(const Sample& sample);

std::ostream& operator<<(std::ostream& os, Severity severity);
std::ostream& operator<<(std::ostream& os, const SampleKey& key);

}  // namespace telemetry

#endif  // TELEMETRY_SAMPLE_HPP
""",
    "include/telemetry/ring_buffer.hpp": r"""#ifndef TELEMETRY_RING_BUFFER_HPP
#define TELEMETRY_RING_BUFFER_HPP

#include <cstddef>
#include <cstdint>
#include <stdexcept>
#include <vector>

namespace telemetry {

template <typename T>
class RingBuffer {
public:
    explicit RingBuffer(std::size_t capacity)
        : storage_(capacity), capacity_(capacity), write_idx_(0), count_(0) {
        if (capacity == 0) {
            throw std::invalid_argument("RingBuffer capacity must be greater than zero");
        }
    }

    void push(const T& item) {
        storage_[write_idx_] = item;
        write_idx_ = (write_idx_ + 1) % capacity_;
        if (count_ < capacity_) {
            ++count_;
        }
    }

    void clear() {
        write_idx_ = 0;
        count_ = 0;
    }

    std::size_t size() const { return count_; }
    std::size_t capacity() const { return capacity_; }
    bool empty() const { return count_ == 0; }
    bool full() const { return count_ == capacity_; }

    const T& latest() const {
        if (count_ == 0) {
            throw std::out_of_range("RingBuffer is empty");
        }
        const std::size_t idx = (write_idx_ + capacity_ - 1) % capacity_;
        return storage_[idx];
    }

    const T& oldest() const {
        if (count_ == 0) {
            throw std::out_of_range("RingBuffer is empty");
        }
        const std::size_t idx = (count_ < capacity_) ? 0 : write_idx_;
        return storage_[idx];
    }

    std::vector<T> snapshot() const {
        std::vector<T> out;
        out.reserve(count_);
        for (std::size_t i = 0; i < count_; ++i) {
            out.push_back(storage_[i]);
        }
        return out;
    }

    template <typename TimeFn>
    std::vector<T> snapshot_since(std::int64_t cutoff_ms, TimeFn time_fn) {
        std::vector<T> all = snapshot();
        std::vector<T> filtered;
        filtered.reserve(all.size());
        for (const auto& item : all) {
            if (time_fn(item) >= cutoff_ms) {
                filtered.push_back(item);
            }
        }
        return filtered;
    }

    template <typename Fn>
    void for_each(Fn fn) const {
        const auto items = snapshot();
        for (const auto& item : items) {
            fn(item);
        }
    }

private:
    std::size_t capacity_;
    std::size_t write_idx_;
    std::size_t count_;
    std::vector<T> storage_;
};

}  // namespace telemetry

#endif  // TELEMETRY_RING_BUFFER_HPP
""",
    "include/telemetry/aggregator.hpp": r"""#ifndef TELEMETRY_AGGREGATOR_HPP
#define TELEMETRY_AGGREGATOR_HPP

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <vector>

#include "telemetry/ring_buffer.hpp"

namespace telemetry {

struct WindowStats {
    std::size_t count{0};
    double min_val{0.0};
    double max_val{0.0};
    double mean{0.0};
    double p95{0.0};
    double span() const { return count == 0 ? 0.0 : (max_val - min_val); }
};

template <typename T, typename ValueFn, typename TimeFn>
class WindowAggregator {
public:
    WindowAggregator(ValueFn value_fn, TimeFn time_fn)
        : value_fn_(value_fn), time_fn_(time_fn) {}

    WindowStats compute(const RingBuffer<T>& buffer, std::int64_t cutoff_ms) const {
        WindowStats stats{};
        const std::vector<T> window_items = buffer.snapshot_since(cutoff_ms, time_fn_);
        if (window_items.empty()) {
            return stats;
        }

        std::vector<double> values;
        values.reserve(window_items.size());
        for (const auto& item : window_items) {
            values.push_back(value_fn_(item));
        }

        std::sort(values.cbegin(), values.cend());

        stats.count = values.size();
        stats.min_val = values.front();
        stats.max_val = values.back();

        const double total = std::accumulate(values.begin(), values.end(), 0.0);
        stats.mean = total / static_cast<double>(values.size());

        const std::size_t rank_idx = compute_percentile_index(values.size(), 0.95);
        stats.p95 = values[rank_idx];
        return stats;
    }

    static std::size_t compute_percentile_index(std::size_t n, double quantile) {
        if (n == 0) {
            return 0;
        }
        const double raw = std::ceil(quantile * static_cast<double>(n));
        const std::size_t one_based = raw < 1.0 ? 1 : static_cast<std::size_t>(raw);
        return one_based >= n ? (n - 1) : (one_based - 1);
    }

private:
    ValueFn value_fn_;
    TimeFn time_fn_;
};

template <typename T, typename ValueFn, typename TimeFn>
WindowAggregator<T, ValueFn, TimeFn> make_window_aggregator(ValueFn value_fn, TimeFn time_fn) {
    return WindowAggregator<T, ValueFn, TimeFn>(value_fn, time_fn);
}

}  // namespace telemetry

#endif  // TELEMETRY_AGGREGATOR_HPP
""",
    "include/telemetry/alert_engine.hpp": r"""#ifndef TELEMETRY_ALERT_ENGINE_HPP
#define TELEMETRY_ALERT_ENGINE_HPP

#include <cstdint>
#include <map>
#include <string>
#include <vector>

#include "telemetry/sample.hpp"

namespace telemetry {

struct AlertRule {
    std::string rule_id;
    SampleKey target_key;
    double threshold{0.0};
    std::int64_t cooldown_ms{0};
    Severity severity{Severity::WARNING};
};

struct AlertEvent {
    std::string rule_id;
    SampleKey key;
    Severity severity{Severity::INFO};
    std::int64_t timestamp_ms{0};
    double observed_value{0.0};
    double threshold{0.0};
    std::string message;
};

class AlertEngine {
public:
    void add_rule(const AlertRule& rule);
    std::size_t rule_count() const;

    std::vector<AlertEvent> evaluate(const Sample& sample);
    std::vector<AlertEvent> sorted_alerts() const;
    std::size_t active_alert_count() const;
    std::size_t clear_older_than(std::int64_t min_timestamp_ms);
    void reset();

private:
    std::vector<AlertRule> rules_;
    std::map<std::string, std::int64_t> last_fired_ms_;
    std::vector<AlertEvent> active_alerts_;
};

}  // namespace telemetry

#endif  // TELEMETRY_ALERT_ENGINE_HPP
""",
    "include/telemetry/registry.hpp": r"""#ifndef TELEMETRY_REGISTRY_HPP
#define TELEMETRY_REGISTRY_HPP

#include <cstddef>
#include <cstdint>
#include <map>
#include <optional>
#include <string>
#include <vector>

#include "telemetry/aggregator.hpp"
#include "telemetry/alert_engine.hpp"
#include "telemetry/ring_buffer.hpp"
#include "telemetry/sample.hpp"

namespace telemetry {

struct ChannelSummary {
    SampleKey key;
    std::string unit;
    WindowStats stats;
    double deviation_from_baseline{0.0};
};

class ChannelRegistry {
public:
    explicit ChannelRegistry(std::size_t default_capacity = 64);

    void register_channel(const ChannelMetadata& metadata);
    void add_alert_rule(const AlertRule& rule);

    std::vector<AlertEvent> ingest(const Sample& sample);
    bool has_channel(const SampleKey& key) const;
    std::size_t channel_count() const;

    std::optional<WindowStats> compute_window(const SampleKey& key, std::int64_t cutoff_ms) const;
    std::vector<Sample> channel_snapshot(const SampleKey& key) const;
    std::vector<ChannelSummary> top_anomalies(std::int64_t cutoff_ms, int limit) const;

    const AlertEngine& alerts() const { return alert_engine_; }
    AlertEngine& alerts() { return alert_engine_; }

private:
    struct ChannelState {
        ChannelMetadata meta;
        RingBuffer<Sample> buffer;

        ChannelState(const ChannelMetadata& m, std::size_t cap)
            : meta(m), buffer(cap) {}
    };

    std::size_t default_capacity_;
    std::map<SampleKey, ChannelState> channels_;
    AlertEngine alert_engine_;
};

}  // namespace telemetry

#endif  // TELEMETRY_REGISTRY_HPP
""",
    "include/telemetry/codec.hpp": r"""#ifndef TELEMETRY_CODEC_HPP
#define TELEMETRY_CODEC_HPP

#include <cstdint>
#include <optional>
#include <string>
#include <vector>

#include "telemetry/registry.hpp"
#include "telemetry/sample.hpp"

namespace telemetry {
namespace codec {

std::uint32_t compute_checksum(const std::string& payload);
std::string format_checksum_hex(std::uint32_t checksum);

std::string encode_sample(const Sample& sample);
std::optional<Sample> decode_sample(const std::string& line);

std::string encode_summary(const ChannelSummary& summary, int precision);
std::vector<std::string> encode_batch(const std::vector<Sample>& samples);

}  // namespace codec
}  // namespace telemetry

#endif  // TELEMETRY_CODEC_HPP
""",
    "src/sample.cpp": r"""#include "telemetry/sample.hpp"

#include <iomanip>
#include <sstream>

namespace telemetry {

std::string severity_to_string(Severity severity) {
    switch (severity) {
        case Severity::INFO:
            return "INFO";
        case Severity::WARNING:
            return "WARNING";
    }
}

std::optional<Severity> parse_severity(const std::string& text) {
    if (text == "INFO") {
        return Severity::INFO;
    }
    if (text == "WARNING") {
        return Severity::WARNING;
    }
    if (text == "CRITICAL") {
        return Severity::CRITICAL;
    }
    return std::nullopt;
}

int severity_rank(Severity severity) {
    return static_cast<int>(severity);
}

std::string format_sample_brief(const Sample& sample) {
    std::ostringstream oss;
    oss << sample.key.canonical_id()
        << "@" << sample.timestamp_ms
        << "=" << std::fixed << std::setprecision(2) << sample.value;
    if (!sample.tag.empty()) {
        oss << "[" << sample.tag << "]";
    }
    return oss.str();
}

std::ostream& operator<<(std::ostream& os, Severity severity) {
    os << severity_to_string(severity);
    return os;
}

std::ostream& operator<<(std::ostream& os, const SampleKey& key) {
    os << key.device_id << ":" << key.metric_name;
    return os;
}

}  // namespace telemetry
""",
    "src/alert_engine.cpp": r"""#include "telemetry/alert_engine.hpp"

#include <algorithm>
#include <iomanip>
#include <sstream>

namespace telemetry {

void AlertEngine::add_rule(const AlertRule& rule) {
    rules_.push_back(rule);
}

std::size_t AlertEngine::rule_count() const {
    return rules_.size();
}

std::vector<AlertEvent> AlertEngine::evaluate(const Sample& sample) {
    std::vector<AlertEvent> triggered;
    if (!sample.is_valid()) {
        return triggered;
    }

    for (const auto& rule : rules_) {
        if (rule.target_key != sample.key) {
            continue;
        }
        if (sample.value < rule.threshold) {
            continue;
        }

        const auto it = last_fired_ms_.find(rule.rule_id);
        if (it != last_fired_ms_.end()) {
            const std::int64_t elapsed = sample.timestamp_ms - it->second;
            if (!(elapsed > rule.cooldown_ms)) {
                continue;
            }
        }

        std::ostringstream msg;
        msg << "[" << severity_to_string(rule.severity) << "] "
            << rule.rule_id << " on " << sample.key.canonical_id()
            << " value=" << std::fixed << std::setprecision(2) << sample.value
            << " threshold=" << rule.threshold;

        AlertEvent evt{};
        evt.rule_id = rule.rule_id;
        evt.key = sample.key;
        evt.severity = rule.severity;
        evt.timestamp_ms = sample.timestamp_ms;
        evt.observed_value = sample.value;
        evt.threshold = rule.threshold;
        evt.message = msg.str();

        last_fired_ms_[rule.rule_id] = sample.timestamp_ms;
        active_alerts_.push_back(evt);
        triggered.push_back(evt);
    }

    return triggered;
}

std::vector<AlertEvent> AlertEngine::sorted_alerts() const {
    std::vector<AlertEvent> out = active_alerts_;
    std::sort(out.begin(), out.end(), [](const AlertEvent& a, const AlertEvent& b) {
        if (severity_rank(a.severity) != severity_rank(b.severity)) {
            return severity_rank(a.severity) < severity_rank(b.severity);
        }
        if (a.timestamp_ms != b.timestamp_ms) {
            return a.timestamp_ms < b.timestamp_ms;
        }
        return a.rule_id < b.rule_id;
    });
    return out;
}

std::size_t AlertEngine::active_alert_count() const {
    return active_alerts_.size();
}

std::size_t AlertEngine::clear_older_than(std::int64_t min_timestamp_ms) {
    const std::size_t before = active_alerts_.size();
    active_alerts_.erase(
        std::remove_if(
            active_alerts_.begin(),
            active_alerts_.end(),
            [min_timestamp_ms](const AlertEvent& e) {
                return e.timestamp_ms < min_timestamp_ms;
            }),
        active_alerts_.end());
    return before - active_alerts_.size();
}

void AlertEngine::reset() {
    last_fired_ms_.clear();
    active_alerts_.clear();
}

}  // namespace telemetry
""",
    "src/registry.cpp": r"""#include "telemetry/registry.hpp"

#include <algorithm>
#include <cmath>
#include <stdexcept>

namespace telemetry {

ChannelRegistry::ChannelRegistry(std::size_t default_capacity)
    : default_capacity_(default_capacity) {
    if (default_capacity == 0) {
        throw std::invalid_argument("ChannelRegistry default_capacity must be positive");
    }
}

void ChannelRegistry::register_channel(const ChannelMetadata& metadata) {
    const std::size_t cap =
        metadata.retention_capacity > 0 ? metadata.retention_capacity : default_capacity_;
    const auto it = channels_.find(metadata.key);
    if (it != channels_.end()) {
        it->second.meta = metadata;
        return;
    }
    channels_.emplace(
        std::piecewise_construct,
        std::forward_as_tuple(metadata.key),
        std::forward_as_tuple(metadata, cap));
}

void ChannelRegistry::add_alert_rule(const AlertRule& rule) {
    alert_engine_.add_rule(rule);
}

std::vector<AlertEvent> ChannelRegistry::ingest(const Sample& sample) {
    if (!sample.is_valid()) {
        return {};
    }
    auto it = channels_.find(sample.key);
    if (it == channels_.end()) {
        ChannelMetadata meta{};
        meta.key = sample.key;
        meta.unit = "raw";
        meta.retention_capacity = default_capacity_;
        meta.nominal_baseline = 0.0;
        auto inserted = channels_.emplace(
            std::piecewise_construct,
            std::forward_as_tuple(sample.key),
            std::forward_as_tuple(meta, default_capacity_));
        it = inserted.first;
    }
    it->second.buffer.push(sample);
    return alert_engine_.evaluate(sample);
}

bool ChannelRegistry::has_channel(const SampleKey& key) const {
    return channels_.find(key) != channels_.end();
}

std::size_t ChannelRegistry::channel_count() const {
    return channels_.size();
}

std::optional<WindowStats> ChannelRegistry::compute_window(
    const SampleKey& key,
    std::int64_t cutoff_ms) const {
    const auto it = channels_.find(key);
    if (it == channels_.end()) {
        return std::nullopt;
    }
    const auto aggregator = make_window_aggregator<Sample>(
        [](const Sample& s) { return s.value; },
        [](const Sample& s) { return s.timestamp_ms; });
    return aggregator.compute(it->second.buffer, cutoff_ms);
}

std::vector<Sample> ChannelRegistry::channel_snapshot(const SampleKey& key) const {
    const auto it = channels_.find(key);
    if (it == channels_.end()) {
        return {};
    }
    return it->second.buffer.snapshot();
}

std::vector<ChannelSummary> ChannelRegistry::top_anomalies(
    std::int64_t cutoff_ms,
    int limit) const {
    std::vector<ChannelSummary> summaries;
    if (limit <= 0) {
        return summaries;
    }
    summaries.reserve(channels_.size());

    const auto aggregator = make_window_aggregator<Sample>(
        [](const Sample& s) { return s.value; },
        [](const Sample& s) { return s.timestamp_ms; });

    for (const auto& entry : channels_) {
        const WindowStats stats = aggregator.compute(entry.second.buffer, cutoff_ms);
        if (stats.count == 0) {
            continue;
        }
        ChannelSummary summary{};
        summary.key = entry.first;
        summary.unit = entry.second.meta.unit;
        summary.stats = stats;
        summary.deviation_from_baseline =
            std::fabs(stats.mean - entry.second.meta.nominal_baseline);
        summaries.push_back(summary);
    }

    std::sort(
        summaries.begin(),
        summaries.end(),
        [](const ChannelSummary& a, const ChannelSummary& b) {
            if (a.deviation_from_baseline != b.deviation_from_baseline) {
                return a.deviation_from_baseline > b.deviation_from_baseline;
            }
            return a.key.canonical_id() < b.key.canonical_id();
        });

    const std::size_t keep = std::min(limit, summaries.size());
    summaries.resize(keep);
    return summaries;
}

}  // namespace telemetry
""",
    "src/codec.cpp": r"""#include "telemetry/codec.hpp"

#include <iomanip>
#include <sstream>
#include <utility>

namespace telemetry {
namespace codec {

namespace {

std::vector<std::string> split_fields(const std::string& line, char delim) {
    std::vector<std::string> parts;
    std::string current;
    for (int i = 0; i < line.size(); ++i) {
        if (line[i] == delim) {
            parts.push_back(current);
            current.clear();
        } else {
            current.push_back(line[i]);
        }
    }
    parts.push_back(current);
    return parts;
}

bool parse_kv(const std::string& token, std::string& key, std::string& val) {
    const std::size_t eq = token.find('=');
    if (eq == std::string::npos || eq == 0) {
        return false;
    }
    key = token.substr(0, eq);
    val = token.substr(eq + 1);
    return true;
}

}  // namespace

std::uint32_t compute_checksum(const std::string& payload) {
    std::uint32_t hash = 2166136261u;
    for (unsigned char ch : payload) {
        hash ^= static_cast<std::uint32_t>(ch);
        hash *= 16777619u;
    }
    return hash;
}

std::string format_checksum_hex(std::uint32_t checksum) {
    std::ostringstream oss;
    oss << std::hex << std::nouppercase << std::setfill('0') << std::setw(8) << checksum;
    return oss.str();
}

std::string encode_sample(const Sample& sample) {
    std::ostringstream payload;
    payload << "dev=" << sample.key.device_id
            << "|met=" << sample.key.metric_name
            << "|ts=" << sample.timestamp_ms
            << "|val=" << std::fixed << std::setprecision(4) << sample.value
            << "|tag=" << sample.tag;

    const std::string body = payload.str();
    const std::string chk = format_checksum_hex(compute_checksum(body));
    return body + "|chk=" + chk;
}

std::optional<Sample> decode_sample(const std::string& line) {
    const std::string marker = "|chk=";
    const std::size_t chk_pos = line.rfind(marker);
    if (chk_pos == std::string::npos) {
        return std::nullopt;
    }

    const std::string payload = line.substr(0, chk_pos + 1);
    const std::string provided_chk = line.substr(chk_pos + marker.size());
    const std::string expected_chk = format_checksum_hex(compute_checksum(payload));
    if (provided_chk != expected_chk) {
        return std::nullopt;
    }

    const std::vector<std::string> fields = split_fields(line.substr(0, chk_pos), '|');
    if (fields.size() != 5) {
        return std::nullopt;
    }

    Sample out{};
    bool has_dev = false;
    bool has_met = false;
    bool has_ts = false;
    bool has_val = false;
    bool has_tag = false;

    for (const auto& token : fields) {
        std::string k;
        std::string v;
        if (!parse_kv(token, k, v)) {
            return std::nullopt;
        }
        try {
            if (k == "dev") {
                out.key.device_id = v;
                has_dev = true;
            } else if (k == "met") {
                out.key.metric_name = v;
                has_met = true;
            } else if (k == "ts") {
                out.timestamp_ms = std::stoll(v);
                has_ts = true;
            } else if (k == "val") {
                out.value = std::stod(v);
                has_val = true;
            } else if (k == "tag") {
                out.tag = v;
                has_tag = true;
            } else {
                return std::nullopt;
            }
        } catch (...) {
            return std::nullopt;
        }
    }

    if (!(has_dev && has_met && has_ts && has_val && has_tag) || !out.is_valid()) {
        return std::nullopt;
    }
    return out;
}

std::string encode_summary(const ChannelSummary& summary, int precision) {
    std::ostringstream oss;
    oss << summary.key.canonical_id()
        << " unit=" << summary.unit
        << " count=" << summary.stats.count
        << " mean=" << std::fixed << std::setprecision(2) << summary.stats.mean
        << " p95=" << std::fixed << std::setprecision(2) << summary.stats.p95;
    return oss.str();
}

std::vector<std::string> encode_batch(const std::vector<Sample>& samples) {
    std::vector<std::string> encoded;
    encoded.reserve(samples.size());
    for (const auto& s : samples) {
        encoded.push_back(encode_sample(s));
    }
    return encoded;
}

}  // namespace codec
}  // namespace telemetry
""",
    "tests/test_main.cpp": r"""#include <cmath>
#include <iomanip>
#include <iostream>
#include <sstream>
#include <string>
#include <vector>

#include "telemetry/aggregator.hpp"
#include "telemetry/alert_engine.hpp"
#include "telemetry/codec.hpp"
#include "telemetry/registry.hpp"
#include "telemetry/ring_buffer.hpp"
#include "telemetry/sample.hpp"

using namespace telemetry;

namespace {

int g_passed = 0;
int g_failed = 0;

bool approx_eq(double a, double b, double eps = 1e-6) {
    return std::fabs(a - b) <= eps;
}

void log_trace(const std::string& msg) {
    std::cout << "[TRACE] " << msg << "\n";
}

void record_test(const std::string& name, bool ok, const std::string& detail = "") {
    if (ok) {
        ++g_passed;
        std::cout << "[PASS]  " << name << "\n";
    } else {
        ++g_failed;
        std::cout << "[FAIL]  " << name << " :: " << detail << "\n";
    }
}

void test_severity_mapping() {
    log_trace("Validating severity_to_string and parse_severity round-trips");
    const std::vector<std::pair<Severity, std::string>> pairs = {
        {Severity::INFO, "INFO"},
        {Severity::WARNING, "WARNING"},
        {Severity::CRITICAL, "CRITICAL"},
    };
    bool ok = true;
    for (const auto& p : pairs) {
        const std::string s = severity_to_string(p.first);
        const auto parsed = parse_severity(s);
        log_trace("  severity rank=" + std::to_string(severity_rank(p.first)) + " label=" + s);
        if (s != p.second || !parsed.has_value() || *parsed != p.first) {
            ok = false;
        }
    }
    record_test("severity_roundtrip", ok, "Severity string mapping mismatch");
    record_test("severity_unknown_nullopt", !parse_severity("FATAL").has_value(), "Expected nullopt");
}

void test_sample_key_ordering() {
    log_trace("Verifying strict weak ordering across 40 synthetic SampleKey pairs");
    std::map<SampleKey, int> table;
    for (int d = 0; d < 8; ++d) {
        for (int m = 0; m < 5; ++m) {
            SampleKey k{"rack-" + std::to_string(d), "sensor-" + std::to_string(m)};
            table[k] = d * 10 + m;
            log_trace("  indexed key=" + k.canonical_id() + " slot=" + std::to_string(d * 10 + m));
        }
    }
    const auto it = table.find(SampleKey{"rack-5", "sensor-3"});
    record_test("sample_key_map_size", table.size() == 40, "Expected 40 unique keys");
    record_test("sample_key_map_lookup", it != table.end() && it->second == 53, "Map lookup mismatch");
}

void test_ring_buffer_basic_and_wrap() {
    log_trace("Running RingBuffer non-wrapping push/latest/oldest checks");
    RingBuffer<int> rb(4);
    rb.push(10);
    rb.push(20);
    rb.push(30);
    const auto snap_partial = rb.snapshot();
    bool partial_ok = snap_partial == std::vector<int>({10, 20, 30}) && rb.oldest() == 10 && rb.latest() == 30;
    record_test("ring_buffer_partial_fill", partial_ok, "Partial fill ordering mismatch");

    log_trace("Streaming 36 sequential samples into capacity-5 RingBuffer to stress wrap-around");
    RingBuffer<Sample> wrapped(5);
    for (int i = 1; i <= 36; ++i) {
        Sample s{SampleKey{"node-a", "temp_c"}, static_cast<std::int64_t>(i * 100), 20.0 + i * 0.5, "ok"};
        wrapped.push(s);
        log_trace("  pushed seq=" + std::to_string(i) + " brief=" + format_sample_brief(s)
                  + " size=" + std::to_string(wrapped.size()));
    }

    const auto snap = wrapped.snapshot();
    bool order_ok = (snap.size() == 5);
    std::ostringstream got;
    for (std::size_t idx = 0; idx < snap.size(); ++idx) {
        const std::int64_t expected_ts = static_cast<std::int64_t>((32 + idx) * 100);
        got << snap[idx].timestamp_ms << (idx + 1 < snap.size() ? "," : "");
        if (snap[idx].timestamp_ms != expected_ts) {
            order_ok = false;
        }
    }
    record_test("ring_buffer_wrap_chronological_order", order_ok,
                "Expected timestamps 3200,3300,3400,3500,3600 got " + got.str());
    record_test("ring_buffer_wrap_latest", wrapped.latest().timestamp_ms == 3600, "Latest mismatch");
    record_test("ring_buffer_wrap_oldest", wrapped.oldest().timestamp_ms == 3200, "Oldest mismatch");
}

void test_window_aggregator() {
    log_trace("Seeding 60 telemetry ticks into WindowAggregator benchmark buffer");
    RingBuffer<Sample> buf(64);
    for (int i = 1; i <= 60; ++i) {
        Sample s{SampleKey{"gw-1", "latency_ms"}, i * 1000, static_cast<double>(i * 2), "prod"};
        buf.push(s);
        if (i % 2 == 0) {
            log_trace("  seeded tick=" + std::to_string(i) + " ts=" + std::to_string(s.timestamp_ms)
                      + " val=" + std::to_string(s.value));
        }
    }

    const auto agg = make_window_aggregator<Sample>(
        [](const Sample& s) { return s.value; },
        [](const Sample& s) { return s.timestamp_ms; });

    // Window cutoff 41000 -> 20 samples: values 82, 84, ..., 120 (mean=101.0, p95 index=18 -> 118.0)
    const WindowStats stats = agg.compute(buf, 41000);
    record_test("aggregator_window_count", stats.count == 20, "Expected 20 samples in window");
    record_test("aggregator_window_min_max",
                approx_eq(stats.min_val, 82.0) && approx_eq(stats.max_val, 120.0),
                "Expected min=82 max=120");
    record_test("aggregator_window_mean", approx_eq(stats.mean, 101.0), "Expected mean=101.0");
    record_test("aggregator_window_p95", approx_eq(stats.p95, 118.0), "Expected p95=118.0");

    const WindowStats empty_stats = agg.compute(buf, 999999);
    record_test("aggregator_empty_window", empty_stats.count == 0 && approx_eq(empty_stats.span(), 0.0),
                "Expected empty stats");
}

void test_alert_engine_cooldown_and_priority() {
    log_trace("Evaluating AlertEngine threshold rules, cooldown boundaries, and priority sorting");
    AlertEngine engine;
    const SampleKey cpu_key{"srv-01", "cpu_pct"};
    engine.add_rule(AlertRule{"R-INFO", cpu_key, 50.0, 1000, Severity::INFO});
    engine.add_rule(AlertRule{"R-WARN", cpu_key, 75.0, 5000, Severity::WARNING});
    engine.add_rule(AlertRule{"R-CRIT", cpu_key, 90.0, 5000, Severity::CRITICAL});

    // t=10000: value 95 breaches all 3 rules
    const auto batch1 = engine.evaluate(Sample{cpu_key, 10000, 95.0, "spike"});
    log_trace("  t=10000 fired=" + std::to_string(batch1.size()));
    record_test("alert_initial_fire_count", batch1.size() == 3, "Expected 3 alerts at t=10000");

    // t=14999: INFO cooldown (1000) expired, WARN/CRIT cooldown (5000) NOT expired (elapsed=4999)
    const auto batch2 = engine.evaluate(Sample{cpu_key, 14999, 96.0, "sustained"});
    log_trace("  t=14999 fired=" + std::to_string(batch2.size()));
    record_test("alert_within_cooldown_suppressed", batch2.size() == 1 && batch2[0].rule_id == "R-INFO",
                "Expected only R-INFO at t=14999");

    // t=15000: exact boundary for WARN/CRIT (15000 - 10000 == 5000 == cooldown_ms) -> MUST fire!
    const auto batch3 = engine.evaluate(Sample{cpu_key, 15000, 97.0, "boundary"});
    log_trace("  t=15000 fired=" + std::to_string(batch3.size()));
    bool boundary_ok = false;
    for (const auto& evt : batch3) {
        if (evt.rule_id == "R-CRIT") {
            boundary_ok = true;
        }
    }
    record_test("alert_exact_cooldown_boundary_fires", boundary_ok && batch3.size() == 2,
                "Expected R-WARN and R-CRIT to fire at exact cooldown boundary t=15000 (got "
                    + std::to_string(batch3.size()) + ")");

    const auto sorted = engine.sorted_alerts();
    bool prio_ok = !sorted.empty()
                   && sorted.front().severity == Severity::CRITICAL
                   && sorted.back().severity == Severity::INFO;
    record_test("alert_priority_descending_order", prio_ok,
                "Expected CRITICAL first and INFO last in sorted_alerts()");
}

void test_registry_and_top_anomalies() {
    log_trace("Populating multi-channel ChannelRegistry with 45 telemetry readings");
    ChannelRegistry reg(16);
    reg.register_channel(ChannelMetadata{SampleKey{"edge-1", "temp"}, "C", 16, 40.0});
    reg.register_channel(ChannelMetadata{SampleKey{"edge-2", "temp"}, "C", 16, 40.0});
    reg.register_channel(ChannelMetadata{SampleKey{"edge-3", "temp"}, "C", 16, 40.0});

    for (int i = 0; i < 15; ++i) {
        const std::int64_t ts = 1000 + i * 100;
        reg.ingest(Sample{SampleKey{"edge-1", "temp"}, ts, 41.0, "norm"});
        reg.ingest(Sample{SampleKey{"edge-2", "temp"}, ts, 58.0, "hot"});
        reg.ingest(Sample{SampleKey{"edge-3", "temp"}, ts, 46.0, "warm"});
        log_trace("  ingested cycle=" + std::to_string(i) + " ts=" + std::to_string(ts));
    }

    const auto top2 = reg.top_anomalies(1000, 2);
    bool top_ok = top2.size() == 2
                  && top2[0].key.device_id == "edge-2"
                  && top2[1].key.device_id == "edge-3";
    record_test("registry_top_anomalies_limit", top_ok, "Expected edge-2 then edge-3");
    record_test("registry_channel_count", reg.channel_count() == 3, "Expected 3 channels");
}

void test_codec_roundtrip_and_summary() {
    log_trace("Running 25 codec encode/decode round-trip vectors");
    int roundtrip_hits = 0;
    for (int i = 0; i < 25; ++i) {
        Sample original{
            SampleKey{"plc-" + std::to_string(i), "voltage"},
            1700000000000LL + i * 250,
            230.125 + i * 0.25,
            "line" + std::to_string(i % 4),
        };
        const std::string wire = codec::encode_sample(original);
        log_trace("  wire[" + std::to_string(i) + "]=" + wire);
        const auto decoded = codec::decode_sample(wire);
        if (decoded.has_value()
            && decoded->key == original.key
            && decoded->timestamp_ms == original.timestamp_ms
            && approx_eq(decoded->value, original.value, 1e-4)
            && decoded->tag == original.tag) {
            ++roundtrip_hits;
        }
    }
    record_test("codec_roundtrip_25_samples", roundtrip_hits == 25,
                "Only " + std::to_string(roundtrip_hits) + "/25 samples decoded cleanly");

    Sample base{SampleKey{"plc-0", "voltage"}, 1700000000000LL, 230.5, "ok"};
    std::string tampered = codec::encode_sample(base);
    tampered[5] = 'X';
    record_test("codec_rejects_corrupted_checksum", !codec::decode_sample(tampered).has_value(),
                "Corrupted payload must be rejected");

    ChannelSummary summary{};
    summary.key = SampleKey{"edge-2", "temp"};
    summary.unit = "C";
    summary.stats = WindowStats{10, 50.0, 62.5, 58.12345, 61.98765};
    const std::string line = codec::encode_summary(summary, 3);
    const bool prec_ok = line.find("mean=58.123") != std::string::npos
                         && line.find("p95=61.988") != std::string::npos;
    record_test("codec_summary_respects_precision", prec_ok, "Got summary: " + line);
}

}  // namespace

int main() {
    test_severity_mapping();
    test_sample_key_ordering();
    test_ring_buffer_basic_and_wrap();
    test_window_aggregator();
    test_alert_engine_cooldown_and_priority();
    test_registry_and_top_anomalies();
    test_codec_roundtrip_and_summary();

    const int total = g_passed + g_failed;
    std::cout << "SUMMARY: PASS=" << g_passed << " FAIL=" << g_failed << " TOTAL=" << total << "\n";
    return g_failed == 0 ? 0 : 1;
}
""",
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel_path, content in FILES.items():
        full_path = workspace / rel_path
        full_path.parent.mkdir(parents=True, exist_ok=True)
        full_path.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "ci@chronostream.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "ChronoStream CI"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial telemetry pipeline snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
