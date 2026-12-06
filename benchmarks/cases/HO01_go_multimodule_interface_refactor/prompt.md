# Migrate `LedgerRepository` and Dependent Packages to Context, Optimistic Concurrency, and Idempotency

Our `example.com/ledgerd` ledger service currently uses a synchronous, context-free `store.LedgerRepository` interface without optimistic concurrency checks or idempotent write protection. Before rolling out multi-worker settlement and client retry support, we need to migrate `LedgerRepository`, all of its implementations and wrappers, the service/reconciliation layer, the HTTP API layer, and all tests to the new v2 contract below.

## 1. Domain Types & Error Sentinels (`pkg/model`)

Add the following exported error sentinels and types to `pkg/model/errors.go`:

```go
var (
	ErrVersionConflict     = errors.New("version conflict")
	ErrIdempotencyConflict = errors.New("idempotency conflict")
)

type WriteOptions struct {
	ExpectedVersion int64
	IdempotencyKey  string
}

type WriteMeta struct {
	ResourceID string
	Version    int64
	Replayed   bool
	StoredAt   time.Time
}

type VersionConflictError struct {
	Resource string
	ID       string
	Expected int64
	Actual   int64
}

func (e *VersionConflictError) Error() string {
	return fmt.Sprintf("%s %q version conflict: expected %d, actual %d", e.Resource, e.ID, e.Expected, e.Actual)
}

func (e *VersionConflictError) Unwrap() error {
	return ErrVersionConflict
}
```

Ensure `Account` and `Transfer` both retain their `Version int64` field (initialized to `1` on creation and incremented by `1` on each update).

## 2. Repository Interface Migration (`pkg/store/repository.go`)

Update `store.LedgerRepository` to:

```go
type LedgerRepository interface {
	CreateAccount(ctx context.Context, acc *model.Account, opts model.WriteOptions) (model.WriteMeta, error)
	GetAccount(ctx context.Context, id string) (*model.Account, error)
	UpdateAccount(ctx context.Context, acc *model.Account, opts model.WriteOptions) (model.WriteMeta, error)
	ListAccounts(ctx context.Context, owner string) ([]*model.Account, error)

	CreateTransfer(ctx context.Context, tx *model.Transfer, opts model.WriteOptions) (model.WriteMeta, error)
	GetTransfer(ctx context.Context, id string) (*model.Transfer, error)
	UpdateTransfer(ctx context.Context, tx *model.Transfer, opts model.WriteOptions) (model.WriteMeta, error)
	ListTransfers(ctx context.Context, filter model.TransferFilter) ([]*model.Transfer, error)
}
```

## 3. Repository Implementations & Wrappers (`pkg/store` and `pkg/audit`)

Update **all four** `LedgerRepository` implementations/decorators (`MemoryRepository`, `CachedRepository`, `RetryingRepository`, `AuditingRepository`):

1. **Context propagation & cancellation:**
   - Every method must check `ctx.Err()` before performing work and immediately return `ctx.Err()` if the context is canceled or expired (including before returning cached hits in `CachedRepository`).
   - `RetryingRepository` must only retry errors matching `errors.Is(err, model.ErrTransient)`. It must **not** retry `ctx.Err()`, `model.ErrVersionConflict`, `model.ErrIdempotencyConflict`, `model.ErrNotFound`, `model.ErrAlreadyExists`, or validation/domain errors, and any retry wait must abort immediately if `ctx.Done()` closes.

2. **Optimistic concurrency (`MemoryRepository`):**
   - `CreateAccount` and `CreateTransfer` assign `Version = 1` on newly stored records and return `WriteMeta{ResourceID: stored.ID, Version: 1, Replayed: false, StoredAt: stored.UpdatedAt}`.
   - `UpdateAccount` and `UpdateTransfer`:
     - Return `model.ErrNotFound` if the record does not exist.
     - If `opts.ExpectedVersion > 0` and `stored.Version != opts.ExpectedVersion`, leave stored state unchanged and return zero `WriteMeta` plus `&model.VersionConflictError{Resource: "account" /* or "transfer" */, ID: id, Expected: opts.ExpectedVersion, Actual: stored.Version}`.
     - On success, increment `Version` (`stored.Version + 1`), update `UpdatedAt`, update the caller's struct `Version` to match, and return `WriteMeta{ResourceID: stored.ID, Version: newVersion, Replayed: false, StoredAt: stored.UpdatedAt}`.

