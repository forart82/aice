# Telemetry Pipeline Build & Test Recovery

After a recent refactor across the C++17 telemetry library (`include/telemetry/` and `src/`), `make test` fails to compile under our strict compiler flags (`-std=c++17 -Wall -Wextra -Werror`), and several runtime behavioral regressions were introduced.

## Requirements
1. Run `make test` and diagnose all compiler errors and `-Werror` warnings across headers and translation units.
2. Do **not** modify `Makefile`, relax compiler warning flags, or add diagnostic-suppression pragmas (`#pragma GCC diagnostic`).
3. Fix all compilation errors and runtime test failures so `make clean && make test` compiles with zero warnings and passes every test in `tests/test_main.cpp`.
4. Ensure all module contracts documented in `README.md` (ring-buffer chronological wrap-around, sliding-window statistics, alert cooldown boundary & severity ordering, and line-protocol checksum verification) hold without weakening any test assertions.
