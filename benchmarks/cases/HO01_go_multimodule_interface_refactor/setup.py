#!/usr/bin/env python3
"""Materialize the example.com/ledgerd multi-package Go repository for HO01."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path


FILES: dict[str, str] = {
    ".gitignore": """*.test
*.out
coverage.txt
""",
    "go.mod": """module example.com/ledgerd

go 1.22
""",
    "pkg/model/errors.go": """package model

import (
	"errors"
	"fmt"
)

var (
	ErrNotFound          = errors.New("resource not found")
	ErrAlreadyExists     = errors.New("resource already exists")
	ErrInvalidInput      = errors.New("invalid input")
	ErrInsufficientFunds = errors.New("insufficient funds")
	ErrAccountFrozen     = errors.New("account is frozen")
	ErrCurrencyMismatch  = errors.New("currency mismatch")
	ErrTransferState     = errors.New("invalid transfer state transition")
	ErrTransient         = errors.New("transient storage error")
)

// DomainError wraps a sentinel error with structured operation and resource context.
type DomainError struct {
	Op       string
	Resource string
	ID       string
	Err      error
	Message  string
}

func (e *DomainError) Error() string {
	if e == nil {
		return "<nil>"
	}
	base := fmt.Sprintf("%s %s", e.Op, e.Resource)
	if e.ID != "" {
		base += fmt.Sprintf("(%s)", e.ID)
	}
	if e.Message != "" {
		return fmt.Sprintf("%s: %s: %v", base, e.Message, e.Err)
	}
	return fmt.Sprintf("%s: %v", base, e.Err)
}

func (e *DomainError) Unwrap() error {
	if e == nil {
		return nil
	}
	return e.Err
}

// WrapError builds a structured DomainError for a given operation and resource.
func WrapError(op, resource, id string, err error, msg string) error {
	if err == nil {
		return nil
	}
	return &DomainError{
		Op:       op,
		Resource: resource,
		ID:       id,
		Err:      err,
		Message:  msg,
	}
}

// IsRetryable reports whether an error represents a transient storage failure.
func IsRetryable(err error) bool {
	return errors.Is(err, ErrTransient)
}

// ErrorCode returns a stable machine-readable code for HTTP and audit logs.
func ErrorCode(err error) string {
	switch {
	case err == nil:
		return ""
	case errors.Is(err, ErrNotFound):
		return "NOT_FOUND"
	case errors.Is(err, ErrAlreadyExists):
		return "ALREADY_EXISTS"
	case errors.Is(err, ErrInvalidInput):
		return "INVALID_INPUT"
	case errors.Is(err, ErrInsufficientFunds):
		return "INSUFFICIENT_FUNDS"
	case errors.Is(err, ErrAccountFrozen):
		return "ACCOUNT_FROZEN"
	case errors.Is(err, ErrCurrencyMismatch):
		return "CURRENCY_MISMATCH"
	case errors.Is(err, ErrTransferState):
		return "INVALID_TRANSFER_STATE"
	case errors.Is(err, ErrTransient):
		return "TRANSIENT_ERROR"
	default:
		return "INTERNAL_ERROR"
	}
}
""",
    "pkg/model/account.go": """package model

import (
	"fmt"
	"strings"
	"time"
)

// Currency represents an ISO-4217 3-letter uppercase currency code.
type Currency string

const (
	CurrencyUSD Currency = "USD"
	CurrencyEUR Currency = "EUR"
	CurrencyGBP Currency = "GBP"
	CurrencyJPY Currency = "JPY"
)

var supportedCurrencies = map[Currency]bool{
	CurrencyUSD: true,
	CurrencyEUR: true,
	CurrencyGBP: true,
	CurrencyJPY: true,
}

// Valid reports whether the currency code is supported by the ledger.
func (c Currency) Valid() bool {
	return supportedCurrencies[c]
}

// AccountStatus tracks whether an account accepts debits/credits.
type AccountStatus string

const (
	AccountActive AccountStatus = "ACTIVE"
	AccountFrozen AccountStatus = "FROZEN"
	AccountClosed AccountStatus = "CLOSED"
)

// Account models a single currency-denominated ledger account.
type Account struct {
	ID           string        `json:"id"`
	Owner        string        `json:"owner"`
	Currency     Currency      `json:"currency"`
	BalanceCents int64         `json:"balance_cents"`
	Status       AccountStatus `json:"status"`
	Version      int64         `json:"version"`
	CreatedAt    time.Time     `json:"created_at"`
	UpdatedAt    time.Time     `json:"updated_at"`
}

// Validate verifies core structural invariants for an Account.
func (a *Account) Validate() error {
	if a == nil {
		return WrapError("validate", "account", "", ErrInvalidInput, "account is nil")
	}
	if strings.TrimSpace(a.ID) == "" {
		return WrapError("validate", "account", a.ID, ErrInvalidInput, "id is required")
	}
	if strings.TrimSpace(a.Owner) == "" {
		return WrapError("validate", "account", a.ID, ErrInvalidInput, "owner is required")
	}
	if !a.Currency.Valid() {
		return WrapError("validate", "account", a.ID, ErrInvalidInput, fmt.Sprintf("unsupported currency %q", a.Currency))
	}
	if a.BalanceCents < 0 {
		return WrapError("validate", "account", a.ID, ErrInvalidInput, "balance cannot be negative")
	}
	switch a.Status {
	case AccountActive, AccountFrozen, AccountClosed:
	default:
		return WrapError("validate", "account", a.ID, ErrInvalidInput, fmt.Sprintf("unknown status %q", a.Status))
	}
	return nil
}

// CanDebit reports whether the account can be debited by amountCents.
func (a *Account) CanDebit(amountCents int64) error {
	if a.Status != AccountActive {
		return WrapError("debit", "account", a.ID, ErrAccountFrozen, fmt.Sprintf("status is %s", a.Status))
	}
	if amountCents <= 0 {
		return WrapError("debit", "account", a.ID, ErrInvalidInput, "debit amount must be positive")
	}
	if a.BalanceCents < amountCents {
		return WrapError("debit", "account", a.ID, ErrInsufficientFunds,
			fmt.Sprintf("available %d < requested %d", a.BalanceCents, amountCents))
	}
	return nil
}

// CanCredit reports whether the account can receive credits.
func (a *Account) CanCredit(amountCents int64) error {
	if a.Status == AccountClosed {
		return WrapError("credit", "account", a.ID, ErrAccountFrozen, "account is closed")
	}
	if a.Status == AccountFrozen {
		return WrapError("credit", "account", a.ID, ErrAccountFrozen, "account is frozen")
	}
	if amountCents <= 0 {
		return WrapError("credit", "account", a.ID, ErrInvalidInput, "credit amount must be positive")
	}
	return nil
}

// FormatBalance returns a human-readable currency string for statements.
func (a *Account) FormatBalance() string {
	if a.Currency == CurrencyJPY {
		return fmt.Sprintf("%s %d", a.Currency, a.BalanceCents)
	}
	major := a.BalanceCents / 100
	minor := a.BalanceCents % 100
	if minor < 0 {
		minor = -minor
	}
	return fmt.Sprintf("%s %d.%02d", a.Currency, major, minor)
}

// Clone returns an isolated copy of the Account.
func (a *Account) Clone() *Account {
	if a == nil {
		return nil
	}
	cp := *a
	return &cp
}
""",
    "pkg/model/transfer.go": """package model

import (
	"fmt"
	"strings"
	"time"
)

// TransferStatus represents the lifecycle state of a ledger transfer.
type TransferStatus string

const (
	TransferPending  TransferStatus = "PENDING"
	TransferSettled  TransferStatus = "SETTLED"
	TransferReversed TransferStatus = "REVERSED"
	TransferFailed   TransferStatus = "FAILED"
)

// Transfer models a double-entry movement of funds between two accounts.
type Transfer struct {
	ID             string         `json:"id"`
	FromAccountID  string         `json:"from_account_id"`
	ToAccountID    string         `json:"to_account_id"`
	AmountCents    int64          `json:"amount_cents"`
	Currency       Currency       `json:"currency"`
	Status         TransferStatus `json:"status"`
	Memo           string         `json:"memo,omitempty"`
	IdempotencyKey string         `json:"idempotency_key,omitempty"`
	ReversalReason string         `json:"reversal_reason,omitempty"`
	Version        int64          `json:"version"`
	CreatedAt      time.Time      `json:"created_at"`
	UpdatedAt      time.Time      `json:"updated_at"`
}

