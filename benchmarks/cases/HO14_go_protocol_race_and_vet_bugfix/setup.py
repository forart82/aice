#!/usr/bin/env python3
"""Materialize the self-contained Go fluxbroker repository inside argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

BASELINE_VISIBLE_TESTS = 13

FILES: dict[str, str] = {}

FILES["go.mod"] = """\
module example.com/fluxbroker

go 1.22
"""

FILES["README.md"] = """\
# fluxbroker

Standard-library multiplexed session and topic broker with fencing-token leases,
binary wire framing, thread-safe metrics, and bounded audit logging.

## Verification

```bash
go vet ./...
go test -race -v -count=1 ./...
```
"""

FILES["pkg/protocol/frame.go"] = """\
package protocol

import (
	"encoding/binary"
	"errors"
	"fmt"
	"hash/crc32"
)

const (
	ProtocolVersion uint8 = 1
	MaxPayloadSize        = 64 * 1024
	HeaderSize            = 21
)

var MagicBytes = [2]byte{0x46, 0x42} // "FB"

var (
	ErrInvalidMagic       = errors.New("protocol: invalid frame magic")
	ErrUnsupportedVersion = errors.New("protocol: unsupported protocol version")
	ErrInvalidFrameType   = errors.New("protocol: invalid frame type")
	ErrPayloadTooLarge    = errors.New("protocol: payload exceeds max size")
	ErrTruncatedFrame     = errors.New("protocol: truncated or mismatched frame length")
	ErrChecksumMismatch   = errors.New("protocol: crc32 checksum mismatch")
	ErrMalformedPublish   = errors.New("protocol: malformed publish payload")
)

// FrameType identifies the wire operation carried by a Frame.
type FrameType uint8

const (
	FrameHandshake    FrameType = 1
	FrameHandshakeAck FrameType = 2
	FramePublish      FrameType = 3
	FrameAck          FrameType = 4
	FrameNack         FrameType = 5
	FrameHeartbeat    FrameType = 6
	FrameDrain        FrameType = 7
	FrameClose        FrameType = 8
)

// Valid reports whether ft is a known wire frame type.
func (ft FrameType) Valid() bool {
	return ft >= FrameHandshake && ft <= FrameClose
}

// String returns a human-readable frame type label.
func (ft FrameType) String() string {
	switch ft {
	case FrameHandshake:
		return "HANDSHAKE"
	case FrameHandshakeAck:
		return "HANDSHAKE_ACK"
	case FramePublish:
		return "PUBLISH"
	case FrameAck:
		return "ACK"
	case FrameNack:
		return "NACK"
	case FrameHeartbeat:
		return "HEARTBEAT"
	case FrameDrain:
		return "DRAIN"
	case FrameClose:
		return "CLOSE"
	default:
		return fmt.Sprintf("UNKNOWN(%d)", uint8(ft))
	}
}

// Frame represents a single multiplexed wire frame.
type Frame struct {
	Version uint8
	Type    FrameType
	Flags   uint8
	Seq     uint64
	Payload []byte
}

// Clone returns a deep copy of the frame including its payload slice.
func (f Frame) Clone() Frame {
	var payloadCopy []byte
	if f.Payload != nil {
		payloadCopy = make([]byte, len(f.Payload))
		copy(payloadCopy, f.Payload)
	}
	return Frame{
		Version: f.Version,
		Type:    f.Type,
		Flags:   f.Flags,
		Seq:     f.Seq,
		Payload: payloadCopy,
	}
}

// EncodeFrame serializes f into a big-endian binary wire frame protected by IEEE CRC32.
//
// Wire layout (21-byte header + payload):
//
//	[0:2]   Magic "FB"
//	[2]     Version
//	[3]     Type
//	[4]     Flags
//	[5:13]  Seq (uint64 big-endian)
//	[13:17] PayloadLen (uint32 big-endian)
//	[17:21] CRC32 IEEE over bytes [0:17] + payload
//	[21:]   Payload
func EncodeFrame(f Frame) ([]byte, error) {
	version := f.Version
	if version == 0 {
		version = ProtocolVersion
	}
	if version != ProtocolVersion {
		return nil, ErrUnsupportedVersion
	}
	if !f.Type.Valid() {
		return nil, ErrInvalidFrameType
	}
	if len(f.Payload) > MaxPayloadSize {
		return nil, ErrPayloadTooLarge
	}

	buf := make([]byte, HeaderSize+len(f.Payload))
	buf[0] = MagicBytes[0]
	buf[1] = MagicBytes[1]
	buf[2] = version
	buf[3] = uint8(f.Type)
	buf[4] = f.Flags
	binary.BigEndian.PutUint64(buf[5:13], f.Seq)
	binary.BigEndian.PutUint32(buf[13:17], uint32(len(f.Payload)))
	copy(buf[HeaderSize:], f.Payload)

	h := crc32.NewIEEE()
	_, _ = h.Write(buf[0:17])
	_, _ = h.Write(buf[HeaderSize:])
	binary.BigEndian.PutUint32(buf[17:21], h.Sum32())

	return buf, nil
}

// DecodeFrame parses and validates a binary wire frame, verifying its CRC32 checksum.
func DecodeFrame(raw []byte) (Frame, error) {
	if len(raw) < HeaderSize {
		return Frame{}, ErrTruncatedFrame
	}
	if raw[0] != MagicBytes[0] || raw[1] != MagicBytes[1] {
		return Frame{}, ErrInvalidMagic
	}
	version := raw[2]
	if version != ProtocolVersion {
		return Frame{}, ErrUnsupportedVersion
	}
	ft := FrameType(raw[3])
	if !ft.Valid() {
		return Frame{}, ErrInvalidFrameType
	}
	flags := raw[4]
	seq := binary.BigEndian.Uint64(raw[5:13])
	payloadLen := int(binary.BigEndian.Uint32(raw[13:17]))
	if payloadLen > MaxPayloadSize {
		return Frame{}, ErrPayloadTooLarge
	}
	if len(raw) != HeaderSize+payloadLen {
		return Frame{}, ErrTruncatedFrame
	}

	expectedCRC := binary.BigEndian.Uint32(raw[17:21])
	h := crc32.NewIEEE()
	_, _ = h.Write(raw[0:17])
	_, _ = h.Write(raw[HeaderSize:])
	if h.Sum32() != expectedCRC {
		return Frame{}, ErrChecksumMismatch
	}

	payload := make([]byte, payloadLen)
	copy(payload, raw[HeaderSize:])

	return Frame{
		Version: version,
		Type:    ft,
		Flags:   flags,
		Seq:     seq,
		Payload: payload,
	}, nil
}

// BuildPublishPayload packs a topic string and message body into a FramePublish payload.
func BuildPublishPayload(topic string, body []byte) ([]byte, error) {
	if topic == "" || len(topic) > 0xFFFF {
		return nil, ErrMalformedPublish
	}
	if 2+len(topic)+len(body) > MaxPayloadSize {
		return nil, ErrPayloadTooLarge
	}
	out := make([]byte, 2+len(topic)+len(body))
	binary.BigEndian.PutUint16(out[0:2], uint16(len(topic)))
	copy(out[2:2+len(topic)], topic)
	copy(out[2+len(topic):], body)
	return out, nil
}

