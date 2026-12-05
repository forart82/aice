# Fix C++17 Ring-Buffer Build Failures and Failing Tests

This C++17 project (`include/`, `src/`, `tests/`, `Makefile`) currently fails to compile cleanly under `make test` (`-Wall -Wextra -Werror`) and contains logic bugs in the ring buffer and telemetry aggregator.

## Requirements
1. Run `make test` to inspect all compiler warnings/errors and failing assertions.
2. Fix all compiler warnings/errors cleanly without relaxing `-Wall -Wextra -Werror` in `Makefile`:
   - Resolve signed/unsigned comparison, missing return, and const-correctness issues across `include/ring_buffer.hpp`, `src/aggregator.cpp`, and `src/parser.cpp`.
3. Fix the runtime bugs:
   - `RingBuffer::push` must overwrite the oldest element when full (advancing `head_`) and keep `size()` clamped at `capacity()`.
   - `Aggregator::p95` must compute the 95th percentile from a sorted copy of samples using nearest-rank indexing (`ceil(0.95 * n) - 1`).
4. Ensure `make clean && make test` compiles with zero warnings and passes all tests before finishing.