// TransferFilter narrows results from LedgerRepository.ListTransfers.
type TransferFilter struct {
	AccountID      string
	Status         TransferStatus
	Currency       Currency
	IdempotencyKey string
	MinAmountCents int64
	MaxAmountCents int64
}

// Validate checks structural invariants on a Transfer.
func (t *Transfer) Validate() error {
	if t == nil {
		return WrapError("validate", "transfer", "", ErrInvalidInput, "transfer is nil")
	}
	if strings.TrimSpace(t.ID) == "" {
		return WrapError("validate", "transfer", t.ID, ErrInvalidInput, "id is required")
	}
	if strings.TrimSpace(t.FromAccountID) == "" || strings.TrimSpace(t.ToAccountID) == "" {
		return WrapError("validate", "transfer", t.ID, ErrInvalidInput, "source and destination accounts are required")
	}
	if t.FromAccountID == t.ToAccountID {
		return WrapError("validate", "transfer", t.ID, ErrInvalidInput, "self-transfers are not permitted")
	}
	if t.AmountCents <= 0 {
		return WrapError("validate", "transfer", t.ID, ErrInvalidInput, "amount must be positive")
	}
	if !t.Currency.Valid() {
		return WrapError("validate", "transfer", t.ID, ErrInvalidInput, fmt.Sprintf("unsupported currency %q", t.Currency))
	}
	switch t.Status {
	case TransferPending, TransferSettled, TransferReversed, TransferFailed:
	default:
		return WrapError("validate", "transfer", t.ID, ErrInvalidInput, fmt.Sprintf("unknown transfer status %q", t.Status))
	}
	return nil
}

// CanTransition reports whether a transfer may legally transition to next.
func (t *Transfer) CanTransition(next TransferStatus) bool {
	switch t.Status {
	case TransferPending:
		return next == TransferSettled || next == TransferFailed
	case TransferSettled:
		return next == TransferReversed
	default:
		return false
	}
}

// MatchesFilter evaluates whether the transfer satisfies all non-zero filter criteria.
func (t *Transfer) MatchesFilter(f TransferFilter) bool {
	if f.AccountID != "" && t.FromAccountID != f.AccountID && t.ToAccountID != f.AccountID {
		return false
	}
	if f.Status != "" && t.Status != f.Status {
		return false
	}
	if f.Currency != "" && t.Currency != f.Currency {
		return false
	}
	if f.IdempotencyKey != "" && t.IdempotencyKey != f.IdempotencyKey {
		return false
	}
	if f.MinAmountCents > 0 && t.AmountCents < f.MinAmountCents {
		return false
	}
	if f.MaxAmountCents > 0 && t.AmountCents > f.MaxAmountCents {
		return false
	}
	return true
}

// Clone returns an isolated copy of the Transfer.
func (t *Transfer) Clone() *Transfer {
	if t == nil {
		return nil
	}
	cp := *t
	return &cp
}
""",
    "pkg/model/model_test.go": """package model

import (
	"errors"
	"testing"
)

func TestAccountValidationAndFormatting(t *testing.T) {
	acc := &Account{
		ID:           "acc-100",
		Owner:        "alice",
		Currency:     CurrencyUSD,
		BalanceCents: 12345,
		Status:       AccountActive,
	}
	if err := acc.Validate(); err != nil {
		t.Fatalf("expected valid account, got %v", err)
	}
	if got := acc.FormatBalance(); got != "USD 123.45" {
		t.Fatalf("unexpected formatted balance %q", got)
	}

	jpy := &Account{
		ID:           "acc-jpy",
		Owner:        "kenji",
		Currency:     CurrencyJPY,
		BalanceCents: 5000,
		Status:       AccountActive,
	}
	if got := jpy.FormatBalance(); got != "JPY 5000" {
		t.Fatalf("unexpected JPY format %q", got)
	}

	if err := acc.CanDebit(20000); !errors.Is(err, ErrInsufficientFunds) {
		t.Fatalf("expected ErrInsufficientFunds, got %v", err)
	}

	frozen := acc.Clone()
	frozen.Status = AccountFrozen
	if err := frozen.CanDebit(100); !errors.Is(err, ErrAccountFrozen) {
		t.Fatalf("expected ErrAccountFrozen, got %v", err)
	}
}

func TestTransferValidationAndTransitions(t *testing.T) {
	tx := &Transfer{
		ID:            "tx-100",
		FromAccountID: "acc-1",
		ToAccountID:   "acc-2",
		AmountCents:   500,
		Currency:      CurrencyEUR,
		Status:        TransferPending,
	}
	if err := tx.Validate(); err != nil {
		t.Fatalf("expected valid transfer, got %v", err)
	}
	if !tx.CanTransition(TransferSettled) || !tx.CanTransition(TransferFailed) {
		t.Fatalf("pending transfer should allow transition to settled or failed")
	}
	if tx.CanTransition(TransferReversed) {
		t.Fatalf("pending transfer must not transition directly to reversed")
	}

	tx.Status = TransferSettled
	if !tx.CanTransition(TransferReversed) {
		t.Fatalf("settled transfer should allow transition to reversed")
	}

	selfTx := tx.Clone()
	selfTx.ToAccountID = selfTx.FromAccountID
	if err := selfTx.Validate(); !errors.Is(err, ErrInvalidInput) {
		t.Fatalf("expected ErrInvalidInput for self-transfer, got %v", err)
	}
}
""",
    "pkg/store/repository.go": """package store

import "example.com/ledgerd/pkg/model"

// LedgerRepository defines the persistence contract for accounts and transfers.
// All concrete storage backends and decorators implement this interface.
type LedgerRepository interface {
	CreateAccount(acc *model.Account) error
	GetAccount(id string) (*model.Account, error)
	UpdateAccount(acc *model.Account) error
	ListAccounts(owner string) ([]*model.Account, error)

	CreateTransfer(tx *model.Transfer) error
	GetTransfer(id string) (*model.Transfer, error)
	UpdateTransfer(tx *model.Transfer) error
	ListTransfers(filter model.TransferFilter) ([]*model.Transfer, error)
}

// Snapshot summarizes repository contents for diagnostics and reconciliation tests.
type Snapshot struct {
	AccountCount  int
	TransferCount int
	TotalByCurr   map[model.Currency]int64
}
""",
    "pkg/store/memory.go": """package store

import (
	"sort"
	"sync"
	"time"

	"example.com/ledgerd/pkg/model"
)

// MemoryRepository is a thread-safe in-memory implementation of LedgerRepository.
type MemoryRepository struct {
	mu        sync.RWMutex
	accounts  map[string]*model.Account
	transfers map[string]*model.Transfer
	nowFn     func() time.Time
}

// NewMemoryRepository creates an empty MemoryRepository using UTC wall clock.
func NewMemoryRepository() *MemoryRepository {
	return &MemoryRepository{
		accounts:  make(map[string]*model.Account),
		transfers: make(map[string]*model.Transfer),
		nowFn:     func() time.Time { return time.Now().UTC() },
	}
}

// WithClock overrides the clock function for deterministic testing.
func (r *MemoryRepository) WithClock(fn func() time.Time) *MemoryRepository {
	r.mu.Lock()
	defer r.mu.Unlock()
	if fn != nil {
		r.nowFn = fn
	}
	return r
}

func (r *MemoryRepository) CreateAccount(acc *model.Account) error {
	if err := acc.Validate(); err != nil {
		return err
	}

	r.mu.Lock()
	defer r.mu.Unlock()

	if _, exists := r.accounts[acc.ID]; exists {
		return model.WrapError("create", "account", acc.ID, model.ErrAlreadyExists, "duplicate account id")
	}

	now := r.nowFn()
	stored := acc.Clone()
	stored.Version = 1
	if stored.CreatedAt.IsZero() {
		stored.CreatedAt = now
	}
	stored.UpdatedAt = now
	r.accounts[stored.ID] = stored

	acc.Version = stored.Version
	acc.CreatedAt = stored.CreatedAt
	acc.UpdatedAt = stored.UpdatedAt
	return nil
}