// ParsePublishPayload unpacks a FramePublish payload into topic and an owned copy of body.
func ParsePublishPayload(payload []byte) (string, []byte, error) {
	if len(payload) < 3 {
		return "", nil, ErrMalformedPublish
	}
	topicLen := int(binary.BigEndian.Uint16(payload[0:2]))
	if topicLen == 0 || 2+topicLen > len(payload) {
		return "", nil, ErrMalformedPublish
	}
	topic := string(payload[2 : 2+topicLen])
	body := make([]byte, len(payload)-(2+topicLen))
	copy(body, payload[2+topicLen:])
	return topic, body, nil
}
"""

FILES["pkg/protocol/session.go"] = """\
package protocol

import (
	"errors"
	"sync"
	"time"
)

// SessionState enumerates the lifecycle states of a multiplexed protocol session.
type SessionState int

const (
	StateInit SessionState = iota
	StateHandshaking
	StateActive
	StateDraining
	StateClosed
)

func (st SessionState) String() string {
	switch st {
	case StateInit:
		return "INIT"
	case StateHandshaking:
		return "HANDSHAKING"
	case StateActive:
		return "ACTIVE"
	case StateDraining:
		return "DRAINING"
	case StateClosed:
		return "CLOSED"
	default:
		return "UNKNOWN"
	}
}

var (
	ErrInvalidTransition = errors.New("protocol: invalid session state transition")
	ErrSessionNotActive  = errors.New("protocol: session is not active")
	ErrSessionDraining   = errors.New("protocol: session is draining")
	ErrSessionClosed     = errors.New("protocol: session is closed")
	ErrUnknownSequence   = errors.New("protocol: unknown sequence number")
	ErrWindowFull        = errors.New("protocol: in-flight window is full")
)

// SessionConfig tunes flow-control and timeout limits for a Session.
type SessionConfig struct {
	MaxInFlight int
	IdleTimeout time.Duration
}

// SessionStats captures a point-in-time snapshot of session counters and state.
type SessionStats struct {
	ID                   string
	State                SessionState
	LastSentSeq          uint64
	HighestContiguousAck uint64
	PendingCount         int
	FramesReceived       uint64
	FramesRejected       uint64
	DuplicateAcks        uint64
}

// Session manages per-connection state transitions, flow-control sequence tracking,
// and frame dispatch rules.
type Session struct {
	mu                   sync.RWMutex
	id                   string
	state                SessionState
	cfg                  SessionConfig
	lastSentSeq          uint64
	highestContiguousAck uint64
	pending              map[uint64]struct{}
	acked                map[uint64]struct{}
	framesReceived       uint64
	framesRejected       uint64
	duplicateAcks        uint64
	lastActivity         time.Time
	nowFn                func() time.Time
}

// NewSession constructs a Session starting in StateInit.
func NewSession(id string, cfg SessionConfig, nowFn func() time.Time) *Session {
	if cfg.MaxInFlight <= 0 {
		cfg.MaxInFlight = 64
	}
	if cfg.IdleTimeout <= 0 {
		cfg.IdleTimeout = 30 * time.Second
	}
	if nowFn == nil {
		nowFn = time.Now
	}
	return &Session{
		id:           id,
		state:        StateInit,
		cfg:          cfg,
		pending:      make(map[uint64]struct{}),
		acked:        make(map[uint64]struct{}),
		lastActivity: nowFn(),
		nowFn:        nowFn,
	}
}

// ID returns the immutable session identifier.
func (s *Session) ID() string {
	return s.id
}

// State returns the current session lifecycle state.
func (s *Session) State() SessionState {
	return s.state
}

// Transition advances the session state according to the allowed transition matrix.
func (s *Session) Transition(next SessionState) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.transitionLocked(next)
}

func (s *Session) transitionLocked(next SessionState) error {
	if s.state == StateClosed && next == StateClosed {
		return nil
	}
	allowed := false
	switch s.state {
	case StateInit:
		allowed = next == StateHandshaking || next == StateClosed
	case StateHandshaking:
		allowed = next == StateActive || next == StateClosed
	case StateActive:
		allowed = next == StateDraining || next == StateClosed
	case StateDraining:
		allowed = next == StateClosed
	case StateClosed:
		allowed = false
	}
	if !allowed {
		return ErrInvalidTransition
	}
	s.state = next
	s.lastActivity = s.nowFn()
	return nil
}

// NextSeq reserves the next outbound sequence number while the session is active.
func (s *Session) NextSeq() (uint64, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	switch s.state {
	case StateDraining:
		return 0, ErrSessionDraining
	case StateClosed:
		return 0, ErrSessionClosed
	case StateActive:
	default:
		return 0, ErrSessionNotActive
	}

	if len(s.pending) >= s.cfg.MaxInFlight {
		return 0, ErrWindowFull
	}

	s.lastSentSeq++
	seq := s.lastSentSeq
	s.pending[seq] = struct{}{}
	s.lastActivity = s.nowFn()
	return seq, nil
}

// RecordAck acknowledges an outbound sequence number.
// Returns (true, nil) if seq transitioned from pending to acknowledged,
// (false, nil) for idempotent duplicate ACKs, or ErrUnknownSequence for invalid seq.
func (s *Session) RecordAck(seq uint64) (bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.recordAckLocked(seq)
}

func (s *Session) recordAckLocked(seq uint64) (bool, error) {
	if seq == 0 || seq > s.lastSentSeq {
		return false, ErrUnknownSequence
	}
	if _, ok := s.pending[seq]; !ok {
		return false, ErrUnknownSequence
	}
	delete(s.pending, seq)
	s.acked[seq] = struct{}{}
	if seq == s.highestContiguousAck+1 {
		s.highestContiguousAck = seq
		delete(s.acked, seq)
	}
	s.lastActivity = s.nowFn()
	return true, nil
}

// HandleFrame validates and processes an inbound wire frame against the current state.
func (s *Session) HandleFrame(f Frame) (*Frame, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	if !f.Type.Valid() {
		s.framesRejected++
		return nil, ErrInvalidFrameType
	}
	s.framesReceived++
	s.lastActivity = s.nowFn()

	switch s.state {
	case StateInit:
		switch f.Type {
		case FrameHandshake:
			if err := s.transitionLocked(StateHandshaking); err != nil {
				s.framesRejected++
				return nil, err
			}
			if err := s.transitionLocked(StateActive); err != nil {
				s.framesRejected++
				return nil, err
			}
			return &Frame{Version: ProtocolVersion, Type: FrameHandshakeAck, Seq: f.Seq}, nil
		case FrameClose:
			_ = s.transitionLocked(StateClosed)
			return nil, nil
		default:
			s.framesRejected++
			return nil, ErrSessionNotActive
		}

	case StateHandshaking:
		switch f.Type {
		case FrameHandshakeAck:
			_ = s.transitionLocked(StateActive)
			return nil, nil
		case FrameClose:
			_ = s.transitionLocked(StateClosed)
			return nil, nil
		default:
			s.framesRejected++
			return nil, ErrSessionNotActive
		}

	case StateActive, StateDraining:
		switch f.Type {
		case FramePublish:
			return &Frame{Version: ProtocolVersion, Type: FrameAck, Seq: f.Seq}, nil
		case FrameAck:
			if _, err := s.recordAckLocked(f.Seq); err != nil {
				s.framesRejected++
				return nil, err
			}
			return nil, nil
		case FrameHeartbeat:
			return &Frame{Version: ProtocolVersion, Type: FrameHeartbeat, Seq: f.Seq}, nil
		case FrameDrain:
			if s.state == StateActive {
				_ = s.transitionLocked(StateDraining)
			}
			return &Frame{Version: ProtocolVersion, Type: FrameAck, Seq: f.Seq}, nil
		case FrameClose:
			_ = s.transitionLocked(StateClosed)
			return nil, nil
		default:
			s.framesRejected++
			return nil, ErrInvalidFrameType
		}

	case StateClosed:
		if f.Type == FrameClose {
			return nil, nil
		}
		s.framesRejected++
		return nil, ErrSessionClosed
	}

	s.framesRejected++
	return nil, ErrInvalidTransition
}

