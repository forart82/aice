#!/usr/bin/env python3
"""Materializes a realistic multi-file C++17 project with noisy compiler & test output for RW04."""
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

    _w(ws, ".gitignore", "build/\n")
    _w(ws, "Makefile", """CXX := g++
CXXFLAGS := -std=c++17 -Wall -Wextra -Werror -Iinclude

.PHONY: test clean

build/test_runner: src/aggregator.cpp src/parser.cpp tests/test_all.cpp include/ring_buffer.hpp include/aggregator.hpp include/parser.hpp
\t@mkdir -p build
\t$(CXX) $(CXXFLAGS) src/aggregator.cpp src/parser.cpp tests/test_all.cpp -o build/test_runner

test: build/test_runner
\t./build/test_runner

clean:
\trm -rf build
""")

    _w(ws, "include/ring_buffer.hpp", """#pragma once
#include <cstddef>
#include <stdexcept>
#include <vector>

template <typename T>
class RingBuffer {
public:
    explicit RingBuffer(std::size_t capacity)
        : buf_(capacity), cap_(capacity), head_(0), count_(0) {
        if (capacity == 0) {
            throw std::invalid_argument("capacity must be > 0");
        }
    }

    void push(const T& value) {
        std::size_t idx = (head_ + count_) % cap_;
        buf_[idx] = value;
        if (count_ < cap_) {
            ++count_;
        } else {
            // BUG: forgot to advance head_ when overwriting oldest element!
        }
    }

    T at(std::size_t i) const {
        if (i >= count_) {
            throw std::out_of_range("index out of range");
        }
        return buf_[(head_ + i) % cap_];
    }

    std::size_t size() const { return count_; }
    std::size_t capacity() const { return cap_; }

    std::vector<T> snapshot() const {
        std::vector<T> out;
        out.reserve(count_);
        // BUG (compiler -Werror): signed int compared with unsigned std::size_t
        for (int i = 0; i < count_; ++i) {
            out.push_back(at(i));
        }
        return out;
    }

private:
    std::vector<T> buf_;
    std::size_t cap_;
    std::size_t head_;
    std::size_t count_;
};
""")

    _w(ws, "include/aggregator.hpp", """#pragma once
#include "ring_buffer.hpp"
#include <cstddef>

class LatencyAggregator {
public:
    explicit LatencyAggregator(std::size_t window);
    void record(int latency_ms);
    int mean() const;
    int p95() const;
    std::size_t count() const;

private:
    RingBuffer<int> window_;
};
""")

    _w(ws, "src/aggregator.cpp", """#include "aggregator.hpp"
#include <algorithm>
#include <cmath>
#include <numeric>

LatencyAggregator::LatencyAggregator(std::size_t window) : window_(window) {}

void LatencyAggregator::record(int latency_ms) {
    window_.push(latency_ms);
}

std::size_t LatencyAggregator::count() const {
    return window_.size();
}

int LatencyAggregator::mean() const {
    auto vals = window_.snapshot();
    if (vals.empty()) {
        return 0;
    }
    long long sum = 0;
    // BUG (compiler -Werror): unused parameter/variable & signed comparison
    int unused_tag = 42;
    for (int i = 0; i < vals.size(); ++i) {
        sum += vals[i];
    }
    return static_cast<int>(sum / static_cast<long long>(vals.size()));
}

int LatencyAggregator::p95() const {
    auto vals = window_.snapshot();
    if (vals.empty()) {
        return 0;
    }
    // BUG: forgets to sort vals before indexing and uses wrong index formula
    std::size_t idx = vals.size() / 2;
    return vals[idx];
}
""")

    _w(ws, "include/parser.hpp", """#pragma once
#include <string>
#include <vector>

std::vector<int> parse_latency_lines(const std::string& raw, bool ignore_invalid);
""")

    _w(ws, "src/parser.cpp", """#include "parser.hpp"
#include <sstream>

std::vector<int> parse_latency_lines(const std::string& raw, bool ignore_invalid) {
    std::vector<int> out;
    std::istringstream iss(raw);
    std::string line;
    while (std::getline(iss, line)) {
        if (line.empty()) continue;
        try {
            int v = std::stoi(line);
            if (v >= 0) {
                out.push_back(v);
            }
        } catch (...) {
            if (!ignore_invalid) {
                throw;
            }
        }
    }
    return out;
}
""")

    _w(ws, "tests/test_all.cpp", """#include "aggregator.hpp"
#include "parser.hpp"
#include "ring_buffer.hpp"
#include <iostream>
#include <string>
#include <vector>

static int g_passed = 0;
static int g_failed = 0;

static void check(bool cond, const std::string& name) {
    if (cond) {
        ++g_passed;
        std::cout << "[PASS] " << name << "\\n";
    } else {
        ++g_failed;
        std::cout << "[FAIL] " << name << "\\n";
    }
}

int main() {
    RingBuffer<int> rb(3);
    rb.push(10);
    rb.push(20);
    rb.push(30);
    check(rb.snapshot() == std::vector<int>({10, 20, 30}), "ring_initial_fill");
    rb.push(40);
    check(rb.size() == 3, "ring_size_clamped");
    check(rb.snapshot() == std::vector<int>({20, 30, 40}), "ring_overwrite_oldest");
    rb.push(50);
    check(rb.snapshot() == std::vector<int>({30, 40, 50}), "ring_overwrite_second");

    LatencyAggregator agg(20);
    for (int v : {100, 10, 50, 20, 90, 30, 80, 40, 70, 60,
                  15, 25, 35, 45, 55, 65, 75, 85, 95, 200}) {
        agg.record(v);
    }
    check(agg.count() == 20, "agg_count_20");
    check(agg.p95() == 100, "agg_p95_nearest_rank");

    auto parsed = parse_latency_lines("12\\nbad\\n34\\n-5\\n56\\n", true);
    check(parsed == std::vector<int>({12, 34, 56}), "parser_ignores_invalid_and_negative");

    std::cout << "Summary: passed=" << g_passed << " failed=" << g_failed << "\\n";
    return g_failed == 0 ? 0 : 1;
}
""")

    subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=ws, check=True)
    subprocess.run(["git", "add", "."], cwd=ws, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial cpp ring buffer"], cwd=ws, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