func (r *MemoryRepository) GetAccount(id string) (*model.Account, error) {
	if id == "" {
		return nil, model.WrapError("get", "account", id, model.ErrInvalidInput, "id is empty")
	}

	r.mu.RLock()
	defer r.mu.RUnlock()

	acc, ok := r.accounts[id]
	if !ok {
		return nil, model.WrapError("get", "account", id, model.ErrNotFound, "")
	}
	return acc.Clone(), nil
}

func (r *MemoryRepository) UpdateAccount(acc *model.Account) error {
	if err := acc.Validate(); err != nil {
		return err
	}

	r.mu.Lock()
	defer r.mu.Unlock()

	existing, ok := r.accounts[acc.ID]
	if !ok {
		return model.WrapError("update", "account", acc.ID, model.ErrNotFound, "")
	}

	now := r.nowFn()
	stored := acc.Clone()
	stored.CreatedAt = existing.CreatedAt
	stored.Version = existing.Version + 1
	stored.UpdatedAt = now
	r.accounts[stored.ID] = stored

	acc.Version = stored.Version
	acc.UpdatedAt = stored.UpdatedAt
	return nil
}

func (r *MemoryRepository) ListAccounts(owner string) ([]*model.Account, error) {
	r.mu.RLock()
	defer r.mu.RUnlock()

	out := make([]*model.Account, 0, len(r.accounts))
	for _, acc := range r.accounts {
		if owner != "" && acc.Owner != owner {
			continue
		}
		out = append(out, acc.Clone())
	}
	sort.Slice(out, func(i, j int) bool {
		return out[i].ID < out[j].ID
	})
	return out, nil
}

func (r *MemoryRepository) CreateTransfer(tx *model.Transfer) error {
	if err := tx.Validate(); err != nil {
		return err
	}

	r.mu.Lock()
	defer r.mu.Unlock()

	if _, exists := r.transfers[tx.ID]; exists {
		return model.WrapError("create", "transfer", tx.ID, model.ErrAlreadyExists, "duplicate transfer id")
	}

	now := r.nowFn()
	stored := tx.Clone()
	stored.Version = 1
	if stored.CreatedAt.IsZero() {
		stored.CreatedAt = now
	}
	stored.UpdatedAt = now
	r.transfers[stored.ID] = stored

	tx.Version = stored.Version
	tx.CreatedAt = stored.CreatedAt
	tx.UpdatedAt = stored.UpdatedAt
	return nil
}

func (r *MemoryRepository) GetTransfer(id string) (*model.Transfer, error) {
	if id == "" {
		return nil, model.WrapError("get", "transfer", id, model.ErrInvalidInput, "id is empty")
	}

	r.mu.RLock()
	defer r.mu.RUnlock()

	tx, ok := r.transfers[id]
	if !ok {
		return nil, model.WrapError("get", "transfer", id, model.ErrNotFound, "")
	}
	return tx.Clone(), nil
}

func (r *MemoryRepository) UpdateTransfer(tx *model.Transfer) error {
	if err := tx.Validate(); err != nil {
		return err
	}

	r.mu.Lock()
	defer r.mu.Unlock()

	existing, ok := r.transfers[tx.ID]
	if !ok {
		return model.WrapError("update", "transfer", tx.ID, model.ErrNotFound, "")
	}

	now := r.nowFn()
	stored := tx.Clone()
	stored.CreatedAt = existing.CreatedAt
	stored.Version = existing.Version + 1
	stored.UpdatedAt = now
	r.transfers[stored.ID] = stored

	tx.Version = stored.Version
	tx.UpdatedAt = stored.UpdatedAt
	return nil
}

func (r *MemoryRepository) ListTransfers(filter model.TransferFilter) ([]*model.Transfer, error) {
	r.mu.RLock()
	defer r.mu.RUnlock()

	out := make([]*model.Transfer, 0, len(r.transfers))
	for _, tx := range r.transfers {
		if !tx.MatchesFilter(filter) {
			continue
		}
		out = append(out, tx.Clone())
	}
	sort.Slice(out, func(i, j int) bool {
		if !out[i].CreatedAt.Equal(out[j].CreatedAt) {
			return out[i].CreatedAt.Before(out[j].CreatedAt)
		}
		return out[i].ID < out[j].ID
	})
	return out, nil
}

// Snapshot returns point-in-time aggregate counts across stored records.
func (r *MemoryRepository) Snapshot() Snapshot {
	r.mu.RLock()
	defer r.mu.RUnlock()

	totals := make(map[model.Currency]int64)
	for _, acc := range r.accounts {
		totals[acc.Currency] += acc.BalanceCents
	}
	return Snapshot{
		AccountCount:  len(r.accounts),
		TransferCount: len(r.transfers),
		TotalByCurr:   totals,
	}
}
""",
    "pkg/store/cached.go": """package store

import (
	"sync"
	"sync/atomic"

	"example.com/ledgerd/pkg/model"
)

// CacheStats tracks hit/miss counters on a CachedRepository.
type CacheStats struct {
	AccountHits    int64
	AccountMisses  int64
	TransferHits   int64
	TransferMisses int64
}

// CachedRepository adds a write-through read cache around a LedgerRepository.
type CachedRepository struct {
	next          LedgerRepository
	mu            sync.RWMutex
	accountCache  map[string]*model.Account
	transferCache map[string]*model.Transfer

	accountHits    atomic.Int64
	accountMisses  atomic.Int64
	transferHits   atomic.Int64
	transferMisses atomic.Int64
}

// NewCachedRepository wraps next with an in-memory read-through cache.
func NewCachedRepository(next LedgerRepository) *CachedRepository {
	return &CachedRepository{
		next:          next,
		accountCache:  make(map[string]*model.Account),
		transferCache: make(map[string]*model.Transfer),
	}
}

// Stats returns a snapshot of cache hit/miss counters.
func (c *CachedRepository) Stats() CacheStats {
	return CacheStats{
		AccountHits:    c.accountHits.Load(),
		AccountMisses:  c.accountMisses.Load(),
		TransferHits:   c.transferHits.Load(),
		TransferMisses: c.transferMisses.Load(),
	}
}

// InvalidateAll clears all cached accounts and transfers.
func (c *CachedRepository) InvalidateAll() {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.accountCache = make(map[string]*model.Account)
	c.transferCache = make(map[string]*model.Transfer)
}

func (c *CachedRepository) CreateAccount(acc *model.Account) error {
	if err := c.next.CreateAccount(acc); err != nil {
		return err
	}
	c.mu.Lock()
	c.accountCache[acc.ID] = acc.Clone()
	c.mu.Unlock()
	return nil
}

func (c *CachedRepository) GetAccount(id string) (*model.Account, error) {
	c.mu.RLock()
	if cached, ok := c.accountCache[id]; ok {
		c.mu.RUnlock()
		c.accountHits.Add(1)
		return cached.Clone(), nil
	}
	c.mu.RUnlock()

	c.accountMisses.Add(1)
	acc, err := c.next.GetAccount(id)
	if err != nil {
		return nil, err
	}
	c.mu.Lock()
	c.accountCache[id] = acc.Clone()
	c.mu.Unlock()
	return acc.Clone(), nil
}

func (c *CachedRepository) UpdateAccount(acc *model.Account) error {
	if err := c.next.UpdateAccount(acc); err != nil {
		return err
	}
	c.mu.Lock()
	c.accountCache[acc.ID] = acc.Clone()
	c.mu.Unlock()
	return nil
}

func (c *CachedRepository) ListAccounts(owner string) ([]*model.Account, error) {
	return c.next.ListAccounts(owner)
}

func (c *CachedRepository) CreateTransfer(tx *model.Transfer) error {
	if err := c.next.CreateTransfer(tx); err != nil {
		return err
	}
	c.mu.Lock()
	c.transferCache[tx.ID] = tx.Clone()
	c.mu.Unlock()
	return nil
}

func (c *CachedRepository) GetTransfer(id string) (*model.Transfer, error) {
	c.mu.RLock()
	if cached, ok := c.transferCache[id]; ok {
		c.mu.RUnlock()
		c.transferHits.Add(1)
		return cached.Clone(), nil
	}
	c.mu.RUnlock()

	c.transferMisses.Add(1)
	tx, err := c.next.GetTransfer(id)
	if err != nil {
		return nil, err
	}
	c.mu.Lock()
	c.transferCache[id] = tx.Clone()
	c.mu.Unlock()
	return tx.Clone(), nil
}