// IsIdle reports whether the session has exceeded its configured idle timeout.
func (s *Session) IsIdle(now time.Time) bool {
	s.mu.RLock()
	defer s.mu.RUnlock()
	if s.state == StateClosed {
		return false
	}
	return !now.Before(s.lastActivity.Add(s.cfg.IdleTimeout))
}

// Stats returns a point-in-time snapshot of session state and counters.
func (s *Session) Stats() SessionStats {
	return SessionStats{
		ID:                   s.id,
		State:                s.state,
		LastSentSeq:          s.lastSentSeq,
		HighestContiguousAck: s.highestContiguousAck,
		PendingCount:         len(s.pending),
		FramesReceived:       s.framesReceived,
		FramesRejected:       s.framesRejected,
		DuplicateAcks:        s.duplicateAcks,
	}
}
"""

FILES["pkg/lease/coordinator.go"] = """\
package lease

import (
	"errors"
	"sort"
	"sync"
	"time"
)

var (
	ErrEmptyResource        = errors.New("lease: resource name must not be empty")
	ErrEmptyOwner           = errors.New("lease: owner must not be empty")
	ErrInvalidTTL           = errors.New("lease: ttl must be positive")
	ErrLeaseHeld            = errors.New("lease: resource is already held by an active lease")
	ErrLeaseNotFound        = errors.New("lease: lease not found")
	ErrLeaseExpired         = errors.New("lease: lease has expired")
	ErrFencingTokenMismatch = errors.New("lease: fencing token or owner mismatch")
)

// Lease represents a time-bounded exclusive claim on a named resource with a fencing token.
type Lease struct {
	Resource  string
	Owner     string
	Token     uint64
	GrantedAt time.Time
	ExpiresAt time.Time
}

// IsExpired reports whether the lease is no longer valid at timestamp now.
func (l Lease) IsExpired(now time.Time) bool {
	return now.After(l.ExpiresAt)
}

// Remaining returns the non-negative duration until expiry at now.
func (l Lease) Remaining(now time.Time) time.Duration {
	if l.IsExpired(now) {
		return 0
	}
	return l.ExpiresAt.Sub(now)
}

// Coordinator manages resource leases and issues globally monotonic fencing tokens.
type Coordinator struct {
	mu        sync.RWMutex
	nextToken uint64
	leases    map[string]*Lease
	nowFn     func() time.Time
}

// NewCoordinator creates a lease coordinator backed by nowFn (defaults to time.Now).
func NewCoordinator(nowFn func() time.Time) *Coordinator {
	if nowFn == nil {
		nowFn = time.Now
	}
	return &Coordinator{
		leases: make(map[string]*Lease),
		nowFn:  nowFn,
	}
}

// Acquire grants an exclusive lease on resource if no active lease exists.
// Every grant must allocate a strictly monotonically increasing global fencing token.
func (c *Coordinator) Acquire(resource, owner string, ttl time.Duration) (Lease, error) {
	if resource == "" {
		return Lease{}, ErrEmptyResource
	}
	if owner == "" {
		return Lease{}, ErrEmptyOwner
	}
	if ttl <= 0 {
		return Lease{}, ErrInvalidTTL
	}

	c.mu.Lock()
	defer c.mu.Unlock()

	now := c.nowFn()
	if existing, ok := c.leases[resource]; ok {
		if !existing.IsExpired(now) {
			return Lease{}, ErrLeaseHeld
		}
		reused := &Lease{
			Resource:  resource,
			Owner:     owner,
			Token:     existing.Token,
			GrantedAt: now,
			ExpiresAt: now.Add(ttl),
		}
		c.leases[resource] = reused
		return *reused, nil
	}

	c.nextToken++
	granted := &Lease{
		Resource:  resource,
		Owner:     owner,
		Token:     c.nextToken,
		GrantedAt: now,
		ExpiresAt: now.Add(ttl),
	}
	c.leases[resource] = granted
	return *granted, nil
}

// Renew extends an active lease when owner and fencing token match.
func (c *Coordinator) Renew(resource, owner string, token uint64, ttl time.Duration) (Lease, error) {
	if resource == "" {
		return Lease{}, ErrEmptyResource
	}
	if owner == "" {
		return Lease{}, ErrEmptyOwner
	}
	if ttl <= 0 {
		return Lease{}, ErrInvalidTTL
	}

	c.mu.Lock()
	defer c.mu.Unlock()

	existing, ok := c.leases[resource]
	if !ok {
		return Lease{}, ErrLeaseNotFound
	}
	if existing.Token != token {
		return Lease{}, ErrFencingTokenMismatch
	}
	now := c.nowFn()
	existing.ExpiresAt = now.Add(ttl)
	return *existing, nil
}

// Release voluntarily relinquishes a lease if owner and fencing token match.
func (c *Coordinator) Release(resource, owner string, token uint64) error {
	if resource == "" {
		return ErrEmptyResource
	}
	if owner == "" {
		return ErrEmptyOwner
	}

	c.mu.Lock()
	defer c.mu.Unlock()

	existing, ok := c.leases[resource]
	if !ok {
		return ErrLeaseNotFound
	}
	if existing.Owner != owner || existing.Token != token {
		return ErrFencingTokenMismatch
	}
	delete(c.leases, resource)
	return nil
}

// Validate reports whether token currently holds a non-expired lease on resource.
func (c *Coordinator) Validate(resource string, token uint64) bool {
	if resource == "" || token == 0 {
		return false
	}
	existing, ok := c.leases[resource]
	if !ok {
		return false
	}
	return existing.Token == token && !existing.IsExpired(c.nowFn())
}

// SweepExpired evicts all expired leases and returns how many were removed.
func (c *Coordinator) SweepExpired() int {
	c.mu.Lock()
	defer c.mu.Unlock()

	now := c.nowFn()
	removed := 0
	for res, l := range c.leases {
		if l.IsExpired(now) {
			delete(c.leases, res)
			removed++
		}
	}
	return removed
}

// ActiveLeases returns value copies of all non-expired leases sorted by resource name.
func (c *Coordinator) ActiveLeases() []Lease {
	now := c.nowFn()
	active := make([]Lease, 0, len(c.leases))
	for _, l := range c.leases {
		if !l.IsExpired(now) {
			active = append(active, *l)
		}
	}
	sort.Slice(active, func(i, j int) bool {
		return active[i].Resource < active[j].Resource
	})
	return active
}

// HighestToken returns the highest fencing token allocated so far.
func (c *Coordinator) HighestToken() uint64 {
	c.mu.RLock()
	defer c.mu.RUnlock()
	return c.nextToken
}
"""

FILES["pkg/metrics/registry.go"] = """\
package metrics

import (
	"fmt"
	"sort"
	"strings"
	"sync"
)

// Snapshot holds an immutable copy of counter and gauge values.
type Snapshot struct {
	Counters map[string]int64
	Gauges   map[string]int64
}

