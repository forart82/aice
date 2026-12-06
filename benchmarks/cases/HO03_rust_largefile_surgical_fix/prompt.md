# Fix Three Production Bugs in `telemetric` Query Engine and Binary Frame Codec

Our `telemetric` Rust crate provides a telemetry filter query engine (`src/query.rs`), a framed binary record codec (`src/codec.rs`), and an end-to-end streaming filter pipeline (`src/lib.rs`). Several regression reports came in from production telemetry ingestion and are currently reproduced by failing tests in `tests/integration_test.rs`.

## Reported Issues

1. **Chained subtraction and division evaluate with wrong associativity (`src/query.rs`):**
   - Expressions with chained `-` or `/` operators evaluate right-to-left instead of standard left-to-right associativity.
   - For example, `100 - 30 - 20` evaluates to `90` instead of `50`, `100 - 40 + 10` evaluates to `50` instead of `70`, and `100 / 10 / 2` evaluates to `20` instead of `5`.
   - Fix additive (`+`, `-`) and multiplicative (`*`, `/`, `%`) parsing so all operators at the same precedence level associate strictly left-to-right.

2. **Glob wildcard (`~=`) matching fails on repeated substrings (`src/query.rs`):**
   - Patterns containing `*` fail to match valid strings when the character or substring following `*` occurs earlier in the target string before the true match position.
   - For example, `service ~= "*.svc.prod"` wrongly evaluates to `false` for `"orders.svc.staging.svc.prod"`, and `tags.msg ~= "*err*timeout"` wrongly evaluates to `false` for `"err: retry err: timeout"`.
   - Fix glob matching so arbitrary combinations of `*` (zero or more characters) and `?` (any single character) match accurately with proper backtracking and without stack overflow on long inputs.

3. **Streaming binary frame decoder errors on split CRC-32 trailer boundaries (`src/codec.rs`):**
   - When checksummed frames are fed incrementally into `StreamingFrameDecoder` across arbitrary chunk boundaries (including 1-byte-at-a-time or splits inside the trailing 4-byte CRC-32 checksum), `next_frame()` prematurely returns `Err(CodecError::UnexpectedEof)` instead of returning `Ok(None)` to wait for the remaining bytes.
   - Ensure `StreamingFrameDecoder::next_frame()` only attempts to decode and drain a frame once the entire header, payload, **and** optional checksum trailer are available in the internal buffer, preserving all buffered bytes cleanly when more data is needed.

## Requirements
1. Run `cargo test` to reproduce the failing regression tests.
2. Fix all three root causes cleanly without breaking existing public APIs or unrelated functionality.
3. Add edge-case unit/integration tests covering chained mixed arithmetic (`-`/`+` and `/`/`*`/`%`), multi-wildcard glob patterns (`*` and `?`), and byte-by-byte / split-trailer streaming decoding across both uncompressed and RLE-compressed checksummed frames.
4. Ensure `cargo test` passes with zero warnings or failures.