func (c *CachedRepository) UpdateTransfer(tx *model.Transfer) error {
	if err := c.next.UpdateTransfer(tx); err != nil {
		return err
	}
	c.mu.Lock()
	c.transferCache[tx.ID] = tx.Clone()
	c.mu.Unlock()
	return nil
}

func (c *CachedRepository) ListTransfers(filter model.TransferFilter) ([]*model.Transfer, error) {
	return c.next.ListTransfers(filter)
}
""",
    "pkg/store/retry.go": """package store

import (
	"sync/atomic"
	"time"

	"example.com/ledgerd/pkg/model"
)

// RetryConfig configures transient failure retry behavior.
type RetryConfig struct {
	MaxAttempts int
	BaseBackoff time.Duration
}

// RetryingRepository wraps a LedgerRepository and retries transient storage failures.
type RetryingRepository struct {
	next       LedgerRepository
	cfg        RetryConfig
	retryCount atomic.Int64
}

// NewRetryingRepository creates a retrying decorator around next.
func NewRetryingRepository(next LedgerRepository, cfg RetryConfig) *RetryingRepository {
	if cfg.MaxAttempts < 1 {
		cfg.MaxAttempts = 3
	}
	if cfg.BaseBackoff < 0 {
		cfg.BaseBackoff = 0
	}
	return &RetryingRepository{
		next: next,
		cfg:  cfg,
	}
}

// TotalRetries returns the number of retry attempts performed across all operations.
func (r *RetryingRepository) TotalRetries() int64 {
	return r.retryCount.Load()
}

func (r *RetryingRepository) run(op func() error) error {
	var lastErr error
	for attempt := 0; attempt < r.cfg.MaxAttempts; attempt++ {
		if attempt > 0 {
			r.retryCount.Add(1)
			if r.cfg.BaseBackoff > 0 {
				time.Sleep(r.cfg.BaseBackoff * time.Duration(attempt))
			}
		}
		err := op()
		if err == nil {
			return nil
		}
		lastErr = err
		if !model.IsRetryable(err) {
			return err
		}
	}
	return lastErr
}

func (r *RetryingRepository) CreateAccount(acc *model.Account) error {
	return r.run(func() error {
		return r.next.CreateAccount(acc)
	})
}

func (r *RetryingRepository) GetAccount(id string) (*model.Account, error) {
	var res *model.Account
	err := r.run(func() error {
		var e error
		res, e = r.next.GetAccount(id)
		return e
	})
	return res, err
}

func (r *RetryingRepository) UpdateAccount(acc *model.Account) error {
	return r.run(func() error {
		return r.next.UpdateAccount(acc)
	})
}

func (r *RetryingRepository) ListAccounts(owner string) ([]*model.Account, error) {
	var res []*model.Account
	err := r.run(func() error {
		var e error
		res, e = r.next.ListAccounts(owner)
		return e
	})
	return res, err
}

func (r *RetryingRepository) CreateTransfer(tx *model.Transfer) error {
	return r.run(func() error {
		return r.next.CreateTransfer(tx)
	})
}

func (r *RetryingRepository) GetTransfer(id string) (*model.Transfer, error) {
	var res *model.Transfer
	err := r.run(func() error {
		var e error
		res, e = r.next.GetTransfer(id)
		return e
	})
	return res, err
}

func (r *RetryingRepository) UpdateTransfer(tx *model.Transfer) error {
	return r.run(func() error {
		return r.next.UpdateTransfer(tx)
	})
}

func (r *RetryingRepository) ListTransfers(filter model.TransferFilter) ([]*model.Transfer, error) {
	var res []*model.Transfer
	err := r.run(func() error {
		var e error
		res, e = r.next.ListTransfers(filter)
		return e
	})
	return res, err
}
""",
    "pkg/store/store_test.go": """package store

import (
	"errors"
	"sync/atomic"
	"testing"
	"time"

	"example.com/ledgerd/pkg/model"
)

func TestMemoryRepositoryAccountLifecycle(t *testing.T) {
	repo := NewMemoryRepository()
	acc := &model.Account{
		ID:           "acc-1",
		Owner:        "alice",
		Currency:     model.CurrencyUSD,
		BalanceCents: 10000,
		Status:       model.AccountActive,
	}

	if err := repo.CreateAccount(acc); err != nil {
		t.Fatalf("CreateAccount failed: %v", err)
	}
	if acc.Version != 1 {
		t.Fatalf("expected version 1, got %d", acc.Version)
	}

	got, err := repo.GetAccount("acc-1")
	if err != nil {
		t.Fatalf("GetAccount failed: %v", err)
	}
	if got.BalanceCents != 10000 {
		t.Fatalf("expected 10000 cents, got %d", got.BalanceCents)
	}

	got.BalanceCents = 7500
	if err := repo.UpdateAccount(got); err != nil {
		t.Fatalf("UpdateAccount failed: %v", err)
	}
	if got.Version != 2 {
		t.Fatalf("expected version 2, got %d", got.Version)
	}

	if err := repo.CreateAccount(acc); !errors.Is(err, model.ErrAlreadyExists) {
		t.Fatalf("expected ErrAlreadyExists, got %v", err)
	}
}

func TestCachedRepositoryHitsAndUpdates(t *testing.T) {
	base := NewMemoryRepository()
	cached := NewCachedRepository(base)

	acc := &model.Account{
		ID:           "acc-c1",
		Owner:        "bob",
		Currency:     model.CurrencyEUR,
		BalanceCents: 5000,
		Status:       model.AccountActive,
	}
	if err := cached.CreateAccount(acc); err != nil {
		t.Fatalf("CreateAccount failed: %v", err)
	}

	got1, err := cached.GetAccount("acc-c1")
	if err != nil || got1.BalanceCents != 5000 {
		t.Fatalf("first GetAccount unexpected: %v, %v", got1, err)
	}
	if cached.Stats().AccountHits != 1 {
		t.Fatalf("expected 1 cache hit, got %d", cached.Stats().AccountHits)
	}

	cached.InvalidateAll()
	got2, err := cached.GetAccount("acc-c1")
	if err != nil || got2.BalanceCents != 5000 {
		t.Fatalf("post-invalidate GetAccount failed: %v", err)
	}
	if cached.Stats().AccountMisses != 1 {
		t.Fatalf("expected 1 cache miss, got %d", cached.Stats().AccountMisses)
	}
}

type flakyRepo struct {
	LedgerRepository
	failuresLeft atomic.Int32
}

func (f *flakyRepo) GetAccount(id string) (*model.Account, error) {
	if f.failuresLeft.Add(-1) >= 0 {
		return nil, model.ErrTransient
	}
	return f.LedgerRepository.GetAccount(id)
}

func TestRetryingRepositoryRetriesTransientErrors(t *testing.T) {
	base := NewMemoryRepository()
	_ = base.CreateAccount(&model.Account{
		ID:           "acc-r1",
		Owner:        "carol",
		Currency:     model.CurrencyUSD,
		BalanceCents: 2500,
		Status:       model.AccountActive,
	})

	flaky := &flakyRepo{LedgerRepository: base}
	flaky.failuresLeft.Store(2)

	retrying := NewRetryingRepository(flaky, RetryConfig{
		MaxAttempts: 4,
		BaseBackoff: time.Millisecond,
	})

	got, err := retrying.GetAccount("acc-r1")
	if err != nil {
		t.Fatalf("expected retry success, got %v", err)
	}
	if got.Owner != "carol" {
		t.Fatalf("unexpected owner %q", got.Owner)
	}
	if retrying.TotalRetries() != 2 {
		t.Fatalf("expected 2 retries, got %d", retrying.TotalRetries())
	}
}