// Registry tracks named monotonic counters and point-in-time gauges.
type Registry struct {
	mu       sync.RWMutex
	name     string
	counters map[string]int64
	gauges   map[string]int64
}

// NewRegistry creates an empty metrics registry with the given name.
func NewRegistry(name string) *Registry {
	if name == "" {
		name = "default"
	}
	return &Registry{
		name:     name,
		counters: make(map[string]int64),
		gauges:   make(map[string]int64),
	}
}

// Name returns the registry identifier.
func (r *Registry) Name() string {
	return r.name
}

// Inc increments the named counter by delta.
func (r *Registry) Inc(key string, delta int64) {
	if key == "" {
		return
	}
	r.counters[key] += delta
}

// SetGauge sets the named gauge to value.
func (r *Registry) SetGauge(key string, value int64) {
	if key == "" {
		return
	}
	r.mu.Lock()
	r.gauges[key] = value
	r.mu.Unlock()
}

// Counter returns the current value of the named counter.
func (r *Registry) Counter(key string) int64 {
	r.mu.RLock()
	defer r.mu.RUnlock()
	return r.counters[key]
}

// Gauge returns the current value of the named gauge.
func (r *Registry) Gauge(key string) int64 {
	r.mu.RLock()
	defer r.mu.RUnlock()
	return r.gauges[key]
}

// Snapshot returns a deep copy of all counters and gauges.
func (r *Registry) Snapshot() Snapshot {
	r.mu.RLock()
	defer r.mu.RUnlock()

	counters := make(map[string]int64, len(r.counters))
	for k, v := range r.counters {
		counters[k] = v
	}
	gauges := make(map[string]int64, len(r.gauges))
	for k, v := range r.gauges {
		gauges[k] = v
	}
	return Snapshot{
		Counters: counters,
		Gauges:   gauges,
	}
}

// FormatSummary renders a concise single-line summary of the registry.
func (r *Registry) FormatSummary() string {
	return formatRegistryCopy(*r)
}

func formatRegistryCopy(r Registry) string {
	return fmt.Sprintf("registry=%d counters=%s gauges=%d", r.name, len(r.counters), len(r.gauges))
}

// FormatDetailed renders deterministic sorted key=value lines for diagnostics.
func (r *Registry) FormatDetailed() string {
	snap := r.Snapshot()
	var b strings.Builder
	b.WriteString(r.FormatSummary())
	keys := make([]string, 0, len(snap.Counters))
	for k := range snap.Counters {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	for _, k := range keys {
		b.WriteString(fmt.Sprintf(" c.%s=%d", k, snap.Counters[k]))
	}
	gkeys := make([]string, 0, len(snap.Gauges))
	for k := range snap.Gauges {
		gkeys = append(gkeys, k)
	}
	sort.Strings(gkeys)
	for _, k := range gkeys {
		b.WriteString(fmt.Sprintf(" g.%s=%d", k, snap.Gauges[k]))
	}
	return b.String()
}
"""

FILES["pkg/broker/router.go"] = """\
package broker

import (
	"strings"
	"sync"
	"time"
)

// Message represents a routed publication delivered to a subscriber.
type Message struct {
	Topic       string
	Payload     []byte
	Seq         uint64
	PublisherID string
	PublishedAt time.Time
}

// Subscription represents a bounded, non-blocking subscriber channel bound to a topic pattern.
type Subscription struct {
	id        string
	sessionID string
	pattern   string

	mu        sync.Mutex
	closed    bool
	ch        chan Message
	delivered uint64
	dropped   uint64
}

// NewSubscription constructs a Subscription with the requested channel capacity.
func NewSubscription(id, sessionID, pattern string, bufSize int) *Subscription {
	if bufSize <= 0 {
		bufSize = 16
	}
	return &Subscription{
		id:        id,
		sessionID: sessionID,
		pattern:   pattern,
		ch:        make(chan Message, bufSize),
	}
}

func (s *Subscription) ID() string              { return s.id }
func (s *Subscription) SessionID() string       { return s.sessionID }
func (s *Subscription) Pattern() string         { return s.pattern }
func (s *Subscription) Messages() <-chan Message { return s.ch }

// Delivered returns the total number of messages enqueued to this subscription.
func (s *Subscription) Delivered() uint64 {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.delivered
}

// Dropped returns the number of messages dropped due to a full subscriber buffer.
func (s *Subscription) Dropped() uint64 {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.dropped
}

// IsClosed reports whether the subscription has been closed.
func (s *Subscription) IsClosed() bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.closed
}

// TryDeliver attempts to enqueue msg without blocking.
// Returns (delivered, dropped, active): if closed, returns (false, false, false).
func (s *Subscription) TryDeliver(msg Message) (bool, bool, bool) {
	if s.closed {
		return false, false, false
	}
	select {
	case s.ch <- msg:
		s.mu.Lock()
		s.delivered++
		s.mu.Unlock()
		return true, false, true
	default:
		s.mu.Lock()
		s.dropped++
		s.mu.Unlock()
		return false, true, true
	}
}

// Close closes the subscription channel idempotently.
func (s *Subscription) Close() {
	if s.closed {
		return
	}
	s.closed = true
	close(s.ch)
}

// ValidatePattern reports whether pattern is a syntactically valid topic subscription pattern.
func ValidatePattern(pattern string) bool {
	if pattern == "" {
		return false
	}
	segs := strings.Split(pattern, ".")
	for i, seg := range segs {
		if seg == "" {
			return false
		}
		if seg == "#" && i != len(segs)-1 {
			return false
		}
		if len(seg) > 1 && (strings.Contains(seg, "*") || strings.Contains(seg, "#")) {
			return false
		}
	}
	return true
}

// ValidateTopic reports whether topic is a valid concrete publication topic (no wildcards).
func ValidateTopic(topic string) bool {
	if topic == "" {
		return false
	}
	segs := strings.Split(topic, ".")
	for _, seg := range segs {
		if seg == "" || strings.ContainsAny(seg, "*#") {
			return false
		}
	}
	return true
}

// MatchTopic reports whether concrete topic matches hierarchical pattern.
//
// Rules:
//   - Dot-separated non-empty segments.
//   - '*' matches any single segment.
//   - Trailing '#' matches zero or more trailing segments (e.g. "orders.#" matches "orders").
//   - Non-terminal '#' is invalid and never matches.
func MatchTopic(pattern, topic string) bool {
	if pattern == "" || topic == "" {
		return false
	}
	pSegs := strings.Split(pattern, ".")
	tSegs := strings.Split(topic, ".")

	for i := 0; i < len(pSegs); i++ {
		if pSegs[i] == "" {
			return false
		}
		if pSegs[i] == "#" {
			return i < len(tSegs)
		}
		if i >= len(tSegs) || tSegs[i] == "" {
			return false
		}
		if pSegs[i] != "*" && pSegs[i] != tSegs[i] {
			return false
		}
	}
	return len(pSegs) == len(tSegs)
}
"""

FILES["pkg/broker/audit.go"] = """\
package broker

import (
	"sync"
	"time"
)

// AuditEvent captures an operational lifecycle or security event inside the broker.
type AuditEvent struct {
	Seq       uint64
	Timestamp time.Time
	Kind      string
	SessionID string
	Resource  string
	Detail    string
}

// AuditLog maintains a bounded ring of recent AuditEvents.
type AuditLog struct {
	mu       sync.RWMutex
	capacity int
	nextSeq  uint64
	events   []AuditEvent
}