3. **Idempotent creates (`MemoryRepository`):**
   - When `opts.IdempotencyKey != ""` on `CreateAccount` or `CreateTransfer`:
     - Scope keys per operation type (`create_account` vs `create_transfer`) and check idempotency **before** checking duplicate `ID` (`ErrAlreadyExists`).
     - Fingerprint for `CreateAccount`: `(Owner, Currency, BalanceCents)` (do not include `ID`, since callers/services may generate a fresh ID on retries).
     - Fingerprint for `CreateTransfer`: `(FromAccountID, ToAccountID, AmountCents, Currency, Memo)` (do not include `ID`).
     - If the key was already used with an identical fingerprint, do not create a duplicate record; return `WriteMeta{ResourceID: existing.ID, Version: existing.Version, Replayed: true, StoredAt: existing.UpdatedAt}, nil`.
     - If the key was already used with a different fingerprint, return `model.WriteMeta{}, model.ErrIdempotencyConflict`.

4. **Caching & Auditing (`CachedRepository`, `AuditingRepository`):**
   - `CachedRepository` must not corrupt or cache entries on failed writes, and when a write returns `meta.Replayed == true` it must avoid overwriting cached data with an unpersisted input struct.
   - Extend `audit.AuditEntry` with `Version int64` and `Replayed bool` fields, populated on all mutating operations (`CreateAccount`, `UpdateAccount`, `CreateTransfer`, `UpdateTransfer`).

## 4. Service & Reconciliation Layer (`pkg/service`)

Migrate `LedgerService` and `Reconciler` to accept `ctx context.Context` and `model.WriteOptions` / return `model.WriteMeta`:

```go
func (s *LedgerService) OpenAccount(ctx context.Context, owner string, currency model.Currency, initialCents int64, opts model.WriteOptions) (*model.Account, model.WriteMeta, error)
func (s *LedgerService) FreezeAccount(ctx context.Context, id string, opts model.WriteOptions) (*model.Account, model.WriteMeta, error)
func (s *LedgerService) GetAccount(ctx context.Context, id string) (*model.Account, error)
func (s *LedgerService) PostTransfer(ctx context.Context, req PostTransferRequest, opts model.WriteOptions) (*model.Transfer, model.WriteMeta, error)
func (s *LedgerService) ReverseTransfer(ctx context.Context, transferID string, reason string, opts model.WriteOptions) (*model.Transfer, model.WriteMeta, error)
func (s *LedgerService) AccountStatement(ctx context.Context, accountID string) (*Statement, error)

func (r *Reconciler) Reconcile(ctx context.Context) (*ReconciliationReport, error)
```

Behavioral requirements:
- When `OpenAccount` gets `meta.Replayed == true`, fetch and return the original account (`meta.ResourceID`) alongside `meta`.
- When `PostTransfer` gets `meta.Replayed == true`, do **not** debit or credit either account a second time; fetch and return the existing transfer (`meta.ResourceID`) alongside `meta`.
- `PostTransfer` and `ReverseTransfer` must pass `model.WriteOptions{ExpectedVersion: acc.Version}` when updating account balances so concurrent balance modifications trigger `ErrVersionConflict`.
- `FreezeAccount` must forward `opts` (including `ExpectedVersion`) to `repo.UpdateAccount`.
- `ReverseTransfer` must enforce `opts.ExpectedVersion` against the transfer's version (failing with `ErrVersionConflict` without leaving mutated account balances if the expected version does not match).

## 5. HTTP API Layer (`pkg/httpapi`)

Update `httpapi.Handler` and helpers:
- Pass `r.Context()` to all `LedgerService` and `Reconciler` calls.
- Read the `Idempotency-Key` request header into `WriteOptions.IdempotencyKey` on `POST /accounts`, `POST /transfers`, and `POST /transfers/{id}/reverse`.
- Read the `If-Match-Version` request header (positive integer; return `400 Bad Request` if present and invalid) into `WriteOptions.ExpectedVersion` on `POST /accounts/{id}/freeze` and `POST /transfers/{id}/reverse`.
- On successful write responses (`POST /accounts`, `POST /accounts/{id}/freeze`, `POST /transfers`, `POST /transfers/{id}/reverse`), set response headers `X-Resource-Version` (decimal integer) and `X-Idempotency-Replayed` (`"true"` or `"false"`).
- Map both `model.ErrVersionConflict` and `model.ErrIdempotencyConflict` to HTTP `409 Conflict`.

## 6. Verification

Update all existing `*_test.go` files across all packages to the new signatures and add thorough tests covering context cancellation, optimistic version conflicts, idempotent replay/conflict, retry non-retryable errors, audit metadata, service replay safety, and HTTP `409` / header behavior. Ensure `go test ./...` passes cleanly.