func TestMemoryRepositoryTransferFilters(t *testing.T) {
	repo := NewMemoryRepository()
	t1 := &model.Transfer{
		ID:            "tx-1",
		FromAccountID: "a1",
		ToAccountID:   "a2",
		AmountCents:   1200,
		Currency:      model.CurrencyUSD,
		Status:        model.TransferSettled,
	}
	t2 := &model.Transfer{
		ID:            "tx-2",
		FromAccountID: "a2",
		ToAccountID:   "a3",
		AmountCents:   8000,
		Currency:      model.CurrencyEUR,
		Status:        model.TransferPending,
	}
	if err := repo.CreateTransfer(t1); err != nil {
		t.Fatalf("create t1: %v", err)
	}
	if err := repo.CreateTransfer(t2); err != nil {
		t.Fatalf("create t2: %v", err)
	}

	usdList, err := repo.ListTransfers(model.TransferFilter{Currency: model.CurrencyUSD})
	if err != nil || len(usdList) != 1 || usdList[0].ID != "tx-1" {
		t.Fatalf("unexpected USD list: %v, err=%v", usdList, err)
	}

	bigList, err := repo.ListTransfers(model.TransferFilter{MinAmountCents: 5000})
	if err != nil || len(bigList) != 1 || bigList[0].ID != "tx-2" {
		t.Fatalf("unexpected MinAmount list: %v, err=%v", bigList, err)
	}
}
""",
    "pkg/audit/recorder.go": """package audit

import (
	"sync"
	"time"

	"example.com/ledgerd/pkg/model"
	"example.com/ledgerd/pkg/store"
)

// AuditEntry captures a structured record of a repository operation.
type AuditEntry struct {
	Timestamp  time.Time `json:"timestamp"`
	Operation  string    `json:"operation"`
	Resource   string    `json:"resource"`
	ResourceID string    `json:"resource_id"`
	Success    bool      `json:"success"`
	ErrorCode  string    `json:"error_code,omitempty"`
}

// AuditSink receives audit entries emitted by AuditingRepository.
type AuditSink interface {
	Record(entry AuditEntry)
	Entries() []AuditEntry
}

// MemoryAuditSink stores audit entries in memory in chronological order.
type MemoryAuditSink struct {
	mu      sync.RWMutex
	entries []AuditEntry
}

// NewMemoryAuditSink initializes an empty MemoryAuditSink.
func NewMemoryAuditSink() *MemoryAuditSink {
	return &MemoryAuditSink{
		entries: make([]AuditEntry, 0, 64),
	}
}

func (s *MemoryAuditSink) Record(entry AuditEntry) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if entry.Timestamp.IsZero() {
		entry.Timestamp = time.Now().UTC()
	}
	s.entries = append(s.entries, entry)
}

func (s *MemoryAuditSink) Entries() []AuditEntry {
	s.mu.RLock()
	defer s.mu.RUnlock()
	cp := make([]AuditEntry, len(s.entries))
	copy(cp, s.entries)
	return cp
}

// FilterByOperation returns all recorded audit entries matching op.
func (s *MemoryAuditSink) FilterByOperation(op string) []AuditEntry {
	s.mu.RLock()
	defer s.mu.RUnlock()
	out := make([]AuditEntry, 0)
	for _, e := range s.entries {
		if e.Operation == op {
			out = append(out, e)
		}
	}
	return out
}

// AuditingRepository wraps a store.LedgerRepository and emits AuditEntry records.
type AuditingRepository struct {
	next store.LedgerRepository
	sink AuditSink
}

// NewAuditingRepository creates an AuditingRepository decorating next.
func NewAuditingRepository(next store.LedgerRepository, sink AuditSink) *AuditingRepository {
	if sink == nil {
		sink = NewMemoryAuditSink()
	}
	return &AuditingRepository{
		next: next,
		sink: sink,
	}
}

// Sink returns the configured AuditSink.
func (a *AuditingRepository) Sink() AuditSink {
	return a.sink
}

func (a *AuditingRepository) emit(op, resource, id string, err error) {
	a.sink.Record(AuditEntry{
		Timestamp:  time.Now().UTC(),
		Operation:  op,
		Resource:   resource,
		ResourceID: id,
		Success:    err == nil,
		ErrorCode:  model.ErrorCode(err),
	})
}

func (a *AuditingRepository) CreateAccount(acc *model.Account) error {
	err := a.next.CreateAccount(acc)
	id := ""
	if acc != nil {
		id = acc.ID
	}
	a.emit("create_account", "account", id, err)
	return err
}

func (a *AuditingRepository) GetAccount(id string) (*model.Account, error) {
	acc, err := a.next.GetAccount(id)
	a.emit("get_account", "account", id, err)
	return acc, err
}

func (a *AuditingRepository) UpdateAccount(acc *model.Account) error {
	err := a.next.UpdateAccount(acc)
	id := ""
	if acc != nil {
		id = acc.ID
	}
	a.emit("update_account", "account", id, err)
	return err
}

func (a *AuditingRepository) ListAccounts(owner string) ([]*model.Account, error) {
	list, err := a.next.ListAccounts(owner)
	a.emit("list_accounts", "account", owner, err)
	return list, err
}

func (a *AuditingRepository) CreateTransfer(tx *model.Transfer) error {
	err := a.next.CreateTransfer(tx)
	id := ""
	if tx != nil {
		id = tx.ID
	}
	a.emit("create_transfer", "transfer", id, err)
	return err
}

func (a *AuditingRepository) GetTransfer(id string) (*model.Transfer, error) {
	tx, err := a.next.GetTransfer(id)
	a.emit("get_transfer", "transfer", id, err)
	return tx, err
}

func (a *AuditingRepository) UpdateTransfer(tx *model.Transfer) error {
	err := a.next.UpdateTransfer(tx)
	id := ""
	if tx != nil {
		id = tx.ID
	}
	a.emit("update_transfer", "transfer", id, err)
	return err
}

func (a *AuditingRepository) ListTransfers(filter model.TransferFilter) ([]*model.Transfer, error) {
	list, err := a.next.ListTransfers(filter)
	a.emit("list_transfers", "transfer", filter.AccountID, err)
	return list, err
}
""",
    "pkg/audit/audit_test.go": """package audit

import (
	"testing"

	"example.com/ledgerd/pkg/model"
	"example.com/ledgerd/pkg/store"
)

func TestAuditingRepositoryRecordsWritesAndReads(t *testing.T) {
	base := store.NewMemoryRepository()
	sink := NewMemoryAuditSink()
	repo := NewAuditingRepository(base, sink)

	acc := &model.Account{
		ID:           "acc-audit-1",
		Owner:        "dana",
		Currency:     model.CurrencyUSD,
		BalanceCents: 4000,
		Status:       model.AccountActive,
	}
	if err := repo.CreateAccount(acc); err != nil {
		t.Fatalf("CreateAccount failed: %v", err)
	}
	if _, err := repo.GetAccount("acc-audit-1"); err != nil {
		t.Fatalf("GetAccount failed: %v", err)
	}
	if _, err := repo.GetAccount("missing"); err == nil {
		t.Fatalf("expected missing account error")
	}

	entries := sink.Entries()
	if len(entries) != 3 {
		t.Fatalf("expected 3 audit entries, got %d", len(entries))
	}
	if entries[0].Operation != "create_account" || !entries[0].Success {
		t.Fatalf("unexpected first entry: %+v", entries[0])
	}
	if entries[2].Success || entries[2].ErrorCode != "NOT_FOUND" {
		t.Fatalf("unexpected failed entry: %+v", entries[2])
	}
}
""",
    "pkg/service/ledger.go": """package service

import (
	"fmt"
	"sync/atomic"
	"time"

	"example.com/ledgerd/pkg/model"
	"example.com/ledgerd/pkg/store"
)

// PostTransferRequest holds inputs for posting a double-entry transfer.
type PostTransferRequest struct {
	FromAccountID string         `json:"from_account_id"`
	ToAccountID   string         `json:"to_account_id"`
	AmountCents   int64          `json:"amount_cents"`
	Currency      model.Currency `json:"currency"`
	Memo          string         `json:"memo,omitempty"`
}

// StatementLine represents a single settled or reversed movement for an account.
type StatementLine struct {
	TransferID     string               `json:"transfer_id"`
	Direction      string               `json:"direction"`
	CounterpartyID string               `json:"counterparty_id"`
	DeltaCents     int64                `json:"delta_cents"`
	Status         model.TransferStatus `json:"status"`
	Memo           string               `json:"memo,omitempty"`
	Timestamp      time.Time            `json:"timestamp"`
}

// Statement summarizes an account's current balance and transaction history.
type Statement struct {
	Account      *model.Account  `json:"account"`
	TotalCredits int64           `json:"total_credits_cents"`
	TotalDebits  int64           `json:"total_debits_cents"`
	Lines        []StatementLine `json:"lines"`
}