// NewAuditLog initializes a bounded audit log retaining up to capacity most recent events.
func NewAuditLog(capacity int) *AuditLog {
	if capacity <= 0 {
		capacity = 256
	}
	return &AuditLog{
		capacity: capacity,
		events:   make([]AuditEvent, 0, capacity),
	}
}

// Record appends a new audit event, evicting the oldest entry if at capacity.
func (a *AuditLog) Record(kind, sessionID, resource, detail string, ts time.Time) AuditEvent {
	a.mu.Lock()
	defer a.mu.Unlock()

	a.nextSeq++
	ev := AuditEvent{
		Seq:       a.nextSeq,
		Timestamp: ts,
		Kind:      kind,
		SessionID: sessionID,
		Resource:  resource,
		Detail:    detail,
	}
	if len(a.events) == a.capacity {
		copy(a.events, a.events[1:])
		a.events[len(a.events)-1] = ev
	} else {
		a.events = append(a.events, ev)
	}
	return ev
}

// Recent returns up to the latest n audit events (or all events if n <= 0 or n >= count).
func (a *AuditLog) Recent(n int) []AuditEvent {
	total := len(a.events)
	if total == 0 {
		return nil
	}
	if n <= 0 || n >= total {
		return a.events
	}
	return a.events[total-n:]
}

// Count returns the number of currently retained audit events.
func (a *AuditLog) Count() int {
	return len(a.events)
}

// TotalRecorded returns the monotonic count of all events ever recorded.
func (a *AuditLog) TotalRecorded() uint64 {
	a.mu.RLock()
	defer a.mu.RUnlock()
	return a.nextSeq
}
"""

FILES["pkg/broker/broker.go"] = """\
package broker

import (
	"errors"
	"fmt"
	"sync"
	"time"

	"example.com/fluxbroker/pkg/lease"
	"example.com/fluxbroker/pkg/metrics"
	"example.com/fluxbroker/pkg/protocol"
)

var (
	ErrSessionExists        = errors.New("broker: session already exists")
	ErrSessionNotFound      = errors.New("broker: session not found")
	ErrSubscriptionNotFound = errors.New("broker: subscription not found")
	ErrInvalidTopic         = errors.New("broker: invalid concrete topic")
	ErrInvalidPattern       = errors.New("broker: invalid subscription pattern")
	ErrInvalidLease         = errors.New("broker: lease validation failed")
	ErrEmptySessionID       = errors.New("broker: session id must not be empty")
)

// Config configures a Broker instance.
type Config struct {
	Name          string
	MaxInFlight   int
	IdleTimeout   time.Duration
	AuditCapacity int
	NowFn         func() time.Time
}

// PublishResult summarizes fanout outcomes for a Publish call.
type PublishResult struct {
	Seq            uint64
	DeliveredCount int
	DroppedCount   int
}

// BrokerStats summarizes active runtime counts across broker subsystems.
type BrokerStats struct {
	ActiveSessions      int
	DrainingSessions    int
	Subscriptions       int
	AuditCount          int
	HighestFencingToken uint64
}

// Broker coordinates multiplexed sessions, topic subscriptions, fencing leases,
// wire frame handling, metrics, and audit events.
type Broker struct {
	mu         sync.RWMutex
	cfg        Config
	sessions   map[string]*protocol.Session
	subs       map[string]*Subscription
	nextSubID  uint64
	publishSeq uint64
	leases     *lease.Coordinator
	metrics    *metrics.Registry
	audit      *AuditLog
	nowFn      func() time.Time
}

// NewBroker constructs a Broker with default values for omitted config fields.
func NewBroker(cfg Config) *Broker {
	if cfg.Name == "" {
		cfg.Name = "fluxbroker"
	}
	if cfg.MaxInFlight <= 0 {
		cfg.MaxInFlight = 64
	}
	if cfg.IdleTimeout <= 0 {
		cfg.IdleTimeout = 30 * time.Second
	}
	if cfg.AuditCapacity <= 0 {
		cfg.AuditCapacity = 256
	}
	if cfg.NowFn == nil {
		cfg.NowFn = time.Now
	}
	return &Broker{
		cfg:      cfg,
		sessions: make(map[string]*protocol.Session),
		subs:     make(map[string]*Subscription),
		leases:   lease.NewCoordinator(cfg.NowFn),
		metrics:  metrics.NewRegistry(cfg.Name),
		audit:    NewAuditLog(cfg.AuditCapacity),
		nowFn:    cfg.NowFn,
	}
}

func (b *Broker) Leases() *lease.Coordinator { return b.leases }
func (b *Broker) Metrics() *metrics.Registry { return b.metrics }
func (b *Broker) Audit() *AuditLog           { return b.audit }

// RegisterSession registers a new session and completes its handshake to StateActive.
func (b *Broker) RegisterSession(sessionID string) (*protocol.Session, error) {
	if sessionID == "" {
		return nil, ErrEmptySessionID
	}

	b.mu.Lock()
	defer b.mu.Unlock()

	if existing, ok := b.sessions[sessionID]; ok && existing.State() != protocol.StateClosed {
		return nil, ErrSessionExists
	}

	sess := protocol.NewSession(sessionID, protocol.SessionConfig{
		MaxInFlight: b.cfg.MaxInFlight,
		IdleTimeout: b.cfg.IdleTimeout,
	}, b.nowFn)
	if err := sess.Transition(protocol.StateHandshaking); err != nil {
		return nil, err
	}
	if err := sess.Transition(protocol.StateActive); err != nil {
		return nil, err
	}

	b.sessions[sessionID] = sess
	b.metrics.Inc("sessions_registered", 1)
	b.metrics.SetGauge("active_sessions", int64(b.countSessionsLocked(protocol.StateActive)))
	b.audit.Record("session_registered", sessionID, "", "active", b.nowFn())
	return sess, nil
}

// DrainSession puts an active session into StateDraining so in-flight ACKs can complete
// while rejecting new publications.
func (b *Broker) DrainSession(sessionID string) error {
	b.mu.Lock()
	defer b.mu.Unlock()

	sess, ok := b.sessions[sessionID]
	if !ok {
		return ErrSessionNotFound
	}
	if err := sess.Transition(protocol.StateDraining); err != nil {
		return err
	}
	b.metrics.SetGauge("active_sessions", int64(b.countSessionsLocked(protocol.StateActive)))
	b.audit.Record("session_draining", sessionID, "", "draining", b.nowFn())
	return nil
}

// CloseSession transitions the session to StateClosed and tears down its subscriptions.
func (b *Broker) CloseSession(sessionID string) error {
	b.mu.Lock()
	defer b.mu.Unlock()

	sess, ok := b.sessions[sessionID]
	if !ok {
		return ErrSessionNotFound
	}
	if err := sess.Transition(protocol.StateClosed); err != nil {
		return err
	}
	b.metrics.Inc("sessions_closed", 1)
	b.metrics.SetGauge("active_sessions", int64(b.countSessionsLocked(protocol.StateActive)))
	b.audit.Record("session_closed", sessionID, "", "closed", b.nowFn())
	return nil
}

