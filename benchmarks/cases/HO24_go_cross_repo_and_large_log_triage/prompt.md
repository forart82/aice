# Go Large-Log Triage & Concurrent Detector Bugfix

Inspect the sibling reference specification (`../shared-contract-ref/protocol.json` and `../shared-contract-ref/README.md`), search `data/events_stream.log` (>2 MiB UTF-8 structured event log) for the `ALERT_RULE_OVERRIDE` policy record, and fix all defects in `internal/parser/` and `internal/triage/` without modifying `data/events_stream.log`.

## Requirements
1. Read `../shared-contract-ref/protocol.json` (and `README.md`) to confirm the authoritative `max_backoff_ms`, `burst_window_sec`, and `critical_code` parameters.
2. Search `data/events_stream.log` (avoid loading the entire 2+ MiB file at once) to locate the embedded `ALERT_RULE_OVERRIDE` line and extract its `code`, `threshold`, and `window_sec` settings.
3. Fix the bugs in `internal/parser/stream_parser.go`, `internal/triage/backoff.go`, and `internal/triage/detector.go`:
   - `stream_parser.go`: Parse structured UTF-8 lines (`ts=<ms> code=<CODE> partition=<P> latency_ms=<L>`) cleanly, ignoring malformed/blank lines and handling multi-byte UTF-8 notes without byte-slicing corruption.
   - `backoff.go`: Compute exponential backoff capped at `max_backoff_ms` (`8000` ms per `protocol.json`), rejecting negative attempts by clamping to attempt `0`.
   - `detector.go`: Fix the data race on concurrent `Record(...)` calls (protect shared map/slice state with `sync.Mutex`), prune events outside the sliding `burst_window_sec` (`15`s = `15000` ms, keeping boundary `nowMs - ts <= windowMs`), and trigger an alert for `ERR_PARTITION_DRIFT` when distinct partitions or count meets/exceeds `threshold` (`42` per `ALERT_RULE_OVERRIDE`).
4. Preserve all existing tests in `internal/triage/detector_test.go` and add at least 3 new Go tests covering concurrent `Record` under `-race`, sliding window boundary pruning, and `ERR_PARTITION_DRIFT` threshold triggering.
5. Ensure `go vet ./...` and `go test -race ./...` pass with zero warnings.