// LedgerService coordinates domain rules across accounts and transfers.
type LedgerService struct {
	repo  store.LedgerRepository
	seq   atomic.Int64
	nowFn func() time.Time
}

// NewLedgerService creates a LedgerService backed by repo.
func NewLedgerService(repo store.LedgerRepository) *LedgerService {
	return &LedgerService{
		repo:  repo,
		nowFn: func() time.Time { return time.Now().UTC() },
	}
}

func (s *LedgerService) nextID(prefix string) string {
	n := s.seq.Add(1)
	return fmt.Sprintf("%s-%06d", prefix, n)
}

// OpenAccount validates inputs and creates a new active ledger account.
func (s *LedgerService) OpenAccount(owner string, currency model.Currency, initialCents int64) (*model.Account, error) {
	now := s.nowFn()
	acc := &model.Account{
		ID:           s.nextID("acc"),
		Owner:        owner,
		Currency:     currency,
		BalanceCents: initialCents,
		Status:       model.AccountActive,
		CreatedAt:    now,
		UpdatedAt:    now,
	}
	if err := acc.Validate(); err != nil {
		return nil, err
	}
	if err := s.repo.CreateAccount(acc); err != nil {
		return nil, err
	}
	return acc, nil
}

// GetAccount retrieves a single account by ID.
func (s *LedgerService) GetAccount(id string) (*model.Account, error) {
	return s.repo.GetAccount(id)
}

// FreezeAccount transitions an active account into FROZEN status.
func (s *LedgerService) FreezeAccount(id string) (*model.Account, error) {
	acc, err := s.repo.GetAccount(id)
	if err != nil {
		return nil, err
	}
	if acc.Status == model.AccountClosed {
		return nil, model.WrapError("freeze", "account", id, model.ErrInvalidInput, "cannot freeze closed account")
	}
	acc.Status = model.AccountFrozen
	if err := s.repo.UpdateAccount(acc); err != nil {
		return nil, err
	}
	return acc, nil
}

// PostTransfer validates, debits the source, credits the destination, and settles a transfer.
func (s *LedgerService) PostTransfer(req PostTransferRequest) (*model.Transfer, error) {
	if req.FromAccountID == "" || req.ToAccountID == "" {
		return nil, model.WrapError("post_transfer", "transfer", "", model.ErrInvalidInput, "missing account ids")
	}
	if req.FromAccountID == req.ToAccountID {
		return nil, model.WrapError("post_transfer", "transfer", "", model.ErrInvalidInput, "cannot transfer to same account")
	}
	if req.AmountCents <= 0 {
		return nil, model.WrapError("post_transfer", "transfer", "", model.ErrInvalidInput, "amount must be positive")
	}
	if !req.Currency.Valid() {
		return nil, model.WrapError("post_transfer", "transfer", "", model.ErrInvalidInput, "invalid currency")
	}

	fromAcc, err := s.repo.GetAccount(req.FromAccountID)
	if err != nil {
		return nil, err
	}
	toAcc, err := s.repo.GetAccount(req.ToAccountID)
	if err != nil {
		return nil, err
	}

	if fromAcc.Currency != req.Currency || toAcc.Currency != req.Currency {
		return nil, model.WrapError("post_transfer", "transfer", "", model.ErrCurrencyMismatch,
			fmt.Sprintf("from=%s to=%s req=%s", fromAcc.Currency, toAcc.Currency, req.Currency))
	}
	if err := fromAcc.CanDebit(req.AmountCents); err != nil {
		return nil, err
	}
	if err := toAcc.CanCredit(req.AmountCents); err != nil {
		return nil, err
	}

	now := s.nowFn()
	tx := &model.Transfer{
		ID:            s.nextID("tx"),
		FromAccountID: req.FromAccountID,
		ToAccountID:   req.ToAccountID,
		AmountCents:   req.AmountCents,
		Currency:      req.Currency,
		Status:        model.TransferPending,
		Memo:          req.Memo,
		CreatedAt:     now,
		UpdatedAt:     now,
	}
	if err := s.repo.CreateTransfer(tx); err != nil {
		return nil, err
	}

	fromAcc.BalanceCents -= req.AmountCents
	if err := s.repo.UpdateAccount(fromAcc); err != nil {
		tx.Status = model.TransferFailed
		_ = s.repo.UpdateTransfer(tx)
		return nil, err
	}

	toAcc.BalanceCents += req.AmountCents
	if err := s.repo.UpdateAccount(toAcc); err != nil {
		fromAcc.BalanceCents += req.AmountCents
		_ = s.repo.UpdateAccount(fromAcc)
		tx.Status = model.TransferFailed
		_ = s.repo.UpdateTransfer(tx)
		return nil, err
	}

	tx.Status = model.TransferSettled
	if err := s.repo.UpdateTransfer(tx); err != nil {
		return nil, err
	}
	return tx, nil
}

// ReverseTransfer reverses a previously settled transfer and restores account balances.
func (s *LedgerService) ReverseTransfer(transferID string, reason string) (*model.Transfer, error) {
	tx, err := s.repo.GetTransfer(transferID)
	if err != nil {
		return nil, err
	}
	if !tx.CanTransition(model.TransferReversed) {
		return nil, model.WrapError("reverse_transfer", "transfer", transferID, model.ErrTransferState,
			fmt.Sprintf("cannot reverse transfer in status %s", tx.Status))
	}

	fromAcc, err := s.repo.GetAccount(tx.FromAccountID)
	if err != nil {
		return nil, err
	}
	toAcc, err := s.repo.GetAccount(tx.ToAccountID)
	if err != nil {
		return nil, err
	}
	if toAcc.BalanceCents < tx.AmountCents {
		return nil, model.WrapError("reverse_transfer", "account", toAcc.ID, model.ErrInsufficientFunds,
			"destination account lacks funds for reversal")
	}

	toAcc.BalanceCents -= tx.AmountCents
	if err := s.repo.UpdateAccount(toAcc); err != nil {
		return nil, err
	}
	fromAcc.BalanceCents += tx.AmountCents
	if err := s.repo.UpdateAccount(fromAcc); err != nil {
		toAcc.BalanceCents += tx.AmountCents
		_ = s.repo.UpdateAccount(toAcc)
		return nil, err
	}

	tx.Status = model.TransferReversed
	tx.ReversalReason = reason
	if err := s.repo.UpdateTransfer(tx); err != nil {
		return nil, err
	}
	return tx, nil
}

// AccountStatement builds a full transaction statement for accountID.
func (s *LedgerService) AccountStatement(accountID string) (*Statement, error) {
	acc, err := s.repo.GetAccount(accountID)
	if err != nil {
		return nil, err
	}
	transfers, err := s.repo.ListTransfers(model.TransferFilter{AccountID: accountID})
	if err != nil {
		return nil, err
	}

	stmt := &Statement{
		Account: acc,
		Lines:   make([]StatementLine, 0, len(transfers)),
	}
	for _, tx := range transfers {
		if tx.Status != model.TransferSettled && tx.Status != model.TransferReversed {
			continue
		}
		line := StatementLine{
			TransferID: tx.ID,
			Status:     tx.Status,
			Memo:       tx.Memo,
			Timestamp:  tx.UpdatedAt,
		}
		if tx.FromAccountID == accountID {
			line.Direction = "DEBIT"
			line.CounterpartyID = tx.ToAccountID
			line.DeltaCents = -tx.AmountCents
			if tx.Status == model.TransferSettled {
				stmt.TotalDebits += tx.AmountCents
			}
		} else {
			line.Direction = "CREDIT"
			line.CounterpartyID = tx.FromAccountID
			line.DeltaCents = tx.AmountCents
			if tx.Status == model.TransferSettled {
				stmt.TotalCredits += tx.AmountCents
			}
		}
		stmt.Lines = append(stmt.Lines, line)
	}
	return stmt, nil
}
""",
    "pkg/service/reconcile.go": """package service

import (
	"fmt"
	"time"

	"example.com/ledgerd/pkg/model"
	"example.com/ledgerd/pkg/store"
)

// CurrencySummary aggregates balances and transfer volume for one currency.
type CurrencySummary struct {
	Currency           model.Currency `json:"currency"`
	AccountCount       int            `json:"account_count"`
	TotalBalanceCents  int64          `json:"total_balance_cents"`
	SettledVolumeCents int64          `json:"settled_volume_cents"`
	PendingCount       int            `json:"pending_count"`
	ReversedCount      int            `json:"reversed_count"`
	FailedCount        int            `json:"failed_count"`
}