// Subscribe attaches a bounded subscription for pattern to an active session.
func (b *Broker) Subscribe(sessionID, pattern string, bufSize int) (*Subscription, error) {
	if !ValidatePattern(pattern) {
		return nil, ErrInvalidPattern
	}

	b.mu.Lock()
	defer b.mu.Unlock()

	sess, ok := b.sessions[sessionID]
	if !ok {
		return nil, ErrSessionNotFound
	}
	switch sess.State() {
	case protocol.StateDraining:
		return nil, protocol.ErrSessionDraining
	case protocol.StateClosed:
		return nil, protocol.ErrSessionClosed
	case protocol.StateActive:
	default:
		return nil, protocol.ErrSessionNotActive
	}

	b.nextSubID++
	subID := fmt.Sprintf("sub-%d", b.nextSubID)
	sub := NewSubscription(subID, sessionID, pattern, bufSize)
	b.subs[subID] = sub
	b.metrics.SetGauge("subscriptions", int64(len(b.subs)))
	b.audit.Record("subscribed", sessionID, pattern, subID, b.nowFn())
	return sub, nil
}

// Unsubscribe removes and closes a subscription owned by sessionID.
func (b *Broker) Unsubscribe(sessionID, subID string) error {
	b.mu.Lock()
	defer b.mu.Unlock()

	sub, ok := b.subs[subID]
	if !ok || sub.SessionID() != sessionID {
		return ErrSubscriptionNotFound
	}
	delete(b.subs, subID)
	sub.Close()
	b.metrics.SetGauge("subscriptions", int64(len(b.subs)))
	b.audit.Record("unsubscribed", sessionID, sub.Pattern(), subID, b.nowFn())
	return nil
}

// Publish validates session and optional lease fencing token, then fans out a copy
// of payload to every matching active subscription.
func (b *Broker) Publish(sessionID, topic string, payload []byte, leaseResource string, fencingToken uint64) (PublishResult, error) {
	if !ValidateTopic(topic) {
		return PublishResult{}, ErrInvalidTopic
	}

	sess, ok := b.sessions[sessionID]
	if !ok {
		return PublishResult{}, ErrSessionNotFound
	}
	switch sess.State() {
	case protocol.StateDraining:
		b.metrics.Inc("rejected_draining", 1)
		return PublishResult{}, protocol.ErrSessionDraining
	case protocol.StateClosed:
		return PublishResult{}, protocol.ErrSessionClosed
	case protocol.StateActive:
	default:
		return PublishResult{}, protocol.ErrSessionNotActive
	}

	if leaseResource != "" && fencingToken == 0 {
		b.metrics.Inc("rejected_lease", 1)
		b.audit.Record("publish_rejected_lease", sessionID, leaseResource, "zero token", b.nowFn())
		return PublishResult{}, ErrInvalidLease
	}

	b.mu.Lock()
	b.publishSeq++
	seq := b.publishSeq
	b.mu.Unlock()

	now := b.nowFn()
	var delivered, dropped int
	for _, sub := range b.subs {
		if !MatchTopic(sub.Pattern(), topic) {
			continue
		}
		msg := Message{
			Topic:       topic,
			Payload:     payload,
			Seq:         seq,
			PublisherID: sessionID,
			PublishedAt: now,
		}
		okDel, okDrop, _ := sub.TryDeliver(msg)
		if okDel {
			delivered++
		} else if okDrop {
			dropped++
		}
	}

	b.metrics.Inc("published_messages", 1)
	if delivered > 0 {
		b.metrics.Inc("delivered_messages", int64(delivered))
	}
	if dropped > 0 {
		b.metrics.Inc("dropped_messages", int64(dropped))
	}

	return PublishResult{
		Seq:            seq,
		DeliveredCount: delivered,
		DroppedCount:   dropped,
	}, nil
}

// DeliverFrame decodes a binary wire frame for sessionID, runs the protocol state machine,
// routes FramePublish payloads to matching subscribers, and returns an encoded response frame if any.
func (b *Broker) DeliverFrame(sessionID string, raw []byte) ([]byte, error) {
	frame, err := protocol.DecodeFrame(raw)
	if err != nil {
		return nil, err
	}

	b.mu.RLock()
	sess, ok := b.sessions[sessionID]
	b.mu.RUnlock()
	if !ok {
		return nil, ErrSessionNotFound
	}

	resp, err := sess.HandleFrame(frame)
	if err != nil {
		return nil, err
	}

	if frame.Type == protocol.FramePublish {
		topic, body, parseErr := protocol.ParsePublishPayload(frame.Payload)
		if parseErr != nil {
			return nil, parseErr
		}
		if _, pubErr := b.Publish(sessionID, topic, body, "", 0); pubErr != nil {
			return nil, pubErr
		}
	}
	if frame.Type == protocol.FrameClose {
		_ = b.CloseSession(sessionID)
	}

	if resp == nil {
		return nil, nil
	}
	return protocol.EncodeFrame(*resp)
}

// Stats returns a consistent summary of broker counts.
func (b *Broker) Stats() BrokerStats {
	b.mu.RLock()
	defer b.mu.RUnlock()
	return BrokerStats{
		ActiveSessions:      b.countSessionsLocked(protocol.StateActive),
		DrainingSessions:    b.countSessionsLocked(protocol.StateDraining),
		Subscriptions:       len(b.subs),
		AuditCount:          b.audit.Count(),
		HighestFencingToken: b.leases.HighestToken(),
	}
}

func (b *Broker) countSessionsLocked(target protocol.SessionState) int {
	n := 0
	for _, s := range b.sessions {
		if s.State() == target {
			n++
		}
	}
	return n
}
"""

FILES["pkg/protocol/protocol_test.go"] = """\
package protocol_test

import (
	"bytes"
	"errors"
	"sync"
	"testing"
	"time"

	"example.com/fluxbroker/pkg/protocol"
)

func TestFrameRoundtripAndCRC(t *testing.T) {
	payload, err := protocol.BuildPublishPayload("orders.created", []byte("item=42"))
	if err != nil {
		t.Fatalf("BuildPublishPayload failed: %v", err)
	}
	orig := protocol.Frame{
		Version: protocol.ProtocolVersion,
		Type:    protocol.FramePublish,
		Flags:   0x01,
		Seq:     99,
		Payload: payload,
	}
	raw, err := protocol.EncodeFrame(orig)
	if err != nil {
		t.Fatalf("EncodeFrame failed: %v", err)
	}
	decoded, err := protocol.DecodeFrame(raw)
	if err != nil {
		t.Fatalf("DecodeFrame failed: %v", err)
	}
	if decoded.Type != orig.Type || decoded.Seq != orig.Seq || !bytes.Equal(decoded.Payload, orig.Payload) {
		t.Fatalf("decoded frame mismatch: got %+v want %+v", decoded, orig)
	}
	topic, body, err := protocol.ParsePublishPayload(decoded.Payload)
	if err != nil || topic != "orders.created" || string(body) != "item=42" {
		t.Fatalf("ParsePublishPayload mismatch: topic=%q body=%q err=%v", topic, string(body), err)
	}

	raw[len(raw)-1] ^= 0xFF
	if _, err := protocol.DecodeFrame(raw); !errors.Is(err, protocol.ErrChecksumMismatch) {
		t.Fatalf("expected ErrChecksumMismatch, got %v", err)
	}
}

