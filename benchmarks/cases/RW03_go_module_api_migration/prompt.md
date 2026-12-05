# Migrate Go `Store.Put` Interface to Structured `PutOptions` Across All Packages

This multi-package Go module (`pkg/store`, `pkg/cache`, `pkg/audit`, `pkg/service`) currently defines:
```go
Put(ctx context.Context, key string, val []byte, ttlSeconds int) error
```

## Requirements
1. In `pkg/store`:
   - Define `var ErrKeyExists = errors.New("key already exists")` and:
     ```go
     type PutOptions struct {
         TTLSeconds int
         Tags       []string
         Overwrite  bool
     }
     ```
   - Update `Store.Put` signature to `Put(ctx context.Context, key string, val []byte, opts PutOptions) error`.
   - Update `MemoryStore.Put` so when `opts.Overwrite` is `false` and `key` already exists, it returns `ErrKeyExists` without overwriting the stored value; also store `opts.Tags` (defensively copied) and expose `Tags(key string) []string` on `MemoryStore`.
2. Migrate all wrappers and callers across `pkg/cache`, `pkg/audit`, and `pkg/service` to use the new `PutOptions` signature:
   - `pkg/cache.CachedStore.Put` forwards `opts` to the inner store and only updates its local cache when inner `Put` succeeds.
   - `pkg/audit.AuditedStore.Put` forwards `opts` and records an audit event only when inner `Put` succeeds.
   - `pkg/service.ProfileService.SaveProfile` sets `Overwrite: true` and `Tags: []string{"profile"}`, and add `CreateProfile(ctx, id, payload)` setting `Overwrite: false` and `Tags: []string{"profile", "created"}`.
3. Update existing tests and add tests verifying `ErrKeyExists` when `CreateProfile` is called twice for the same ID, and verifying tags are stored.
4. Ensure `go test ./...` passes completely.
