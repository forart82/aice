# Engineering Task: Fix 3 Production Bugs in `veloxrpc` Wire Codec & Policy Evaluator

The `example.com/veloxrpc` Go module implements a binary RPC framing codec, stream reassembler, policy expression evaluator, and request dispatcher. All existing baseline tests pass, but three production incidents have been traced to subtle defects in the codec and expression evaluator.

## Reported Bugs

### 1. Sensitive Header Flag Corrupts Indexed Header Decoding & Drops Redaction Metadata
- **Observed behavior:**
  - Encoding and then decoding a header block that contains a `HeaderField` with `Sensitive: true` fails with `ErrInvalidStaticIndex` whenever the header name is present in the static header table (for example, `"authorization"`, `"x-api-key"`, or `"cookie"`).
  - For sensitive headers whose names are literal (not in the static header table), decoding succeeds but silently resets `Sensitive` to `false`, causing `RedactSensitiveHeaders` and `Dispatcher.AuditHeaders` to emit raw secret values instead of `"[REDACTED]"`.
- **Expected behavior:**
  - In header block wire encoding, bit 7 (`0x80`) indicates a static-table indexed name, bit 6 (`0x40`) indicates `Sensitive`, and bits 0..5 (`0x3F`) hold the 1-based static table index.
  - `DecodeHeaderBlock` must decode indexed and literal sensitive headers without error and preserve each field's `Sensitive` boolean faithfully.

### 2. Multi-Chunk Stream Checksum Validation & Failed-Stream Cleanup
- **Observed behavior:**
  - Valid multi-chunk streams (`>= 2` frames) encoded via `EncodeMessageChunks(..., withChecksum=true)` fail in `StreamReassembler.PushFrame` with `ErrChecksumMismatch`.
  - Conversely, corruption introduced in earlier chunks of a multi-chunk stream is not covered by the checksum check.
  - When a stream fails checksum verification, the stale partial stream entry remains tracked in `StreamReassembler`, causing subsequent valid streams reusing that `StreamID` (starting at `Seq: 0`) to fail with `ErrOutOfOrderSeq`.
- **Expected behavior:**
  - When a final frame has both `FlagEndStream` and `FlagHasChecksum`, the trailing 4-byte big-endian CRC32-IEEE checksum must be verified against the **entire reassembled logical payload** across all chunks (excluding the 4-byte checksum trailer).
  - If checksum verification fails, `StreamReassembler` must remove the stream's partial state before returning `ErrChecksumMismatch`.

### 3. Logical `&&` and `||` Operators Do Not Short-Circuit
- **Observed behavior:**
  - Guarded policy expressions such as:
    - `req.size > 0 && (req.latency_ms / req.size) > 5` (when `req.size == 0`)
    - `has_header("x-api-version") && semver_gte(header("x-api-version"), "2.0.0")` (when `x-api-version` is absent)
    - `req.method == "GET" || (req.size > 0 && (req.latency_ms / req.size) < 10)` (when `req.method == "GET"` and `req.size == 0`)
    fail with runtime errors (`ErrDivisionByZero`, `ErrInvalidSemver`, `ErrTypeMismatch`) instead of short-circuiting.
- **Expected behavior:**
  - Logical `&&` and `||` must evaluate strictly left-to-right with short-circuiting:
    - Evaluate the left operand first and verify it produces `KindBool` (otherwise return `ErrTypeMismatch`).
    - For `&&`, if the left operand is `false`, immediately return `BoolValue(false)` without evaluating the right operand.
    - For `||`, if the left operand is `true`, immediately return `BoolValue(true)` without evaluating the right operand.
    - Only when the left operand does not determine the result should the right operand be evaluated and verified to be `KindBool`.

## Requirements
1. Diagnose and surgically fix all 3 bugs in the existing Go source files without breaking public APIs or existing tests.
2. Add focused regression tests in `*_test.go` covering all 3 fixes and their edge cases (including sensitive indexed/literal headers + audit redaction, multi-chunk valid/corrupted checksums + stream ID reuse after error, and `&&`/`||` short-circuiting including non-short-circuited error propagation).
3. Run `go vet ./...` and `go test -v ./...` and verify everything passes cleanly with zero regressions.
