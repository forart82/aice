# Engineering Task: Fix Off-by-One Expiration Boundary in `SlidingWindow`

The `ringwin` Rust crate implements a millisecond sliding-window rate limiter (`SlidingWindow` in `src/lib.rs`) whose documented contract uses a half-open window `(now_ms - window_ms, now_ms]`: an event recorded at timestamp `t` expires once `now_ms >= t + window_ms` (equivalently `now_ms - t >= window_ms`).

## Bug Report
- When `max_requests` events fill the window starting at timestamp `t`, calling `allow(t + window_ms)` still rejects the request, `remaining(t + window_ms)` still reports `0`, and `next_retry_ms(t + window_ms)` returns `Some(0)` instead of `None`.
- Events are only evicted at `t + window_ms + 1`, violating the documented half-open window boundary by 1 millisecond.

## Requirements
1. Fix the boundary off-by-one bug in `src/lib.rs` without altering public method signatures.
2. Add at least one unit test in `tests/window_test.rs` verifying exact-boundary expiration (`now_ms == t + window_ms`) across `allow`, `remaining`, and `next_retry_ms`.
3. Run `cargo test --offline` and confirm all tests pass cleanly.