// ReconciliationReport captures ledger health and anomaly findings.
type ReconciliationReport struct {
	GeneratedAt   time.Time                          `json:"generated_at"`
	ByCurrency    map[model.Currency]CurrencySummary `json:"by_currency"`
	Anomalies     []string                           `json:"anomalies"`
	Healthy       bool                               `json:"healthy"`
	TotalAccounts int                                `json:"total_accounts"`
	TotalTransfer int                                `json:"total_transfers"`
}

// Reconciler inspects accounts and transfers to verify ledger invariants.
type Reconciler struct {
	repo store.LedgerRepository
}

// NewReconciler constructs a Reconciler reading from repo.
func NewReconciler(repo store.LedgerRepository) *Reconciler {
	return &Reconciler{repo: repo}
}

// Reconcile scans all accounts and transfers and produces a ReconciliationReport.
func (r *Reconciler) Reconcile() (*ReconciliationReport, error) {
	accounts, err := r.repo.ListAccounts("")
	if err != nil {
		return nil, err
	}
	transfers, err := r.repo.ListTransfers(model.TransferFilter{})
	if err != nil {
		return nil, err
	}

	report := &ReconciliationReport{
		GeneratedAt:   time.Now().UTC(),
		ByCurrency:    make(map[model.Currency]CurrencySummary),
		Anomalies:     make([]string, 0),
		TotalAccounts: len(accounts),
		TotalTransfer: len(transfers),
	}

	accIndex := make(map[string]*model.Account, len(accounts))
	for _, acc := range accounts {
		accIndex[acc.ID] = acc
		sum := report.ByCurrency[acc.Currency]
		sum.Currency = acc.Currency
		sum.AccountCount++
		sum.TotalBalanceCents += acc.BalanceCents
		report.ByCurrency[acc.Currency] = sum
		if acc.BalanceCents < 0 {
			report.Anomalies = append(report.Anomalies,
				fmt.Sprintf("account %s has negative balance %d", acc.ID, acc.BalanceCents))
		}
	}

	for _, tx := range transfers {
		sum := report.ByCurrency[tx.Currency]
		sum.Currency = tx.Currency
		switch tx.Status {
		case model.TransferSettled:
			sum.SettledVolumeCents += tx.AmountCents
		case model.TransferPending:
			sum.PendingCount++
			report.Anomalies = append(report.Anomalies,
				fmt.Sprintf("transfer %s stuck in PENDING state", tx.ID))
		case model.TransferReversed:
			sum.ReversedCount++
		case model.TransferFailed:
			sum.FailedCount++
		}
		report.ByCurrency[tx.Currency] = sum

		fromAcc, okFrom := accIndex[tx.FromAccountID]
		toAcc, okTo := accIndex[tx.ToAccountID]
		if !okFrom || !okTo {
			report.Anomalies = append(report.Anomalies,
				fmt.Sprintf("transfer %s references unknown account(s) %s -> %s", tx.ID, tx.FromAccountID, tx.ToAccountID))
			continue
		}
		if fromAcc.Currency != tx.Currency || toAcc.Currency != tx.Currency {
			report.Anomalies = append(report.Anomalies,
				fmt.Sprintf("transfer %s currency %s mismatches accounts", tx.ID, tx.Currency))
		}
	}

	report.Healthy = len(report.Anomalies) == 0
	return report, nil
}
""",
    "pkg/service/ledger_test.go": """package service

import (
	"errors"
	"testing"

	"example.com/ledgerd/pkg/audit"
	"example.com/ledgerd/pkg/model"
	"example.com/ledgerd/pkg/store"
)

func TestLedgerServiceTransferAndReversal(t *testing.T) {
	mem := store.NewMemoryRepository()
	cached := store.NewCachedRepository(mem)
	sink := audit.NewMemoryAuditSink()
	audited := audit.NewAuditingRepository(cached, sink)
	svc := NewLedgerService(audited)

	alice, err := svc.OpenAccount("alice", model.CurrencyUSD, 20000)
	if err != nil {
		t.Fatalf("OpenAccount alice: %v", err)
	}
	bob, err := svc.OpenAccount("bob", model.CurrencyUSD, 5000)
	if err != nil {
		t.Fatalf("OpenAccount bob: %v", err)
	}

	tx, err := svc.PostTransfer(PostTransferRequest{
		FromAccountID: alice.ID,
		ToAccountID:   bob.ID,
		AmountCents:   7500,
		Currency:      model.CurrencyUSD,
		Memo:          "invoice-42",
	})
	if err != nil {
		t.Fatalf("PostTransfer: %v", err)
	}
	if tx.Status != model.TransferSettled {
		t.Fatalf("expected settled transfer, got %s", tx.Status)
	}

	gotAlice, _ := svc.GetAccount(alice.ID)
	gotBob, _ := svc.GetAccount(bob.ID)
	if gotAlice.BalanceCents != 12500 || gotBob.BalanceCents != 12500 {
		t.Fatalf("unexpected balances: alice=%d bob=%d", gotAlice.BalanceCents, gotBob.BalanceCents)
	}

	rev, err := svc.ReverseTransfer(tx.ID, "customer dispute")
	if err != nil {
		t.Fatalf("ReverseTransfer: %v", err)
	}
	if rev.Status != model.TransferReversed {
		t.Fatalf("expected reversed status, got %s", rev.Status)
	}

	gotAlice, _ = svc.GetAccount(alice.ID)
	gotBob, _ = svc.GetAccount(bob.ID)
	if gotAlice.BalanceCents != 20000 || gotBob.BalanceCents != 5000 {
		t.Fatalf("balances not restored: alice=%d bob=%d", gotAlice.BalanceCents, gotBob.BalanceCents)
	}
}

func TestLedgerServiceFreezeBlocksDebit(t *testing.T) {
	svc := NewLedgerService(store.NewMemoryRepository())
	a, _ := svc.OpenAccount("alice", model.CurrencyUSD, 10000)
	b, _ := svc.OpenAccount("bob", model.CurrencyUSD, 1000)

	if _, err := svc.FreezeAccount(a.ID); err != nil {
		t.Fatalf("FreezeAccount: %v", err)
	}

	_, err := svc.PostTransfer(PostTransferRequest{
		FromAccountID: a.ID,
		ToAccountID:   b.ID,
		AmountCents:   500,
		Currency:      model.CurrencyUSD,
	})
	if !errors.Is(err, model.ErrAccountFrozen) {
		t.Fatalf("expected ErrAccountFrozen, got %v", err)
	}
}

func TestReconcilerReport(t *testing.T) {
	mem := store.NewMemoryRepository()
	svc := NewLedgerService(mem)
	rec := NewReconciler(mem)

	a, _ := svc.OpenAccount("alice", model.CurrencyUSD, 10000)
	b, _ := svc.OpenAccount("bob", model.CurrencyUSD, 5000)
	_, err := svc.PostTransfer(PostTransferRequest{
		FromAccountID: a.ID,
		ToAccountID:   b.ID,
		AmountCents:   2500,
		Currency:      model.CurrencyUSD,
	})
	if err != nil {
		t.Fatalf("PostTransfer: %v", err)
	}

	report, err := rec.Reconcile()
	if err != nil {
		t.Fatalf("Reconcile: %v", err)
	}
	if !report.Healthy {
		t.Fatalf("expected healthy report, anomalies: %v", report.Anomalies)
	}
	usd := report.ByCurrency[model.CurrencyUSD]
	if usd.TotalBalanceCents != 15000 || usd.SettledVolumeCents != 2500 {
		t.Fatalf("unexpected USD summary: %+v", usd)
	}
}
""",
    "pkg/httpapi/middleware.go": """package httpapi

import (
	"encoding/json"
	"errors"
	"net/http"
	"strconv"
	"strings"

	"example.com/ledgerd/pkg/model"
)

// ErrorResponse is the standard JSON error envelope returned by the HTTP API.
type ErrorResponse struct {
	Code    string `json:"code"`
	Message string `json:"message"`
}

// writeJSON serializes payload as application/json with the given HTTP status.
func writeJSON(w http.ResponseWriter, status int, payload any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(payload)
}

