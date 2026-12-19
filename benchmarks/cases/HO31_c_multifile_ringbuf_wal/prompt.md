# C11 Write-Ahead Log & Ring Buffer Bugfix

You are working in `walring`, a strict C11 (`-Wall -Wextra -Werror`) CRC32-framed write-ahead log and byte ring buffer library.

## Repository Layout
- `include/wal_types.h` — Shared constants, magic bytes, status codes, and structs.
- `include/crc32.h`, `src/crc32.c` — Standard IEEE 802.3 CRC32 checksum.
- `include/ringbuf.h`, `src/ringbuf.c` — Fixed-capacity circular byte buffer.
- `include/wal.h`, `src/wal.c` — WAL frame encoder/decoder and replay recovery.
- `tests/test_wal.c` — C test runner outputting `SUMMARY: passed=<N> failed=<M>`.
- `Makefile` — Build/test commands (`make test`).

## Defects to Fix

1. **IEEE 802.3 CRC32 (`src/crc32.c`)**
   - `crc32_compute(data, len)` must compute the standard IEEE 802.3 CRC32 (polynomial `0xEDB88320u`, initial `0xFFFFFFFFu`, final XOR `0xFFFFFFFFu`). Currently the final XOR inversion is missing (check value for `"123456789"` must be `0xCBF43926u`).

2. **Ring buffer wraparound & bounds (`src/ringbuf.c`)**
   - `rb_write(rb, src, len)` must return `0` without mutating the buffer if `len > rb_free(rb)` (all-or-nothing atomic write). Currently it silently truncates and overwrites unread data when wrapping around.
   - `rb_read(rb, dst, len)` must read `min(len, rb_used(rb))` bytes cleanly across the end-of-buffer wrap boundary and advance `head` modulo `cap`.

3. **WAL frame encoding & magic validation (`src/wal.c`)**
   - Each WAL frame has a 12-byte little-endian header: `magic` (4B = `WAL_MAGIC` `0x57414C31u`), `payload_len` (4B), `crc32` (4B of payload only), followed by `payload_len` bytes of payload.
   - Currently `wal_encode_frame` writes `payload_len` in big-endian order instead of little-endian.
   - `wal_replay` must verify `magic == WAL_MAGIC` and `crc32 == crc32_compute(payload, payload_len)`. On a truncated header, truncated payload, bad magic, or CRC mismatch at the tail, stop cleanly, invoke the callback only for preceding valid frames, and set `*out_valid_bytes` to the exact byte offset where corruption/truncation began (so callers can truncate the WAL file there).

## Requirements
- Keep edits strictly scoped to `include/`, `src/`, and `tests/`.
- Compile cleanly with `gcc -std=c11 -Wall -Wextra -Werror -Iinclude`.
- Add **at least 4 new test functions** registered in `tests/test_wal.c` (increasing the `SUMMARY: passed=<N> failed=0` count from 8 to >= 12).
- Ensure `make test` exits 0 with `failed=0`.