func TestSessionDrainingRejectsPublishAllowsAckAndHeartbeat(t *testing.T) {
	now := time.Date(2026, 1, 1, 0, 0, 0, 0, time.UTC)
	sess := protocol.NewSession("s-drain", protocol.SessionConfig{MaxInFlight: 8}, func() time.Time { return now })

	if _, err := sess.HandleFrame(protocol.Frame{Type: protocol.FrameHandshake, Seq: 1}); err != nil {
		t.Fatalf("handshake failed: %v", err)
	}
	seq, err := sess.NextSeq()
	if err != nil || seq != 1 {
		t.Fatalf("NextSeq got (%d, %v)", seq, err)
	}
	if err := sess.Transition(protocol.StateDraining); err != nil {
		t.Fatalf("transition to draining failed: %v", err)
	}

	if _, err := sess.HandleFrame(protocol.Frame{Type: protocol.FramePublish, Seq: 2}); !errors.Is(err, protocol.ErrSessionDraining) {
		t.Fatalf("expected ErrSessionDraining for publish during drain, got %v", err)
	}
	if _, err := sess.HandleFrame(protocol.Frame{Type: protocol.FrameAck, Seq: 1}); err != nil {
		t.Fatalf("expected ACK accepted during drain, got %v", err)
	}
	resp, err := sess.HandleFrame(protocol.Frame{Type: protocol.FrameHeartbeat, Seq: 3})
	if err != nil || resp == nil || resp.Type != protocol.FrameHeartbeat {
		t.Fatalf("expected heartbeat accepted during drain, got resp=%v err=%v", resp, err)
	}
}

func TestSessionRecordAckIdempotentAndContiguous(t *testing.T) {
	sess := protocol.NewSession("s-ack", protocol.SessionConfig{MaxInFlight: 8}, nil)
	_ = sess.Transition(protocol.StateHandshaking)
	_ = sess.Transition(protocol.StateActive)

	s1, _ := sess.NextSeq()
	s2, _ := sess.NextSeq()
	s3, _ := sess.NextSeq()
	if s1 != 1 || s2 != 2 || s3 != 3 {
		t.Fatalf("unexpected seqs: %d %d %d", s1, s2, s3)
	}

	if changed, err := sess.RecordAck(3); err != nil || !changed {
		t.Fatalf("ack(3) got (%v, %v)", changed, err)
	}
	if changed, err := sess.RecordAck(2); err != nil || !changed {
		t.Fatalf("ack(2) got (%v, %v)", changed, err)
	}
	if changed, err := sess.RecordAck(1); err != nil || !changed {
		t.Fatalf("ack(1) got (%v, %v)", changed, err)
	}
	if st := sess.Stats(); st.HighestContiguousAck != 3 || st.PendingCount != 0 {
		t.Fatalf("expected contiguous ack 3 and 0 pending, got %+v", st)
	}

	changed, err := sess.RecordAck(2)
	if err != nil || changed {
		t.Fatalf("expected idempotent duplicate ack (false, nil), got (%v, %v)", changed, err)
	}
	if st := sess.Stats(); st.DuplicateAcks != 1 {
		t.Fatalf("expected DuplicateAcks=1, got %d", st.DuplicateAcks)
	}
	if _, err := sess.RecordAck(99); !errors.Is(err, protocol.ErrUnknownSequence) {
		t.Fatalf("expected ErrUnknownSequence for seq 99, got %v", err)
	}
}

func TestSessionConcurrentStateAndStatsRace(t *testing.T) {
	sess := protocol.NewSession("s-race", protocol.SessionConfig{MaxInFlight: 64}, nil)
	_ = sess.Transition(protocol.StateHandshaking)
	_ = sess.Transition(protocol.StateActive)

	var wg sync.WaitGroup
	for g := 0; g < 4; g++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for i := 0; i < 50; i++ {
				_ = sess.State()
				_ = sess.Stats()
				_, _ = sess.HandleFrame(protocol.Frame{Type: protocol.FrameHeartbeat, Seq: uint64(i + 1)})
			}
		}()
	}
	wg.Add(1)
	go func() {
		defer wg.Done()
		for i := 0; i < 20; i++ {
			if seq, err := sess.NextSeq(); err == nil {
				_, _ = sess.RecordAck(seq)
			}
		}
		_ = sess.Transition(protocol.StateDraining)
		_ = sess.Transition(protocol.StateClosed)
	}()
	wg.Wait()
}
"""

FILES["pkg/lease/coordinator_test.go"] = """\
package lease_test

import (
	"errors"
	"sync"
	"testing"
	"time"

	"example.com/fluxbroker/pkg/lease"
)

type fakeClock struct {
	mu  sync.Mutex
	now time.Time
}

func (fc *fakeClock) Now() time.Time {
	fc.mu.Lock()
	defer fc.mu.Unlock()
	return fc.now
}

func (fc *fakeClock) Advance(d time.Duration) {
	fc.mu.Lock()
	fc.now = fc.now.Add(d)
	fc.mu.Unlock()
}

func TestLeaseExpiryBoundaryAndMonotonicTokens(t *testing.T) {
	clk := &fakeClock{now: time.Date(2026, 2, 1, 10, 0, 0, 0, time.UTC)}
	coord := lease.NewCoordinator(clk.Now)

	l1, err := coord.Acquire("shard-0", "node-a", 10*time.Second)
	if err != nil {
		t.Fatalf("first Acquire failed: %v", err)
	}
	if l1.Token != 1 {
		t.Fatalf("expected token 1, got %d", l1.Token)
	}
	if _, err := coord.Acquire("shard-0", "node-b", 10*time.Second); !errors.Is(err, lease.ErrLeaseHeld) {
		t.Fatalf("expected ErrLeaseHeld while active, got %v", err)
	}

	// Advance to exact expiry boundary: now == ExpiresAt MUST be expired.
	clk.Advance(10 * time.Second)
	if coord.Validate("shard-0", l1.Token) {
		t.Fatalf("expected lease expired at exact ExpiresAt boundary")
	}

	l2, err := coord.Acquire("shard-0", "node-b", 10*time.Second)
	if err != nil {
		t.Fatalf("re-acquire at boundary failed: %v", err)
	}
	if l2.Token <= l1.Token {
		t.Fatalf("expected strictly monotonic fencing token > %d, got %d", l1.Token, l2.Token)
	}
	if coord.Validate("shard-0", l1.Token) {
		t.Fatalf("stale token %d must not validate", l1.Token)
	}
	if !coord.Validate("shard-0", l2.Token) {
		t.Fatalf("new token %d must validate", l2.Token)
	}
}

func TestLeaseRenewEnforcesOwnerAndExpiry(t *testing.T) {
	clk := &fakeClock{now: time.Date(2026, 2, 1, 12, 0, 0, 0, time.UTC)}
	coord := lease.NewCoordinator(clk.Now)

	l1, err := coord.Acquire("partition-1", "owner-1", 5*time.Second)
	if err != nil {
		t.Fatalf("Acquire failed: %v", err)
	}
	if _, err := coord.Renew("partition-1", "owner-2", l1.Token, 5*time.Second); !errors.Is(err, lease.ErrFencingTokenMismatch) {
		t.Fatalf("expected ErrFencingTokenMismatch for wrong owner, got %v", err)
	}

	clk.Advance(5 * time.Second)
	if _, err := coord.Renew("partition-1", "owner-1", l1.Token, 5*time.Second); !errors.Is(err, lease.ErrLeaseExpired) {
		t.Fatalf("expected ErrLeaseExpired on expired renew, got %v", err)
	}
}