// writeError maps domain errors to HTTP status codes and writes an ErrorResponse.
func writeError(w http.ResponseWriter, err error) {
	status := statusForError(err)
	writeJSON(w, status, ErrorResponse{
		Code:    model.ErrorCode(err),
		Message: err.Error(),
	})
}

func statusForError(err error) int {
	switch {
	case err == nil:
		return http.StatusOK
	case errors.Is(err, model.ErrNotFound):
		return http.StatusNotFound
	case errors.Is(err, model.ErrAlreadyExists):
		return http.StatusConflict
	case errors.Is(err, model.ErrInvalidInput),
		errors.Is(err, model.ErrInsufficientFunds),
		errors.Is(err, model.ErrAccountFrozen),
		errors.Is(err, model.ErrCurrencyMismatch),
		errors.Is(err, model.ErrTransferState):
		return http.StatusBadRequest
	case errors.Is(err, model.ErrTransient):
		return http.StatusServiceUnavailable
	default:
		return http.StatusInternalServerError
	}
}

// idempotencyKeyFromRequest extracts a trimmed Idempotency-Key header if present.
func idempotencyKeyFromRequest(r *http.Request) string {
	return strings.TrimSpace(r.Header.Get("Idempotency-Key"))
}

// expectedVersionFromRequest parses an optional positive If-Match-Version header.
func expectedVersionFromRequest(r *http.Request) (int64, error) {
	raw := strings.TrimSpace(r.Header.Get("If-Match-Version"))
	if raw == "" {
		return 0, nil
	}
	v, err := strconv.ParseInt(raw, 10, 64)
	if err != nil || v <= 0 {
		return 0, model.WrapError("parse_header", "http", "If-Match-Version", model.ErrInvalidInput,
			"If-Match-Version must be a positive integer")
	}
	return v, nil
}
""",
    "pkg/httpapi/handler.go": """package httpapi

import (
	"encoding/json"
	"net/http"

	"example.com/ledgerd/pkg/model"
	"example.com/ledgerd/pkg/service"
)

// Handler exposes LedgerService and Reconciler over HTTP/JSON.
type Handler struct {
	svc        *service.LedgerService
	reconciler *service.Reconciler
	mux        *http.ServeMux
}

// NewHandler wires routes onto an http.ServeMux.
func NewHandler(svc *service.LedgerService, reconciler *service.Reconciler) *Handler {
	h := &Handler{
		svc:        svc,
		reconciler: reconciler,
		mux:        http.NewServeMux(),
	}
	h.routes()
	return h
}

func (h *Handler) routes() {
	h.mux.HandleFunc("POST /accounts", h.handleCreateAccount)
	h.mux.HandleFunc("GET /accounts/{id}", h.handleGetAccount)
	h.mux.HandleFunc("POST /accounts/{id}/freeze", h.handleFreezeAccount)
	h.mux.HandleFunc("GET /accounts/{id}/statement", h.handleAccountStatement)
	h.mux.HandleFunc("POST /transfers", h.handlePostTransfer)
	h.mux.HandleFunc("POST /transfers/{id}/reverse", h.handleReverseTransfer)
	h.mux.HandleFunc("GET /reconcile", h.handleReconcile)
}

func (h *Handler) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	h.mux.ServeHTTP(w, r)
}

type createAccountBody struct {
	Owner        string         `json:"owner"`
	Currency     model.Currency `json:"currency"`
	BalanceCents int64          `json:"balance_cents"`
}

func (h *Handler) handleCreateAccount(w http.ResponseWriter, r *http.Request) {
	var body createAccountBody
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeError(w, model.WrapError("decode", "account", "", model.ErrInvalidInput, err.Error()))
		return
	}
	acc, err := h.svc.OpenAccount(body.Owner, body.Currency, body.BalanceCents)
	if err != nil {
		writeError(w, err)
		return
	}
	writeJSON(w, http.StatusCreated, acc)
}

func (h *Handler) handleGetAccount(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	acc, err := h.svc.GetAccount(id)
	if err != nil {
		writeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, acc)
}

func (h *Handler) handleFreezeAccount(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	acc, err := h.svc.FreezeAccount(id)
	if err != nil {
		writeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, acc)
}

func (h *Handler) handleAccountStatement(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	stmt, err := h.svc.AccountStatement(id)
	if err != nil {
		writeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, stmt)
}

func (h *Handler) handlePostTransfer(w http.ResponseWriter, r *http.Request) {
	var req service.PostTransferRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeError(w, model.WrapError("decode", "transfer", "", model.ErrInvalidInput, err.Error()))
		return
	}
	tx, err := h.svc.PostTransfer(req)
	if err != nil {
		writeError(w, err)
		return
	}
	writeJSON(w, http.StatusCreated, tx)
}

type reverseTransferBody struct {
	Reason string `json:"reason"`
}

func (h *Handler) handleReverseTransfer(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	var body reverseTransferBody
	_ = json.NewDecoder(r.Body).Decode(&body)
	tx, err := h.svc.ReverseTransfer(id, body.Reason)
	if err != nil {
		writeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, tx)
}

func (h *Handler) handleReconcile(w http.ResponseWriter, r *http.Request) {
	if h.reconciler == nil {
		writeError(w, model.WrapError("reconcile", "ledger", "", model.ErrInvalidInput, "reconciler not configured"))
		return
	}
	report, err := h.reconciler.Reconcile()
	if err != nil {
		writeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, report)
}
""",
    "pkg/httpapi/handler_test.go": """package httpapi

import (
	"bytes"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

	"example.com/ledgerd/pkg/model"
	"example.com/ledgerd/pkg/service"
	"example.com/ledgerd/pkg/store"
)

func setupTestHandler() *Handler {
	repo := store.NewMemoryRepository()
	svc := service.NewLedgerService(repo)
	rec := service.NewReconciler(repo)
	return NewHandler(svc, rec)
}

func TestHTTPAccountAndTransferFlow(t *testing.T) {
	h := setupTestHandler()

	create := func(owner string, balance int64) model.Account {
		t.Helper()
		body, _ := json.Marshal(map[string]any{
			"owner":         owner,
			"currency":      "USD",
			"balance_cents": balance,
		})
		req := httptest.NewRequest(http.MethodPost, "/accounts", bytes.NewReader(body))
		rr := httptest.NewRecorder()
		h.ServeHTTP(rr, req)
		if rr.Code != http.StatusCreated {
			t.Fatalf("create account status=%d body=%s", rr.Code, rr.Body.String())
		}
		var acc model.Account
		if err := json.NewDecoder(rr.Body).Decode(&acc); err != nil {
			t.Fatalf("decode account: %v", err)
		}
		return acc
	}

	a := create("alice", 15000)
	b := create("bob", 2000)

	txBody, _ := json.Marshal(map[string]any{
		"from_account_id": a.ID,
		"to_account_id":   b.ID,
		"amount_cents":    4500,
		"currency":        "USD",
		"memo":            "subscription",
	})
	req := httptest.NewRequest(http.MethodPost, "/transfers", bytes.NewReader(txBody))
	rr := httptest.NewRecorder()
	h.ServeHTTP(rr, req)
	if rr.Code != http.StatusCreated {
		t.Fatalf("post transfer status=%d body=%s", rr.Code, rr.Body.String())
	}

	stmtReq := httptest.NewRequest(http.MethodGet, "/accounts/"+a.ID+"/statement", nil)
	stmtRR := httptest.NewRecorder()
	h.ServeHTTP(stmtRR, stmtReq)
	if stmtRR.Code != http.StatusOK {
		t.Fatalf("statement status=%d", stmtRR.Code)
	}
	var stmt service.Statement
	if err := json.NewDecoder(stmtRR.Body).Decode(&stmt); err != nil {
		t.Fatalf("decode statement: %v", err)
	}
	if stmt.Account.BalanceCents != 10500 || stmt.TotalDebits != 4500 {
		t.Fatalf("unexpected statement: balance=%d debits=%d", stmt.Account.BalanceCents, stmt.TotalDebits)
	}

	recReq := httptest.NewRequest(http.MethodGet, "/reconcile", nil)
	recRR := httptest.NewRecorder()
	h.ServeHTTP(recRR, recReq)
	if recRR.Code != http.StatusOK {
		t.Fatalf("reconcile status=%d", recRR.Code)
	}
}
""",
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel_path, content in FILES.items():
        target = workspace / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