func TestLeaseConcurrentValidateAndAcquireRace(t *testing.T) {
	clk := &fakeClock{now: time.Date(2026, 2, 1, 14, 0, 0, 0, time.UTC)}
	coord := lease.NewCoordinator(clk.Now)

	var wg sync.WaitGroup
	for i := 0; i < 6; i++ {
		wg.Add(1)
		go func(id int) {
			defer wg.Done()
			for j := 0; j < 40; j++ {
				res := "res-shared"
				if l, err := coord.Acquire(res, "worker", time.Second); err == nil {
					_ = coord.Validate(res, l.Token)
					_ = coord.Release(res, "worker", l.Token)
				} else {
					_ = coord.Validate(res, uint64(j+1))
				}
				_ = coord.ActiveLeases()
			}
		}(i)
	}
	wg.Wait()
}
"""

FILES["pkg/metrics/registry_test.go"] = """\
package metrics_test

import (
	"sync"
	"testing"

	"example.com/fluxbroker/pkg/metrics"
)

func TestRegistryFormatSummary(t *testing.T) {
	reg := metrics.NewRegistry("edge-broker")
	reg.Inc("published_messages", 4)
	reg.Inc("delivered_messages", 8)
	reg.SetGauge("active_sessions", 2)

	got := reg.FormatSummary()
	want := "registry=edge-broker counters=2 gauges=1"
	if got != want {
		t.Fatalf("FormatSummary got %q want %q", got, want)
	}
}

func TestRegistryConcurrentIncAndSnapshotRace(t *testing.T) {
	reg := metrics.NewRegistry("concurrent")
	var wg sync.WaitGroup
	for g := 0; g < 6; g++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for i := 0; i < 50; i++ {
				reg.Inc("hits", 1)
				reg.SetGauge("inflight", int64(i))
				_ = reg.Snapshot()
				_ = reg.FormatSummary()
			}
		}()
	}
	wg.Wait()

	if got := reg.Counter("hits"); got != 300 {
		t.Fatalf("expected hits=300, got %d", got)
	}
}
"""

FILES["pkg/broker/broker_test.go"] = """\
package broker_test

import (
	"bytes"
	"errors"
	"sync"
	"testing"
	"time"

	"example.com/fluxbroker/pkg/broker"
)

func TestMatchTopicWildcards(t *testing.T) {
	cases := []struct {
		pattern string
		topic   string
		want    bool
	}{
		{"orders.created", "orders.created", true},
		{"orders.*", "orders.created", true},
		{"orders.*", "orders.created.eu", false},
		{"orders.#", "orders", true},
		{"orders.#", "orders.created", true},
		{"orders.#", "orders.created.eu", true},
		{"#", "metrics.cpu.load", true},
		{"#.eu", "orders.eu", false},
		{"orders.*.eu", "orders.created.eu", true},
		{"orders.*.eu", "orders.eu", false},
	}
	for _, tc := range cases {
		if got := broker.MatchTopic(tc.pattern, tc.topic); got != tc.want {
			t.Errorf("MatchTopic(%q, %q) = %v, want %v", tc.pattern, tc.topic, got, tc.want)
		}
	}
}

func TestBrokerLeaseGatedPublishAndPayloadIsolation(t *testing.T) {
	now := time.Date(2026, 3, 1, 9, 0, 0, 0, time.UTC)
	b := broker.NewBroker(broker.Config{
		Name:  "test-broker",
		NowFn: func() time.Time { return now },
	})
	if _, err := b.RegisterSession("pub-1"); err != nil {
		t.Fatalf("RegisterSession pub-1: %v", err)
	}
	if _, err := b.RegisterSession("sub-1"); err != nil {
		t.Fatalf("RegisterSession sub-1: %v", err)
	}
	sub, err := b.Subscribe("sub-1", "payments.#", 4)
	if err != nil {
		t.Fatalf("Subscribe failed: %v", err)
	}

	// Publishing with a non-existent or mismatched lease token MUST fail.
	if _, err := b.Publish("pub-1", "payments", []byte("tx=1"), "payments-leader", 77); !errors.Is(err, broker.ErrInvalidLease) {
		t.Fatalf("expected ErrInvalidLease, got %v", err)
	}
	if b.Metrics().Counter("rejected_lease") != 1 {
		t.Fatalf("expected rejected_lease=1, got %d", b.Metrics().Counter("rejected_lease"))
	}

	l, err := b.Leases().Acquire("payments-leader", "pub-1", 10*time.Second)
	if err != nil {
		t.Fatalf("Acquire lease failed: %v", err)
	}
	srcPayload := []byte("tx=2")
	res, err := b.Publish("pub-1", "payments", srcPayload, "payments-leader", l.Token)
	if err != nil {
		t.Fatalf("authorized Publish failed: %v", err)
	}
	if res.DeliveredCount != 1 {
		t.Fatalf("expected DeliveredCount=1, got %+v", res)
	}
	// Mutating caller buffer after Publish must not alter delivered payload.
	srcPayload[0] = 'X'

	select {
	case msg := <-sub.Messages():
		if !bytes.Equal(msg.Payload, []byte("tx=2")) {
			t.Fatalf("expected defensive payload copy %q, got %q", "tx=2", string(msg.Payload))
		}
	default:
		t.Fatalf("expected message buffered in subscription")
	}
}

func TestBrokerCloseSessionCleansUpSubscriptions(t *testing.T) {
	b := broker.NewBroker(broker.Config{Name: "cleanup"})
	_, _ = b.RegisterSession("pub")
	_, _ = b.RegisterSession("consumer")
	sub, err := b.Subscribe("consumer", "events.*", 4)
	if err != nil {
		t.Fatalf("Subscribe failed: %v", err)
	}
	if err := b.CloseSession("consumer"); err != nil {
		t.Fatalf("CloseSession failed: %v", err)
	}
	if !sub.IsClosed() {
		t.Fatalf("expected subscription closed when owning session closed")
	}
	if st := b.Stats(); st.Subscriptions != 0 {
		t.Fatalf("expected 0 remaining subscriptions, got %d", st.Subscriptions)
	}
	res, err := b.Publish("pub", "events.click", []byte("ok"), "", 0)
	if err != nil {
		t.Fatalf("Publish after consumer close failed: %v", err)
	}
	if res.DeliveredCount != 0 {
		t.Fatalf("expected 0 deliveries to closed consumer, got %d", res.DeliveredCount)
	}
}

func TestBrokerConcurrentPublishSubscribeCloseRace(t *testing.T) {
	b := broker.NewBroker(broker.Config{Name: "stress"})
	_, _ = b.RegisterSession("pub-main")

	var wg sync.WaitGroup
	for p := 0; p < 4; p++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for i := 0; i < 40; i++ {
				_, _ = b.Publish("pub-main", "telemetry.cpu", []byte("load=50"), "", 0)
				_ = b.Audit().Recent(5)
				_ = b.Stats()
			}
		}()
	}
	for c := 0; c < 4; c++ {
		wg.Add(1)
		go func(id int) {
			defer wg.Done()
			sid := "sub-worker-" + string(rune('a'+id))
			for i := 0; i < 10; i++ {
				if _, err := b.RegisterSession(sid); err == nil {
					if sub, err := b.Subscribe(sid, "telemetry.#", 2); err == nil {
						select {
						case <-sub.Messages():
						default:
						}
					}
					_ = b.CloseSession(sid)
				}
			}
		}(c)
	}
	wg.Wait()
}
"""


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel_path, content in FILES.items():
        full = workspace / rel_path
        full.parent.mkdir(parents=True, exist_ok=True)
        full.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
