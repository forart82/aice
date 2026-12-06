#!/usr/bin/env python3
"""Materialize the self-contained Go 1.22 veloxrpc module inside argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

GO_MOD = r"""module example.com/veloxrpc

go 1.22
"""

TYPES_GO = r"""package veloxrpc

import (
	"errors"
	"strconv"
	"strings"
)

const (
	MagicByte0          byte  = 0x56 // 'V'
	MagicByte1          byte  = 0x58 // 'X'
	ProtocolVersion     uint8 = 1
	FrameHeaderSize           = 16
	ChecksumTrailerSize       = 4
)

// FrameType identifies the semantic role of a wire frame.
type FrameType uint8

const (
	FrameRequest  FrameType = 1
	FrameResponse FrameType = 2
	FrameControl  FrameType = 3
	FramePing     FrameType = 4
	FrameTrailer  FrameType = 5
)

// FrameFlags encodes per-frame wire capabilities.
type FrameFlags uint8

const (
	FlagChunked     FrameFlags = 1 << 0
	FlagEndStream   FrameFlags = 1 << 1
	FlagHasChecksum FrameFlags = 1 << 2
	FlagPriority    FrameFlags = 1 << 3
	FlagCompressed  FrameFlags = 1 << 4
)

func (f FrameFlags) Has(mask FrameFlags) bool { return (f & mask) == mask }

// FrameHeader represents the fixed 16-byte wire envelope header.
type FrameHeader struct {
	Version    uint8
	Type       FrameType
	Flags      FrameFlags
	Priority   uint8
	StreamID   uint32
	Seq        uint16
	PayloadLen uint32
}

type HeaderField struct {
	Name, Value string
	Sensitive   bool
}

type Frame struct {
	Header  FrameHeader
	Headers []HeaderField
	Payload []byte
}

type CodecConfig struct {
	MaxFramePayload, MaxHeaderCount, MaxHeaderBytes, MaxStreamBytes int
	InitialWindow                                                   int32
}

func DefaultCodecConfig() CodecConfig {
	return CodecConfig{1 << 20, 128, 32 << 10, 4 << 20, 65536}
}

// Wire protocol sentinel errors.
var (
	ErrInvalidMagic        = errors.New("veloxrpc: invalid frame magic")
	ErrUnsupportedVersion  = errors.New("veloxrpc: unsupported protocol version")
	ErrUnknownFrameType    = errors.New("veloxrpc: unknown frame type")
	ErrFrameTooLarge       = errors.New("veloxrpc: frame payload exceeds limit")
	ErrTruncatedFrame      = errors.New("veloxrpc: truncated wire frame")
	ErrInvalidStaticIndex  = errors.New("veloxrpc: invalid static header table index")
	ErrInvalidHeaderName   = errors.New("veloxrpc: invalid header name")
	ErrTooManyHeaders      = errors.New("veloxrpc: header count exceeds limit")
	ErrHeaderBlockTooLarge = errors.New("veloxrpc: header block exceeds byte limit")
	ErrInvalidVarint       = errors.New("veloxrpc: malformed or overflowing varint")
	ErrChecksumMismatch    = errors.New("veloxrpc: payload CRC32 checksum mismatch")
	ErrOutOfOrderSeq       = errors.New("veloxrpc: out-of-order stream sequence number")
	ErrStreamTooLarge      = errors.New("veloxrpc: reassembled stream exceeds limit")
	ErrWindowExhausted     = errors.New("veloxrpc: flow-control window exhausted")
	ErrInvalidControlFrame = errors.New("veloxrpc: malformed control frame")
)

// ValueKind tags dynamically typed policy expression values.
type ValueKind uint8

const (
	KindNull ValueKind = iota
	KindBool
	KindInt
	KindString
	KindList
)

var valueKindNames = [...]string{"null", "bool", "int", "string", "list"}

func (k ValueKind) String() string {
	if int(k) < len(valueKindNames) {
		return valueKindNames[k]
	}
	return "unknown"
}

// Value is a runtime value produced by policy expression evaluation.
type Value struct {
	Kind    ValueKind
	BoolVal bool
	IntVal  int64
	StrVal  string
	ListVal []Value
}

func NullValue() Value              { return Value{Kind: KindNull} }
func BoolValue(b bool) Value        { return Value{Kind: KindBool, BoolVal: b} }
func IntValue(n int64) Value        { return Value{Kind: KindInt, IntVal: n} }
func StringValue(s string) Value    { return Value{Kind: KindString, StrVal: s} }
func ListValue(items []Value) Value { return Value{Kind: KindList, ListVal: items} }

func (v Value) String() string {
	switch v.Kind {
	case KindNull:
		return "null"
	case KindBool:
		return strconv.FormatBool(v.BoolVal)
	case KindInt:
		return strconv.FormatInt(v.IntVal, 10)
	case KindString:
		return strconv.Quote(v.StrVal)
	case KindList:
		parts := make([]string, len(v.ListVal))
		for i, item := range v.ListVal {
			parts[i] = item.String()
		}
		return "[" + strings.Join(parts, ", ") + "]"
	default:
		return "<invalid>"
	}
}

func (v Value) Equal(other Value) bool {
	if v.Kind != other.Kind {
		return false
	}
	switch v.Kind {
	case KindNull:
		return true
	case KindBool:
		return v.BoolVal == other.BoolVal
	case KindInt:
		return v.IntVal == other.IntVal
	case KindString:
		return v.StrVal == other.StrVal
	case KindList:
		if len(v.ListVal) != len(other.ListVal) {
			return false
		}
		for i := range v.ListVal {
			if !v.ListVal[i].Equal(other.ListVal[i]) {
				return false
			}
		}
		return true
	default:
		return false
	}
}

type RequestContext struct {
	Method, Path, SourceIP, Tenant string
	Size, LatencyMs                int64
	Headers                        map[string]string
	Tags                           []string
}

type DecisionAction string

const (
	ActionAllow     DecisionAction = "ALLOW"
	ActionDeny      DecisionAction = "DENY"
	ActionRateLimit DecisionAction = "RATE_LIMIT"
	ActionRoute     DecisionAction = "ROUTE"
)

type Rule struct {
	ID, Expression, Target string
	Priority, QuotaPerMin  int
	Action                 DecisionAction
	Enabled                bool
}

type TraceEntry struct {
	RuleID, Error string
	Priority      int
	Matched       bool
}

type EvalDecision struct {
	Action                DecisionAction
	MatchedRuleID, Target string
	QuotaPerMin           int
	Trace                 []TraceEntry
}

// Policy evaluator sentinel errors.
var (
	ErrSyntax            = errors.New("veloxrpc: expression syntax error")
	ErrTypeMismatch      = errors.New("veloxrpc: expression type mismatch")
	ErrDivisionByZero    = errors.New("veloxrpc: division or modulo by zero")
	ErrUnknownIdentifier = errors.New("veloxrpc: unknown identifier")
	ErrUnknownFunction   = errors.New("veloxrpc: unknown function")
	ErrInvalidArgCount   = errors.New("veloxrpc: invalid function argument count")
	ErrInvalidCIDR       = errors.New("veloxrpc: invalid IP or CIDR prefix")
	ErrInvalidSemver     = errors.New("veloxrpc: invalid semantic version string")
	ErrDepthExceeded     = errors.New("veloxrpc: expression nesting depth exceeded")
)
"""

CODEC_GO = r"""package veloxrpc

import (
	"bytes"
	"encoding/binary"
	"fmt"
	"hash/crc32"
	"io"
	"sort"
	"strings"
	"sync"
)

// staticHeaderNames is the 1-indexed static header compression dictionary.
// Index 0 is reserved to denote literal header names on the wire.
var staticHeaderNames = [...]string{
	"", ":method", ":path", ":authority", ":scheme", "content-type",
	"authorization", "x-api-key", "x-tenant-id", "x-request-id", "x-trace-id",
	"x-forwarded-for", "x-api-version", "x-retry-after", "user-agent", "accept",
	"cache-control", "cookie", "set-cookie", "x-signature", "x-region",
}

var staticHeaderIndex map[string]int

func init() {
	staticHeaderIndex = make(map[string]int, len(staticHeaderNames)-1)
	for i := 1; i < len(staticHeaderNames); i++ {
		staticHeaderIndex[staticHeaderNames[i]] = i
	}
}

// CodecStats records thread-safe telemetry counters for a Codec instance.
type CodecStats struct {
	FramesEncoded    uint64
	FramesDecoded    uint64
	BytesEncoded     uint64
	BytesDecoded     uint64
	ChecksumFailures uint64
}

// Codec encodes and decodes veloxrpc frames and header blocks.
type Codec struct {
	cfg   CodecConfig
	mu    sync.Mutex
	stats CodecStats
}

func positiveOr(v, fallback int) int {
	if v > 0 {
		return v
	}
	return fallback
}

// NewCodec builds a Codec, applying DefaultCodecConfig values for non-positive fields.
func NewCodec(cfg CodecConfig) *Codec {
	def := DefaultCodecConfig()
	cfg.MaxFramePayload = positiveOr(cfg.MaxFramePayload, def.MaxFramePayload)
	cfg.MaxHeaderCount = positiveOr(cfg.MaxHeaderCount, def.MaxHeaderCount)
	cfg.MaxHeaderBytes = positiveOr(cfg.MaxHeaderBytes, def.MaxHeaderBytes)
	cfg.MaxStreamBytes = positiveOr(cfg.MaxStreamBytes, def.MaxStreamBytes)
	if cfg.InitialWindow <= 0 {
		cfg.InitialWindow = def.InitialWindow
	}
	return &Codec{cfg: cfg}
}

func (c *Codec) Config() CodecConfig { return c.cfg }

func (c *Codec) Stats() CodecStats {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.stats
}

func (c *Codec) recordEncode(n int) {
	c.mu.Lock()
	c.stats.FramesEncoded++
	c.stats.BytesEncoded += uint64(n)
	c.mu.Unlock()
}

func (c *Codec) recordDecode(n int) {
	c.mu.Lock()
	c.stats.FramesDecoded++
	c.stats.BytesDecoded += uint64(n)
	c.mu.Unlock()
}

func (c *Codec) recordChecksumFailure() {
	c.mu.Lock()
	c.stats.ChecksumFailures++
	c.mu.Unlock()
}

// Wire Encoding Primitives (Varint, ZigZag, WireWriter, WireReader)

func EncodeZigZag(v int64) uint64 { return uint64((v << 1) ^ (v >> 63)) }
func DecodeZigZag(u uint64) int64 { return int64(u>>1) ^ -int64(u&1) }

// WireWriter accumulates binary wire primitives into an internal buffer.
type WireWriter struct {
	buf bytes.Buffer
}

func NewWireWriter(capHint int) *WireWriter {
	w := &WireWriter{}
	if capHint > 0 {
		w.buf.Grow(capHint)
	}
	return w
}

func (w *WireWriter) Bytes() []byte          { return w.buf.Bytes() }
func (w *WireWriter) Len() int               { return w.buf.Len() }
func (w *WireWriter) WriteByte(b byte) error { return w.buf.WriteByte(b) }
func (w *WireWriter) WriteRaw(p []byte)      { _, _ = w.buf.Write(p) }

func (w *WireWriter) WriteUvarint(v uint64) {
	var tmp [binary.MaxVarintLen64]byte
	n := binary.PutUvarint(tmp[:], v)
	_, _ = w.buf.Write(tmp[:n])
}

func (w *WireWriter) WriteSvarint(v int64) { w.WriteUvarint(EncodeZigZag(v)) }

func (w *WireWriter) WriteString(s string) {
	w.WriteUvarint(uint64(len(s)))
	_, _ = w.buf.WriteString(s)
}

// WireReader reads bounds-checked wire primitives from an immutable byte slice.
type WireReader struct {
	data []byte
	pos  int
}

func NewWireReader(data []byte) *WireReader { return &WireReader{data: data} }
func (r *WireReader) Offset() int           { return r.pos }
func (r *WireReader) Remaining() int        { return len(r.data) - r.pos }

func (r *WireReader) ReadByte() (byte, error) {
	if r.pos >= len(r.data) {
		return 0, ErrTruncatedFrame
	}
	b := r.data[r.pos]
	r.pos++
	return b, nil
}

func (r *WireReader) ReadUvarint() (uint64, error) {
	var x uint64
	var shift uint
	for i := 0; i < binary.MaxVarintLen64; i++ {
		if r.pos >= len(r.data) {
			return 0, ErrTruncatedFrame
		}
		b := r.data[r.pos]
		r.pos++
		if b < 0x80 {
			if i == binary.MaxVarintLen64-1 && b > 1 {
				return 0, ErrInvalidVarint
			}
			return x | uint64(b)<<shift, nil
		}
		x |= uint64(b&0x7F) << shift
		shift += 7
	}
	return 0, ErrInvalidVarint
}

func (r *WireReader) ReadSvarint() (int64, error) {
	u, err := r.ReadUvarint()
	if err != nil {
		return 0, err
	}
	return DecodeZigZag(u), nil
}

func (r *WireReader) ReadSlice(n int) ([]byte, error) {
	if n < 0 || r.Remaining() < n {
		return nil, ErrTruncatedFrame
	}
	out := make([]byte, n)
	copy(out, r.data[r.pos:r.pos+n])
	r.pos += n
	return out, nil
}

func (r *WireReader) ReadBytes(maxLen int) ([]byte, error) {
	n, err := r.ReadUvarint()
	if err != nil {
		return nil, err
	}
	if maxLen > 0 && n > uint64(maxLen) {
		return nil, ErrFrameTooLarge
	}
	if n > uint64(r.Remaining()) {
		return nil, ErrTruncatedFrame
	}
	return r.ReadSlice(int(n))
}

func (r *WireReader) ReadString(maxLen int) (string, error) {
	raw, err := r.ReadBytes(maxLen)
	if err != nil {
		return "", err
	}
	return string(raw), nil
}

// ---------------------------------------------------------------------------
// Header Name Validation & Header Block Codec
// ---------------------------------------------------------------------------

const (
	headerPrefixIndexedMask   byte = 0x80
	headerPrefixSensitiveMask byte = 0x40
	headerPrefixIndexBits     byte = 0x3F
)

// CanonicalHeaderName lowercases and trims surrounding whitespace from a header name.
func CanonicalHeaderName(name string) string {
	return strings.ToLower(strings.TrimSpace(name))
}

// ValidateHeaderName verifies a canonicalized RPC header name contains valid token bytes.
func ValidateHeaderName(name string) error {
	if name == "" {
		return fmt.Errorf("%w: empty name", ErrInvalidHeaderName)
	}
	for i := 0; i < len(name); i++ {
		ch := name[i]
		if i == 0 && ch == ':' {
			if len(name) == 1 {
				return fmt.Errorf("%w: bare colon", ErrInvalidHeaderName)
			}
			continue
		}
		isLower := ch >= 'a' && ch <= 'z'
		isDigit := ch >= '0' && ch <= '9'
		isPunct := ch == '-' || ch == '_' || ch == '.'
		if !isLower && !isDigit && !isPunct {
			return fmt.Errorf("%w: illegal character %q in %q", ErrInvalidHeaderName, ch, name)
		}
	}
	return nil
}

// EncodeHeaderBlock serializes HeaderFields using static-table compression and bit flags.
//
// Prefix byte layout:
//   - bit 7 (0x80): 1 = indexed name from staticHeaderNames, 0 = literal name follows
//   - bit 6 (0x40): 1 = Sensitive header (redacted in audit logs), 0 = normal
//   - bits 0..5 (0x3F): 1-based static table index when bit 7 is set; 0 otherwise
func (c *Codec) EncodeHeaderBlock(headers []HeaderField) ([]byte, error) {
	if len(headers) > c.cfg.MaxHeaderCount {
		return nil, fmt.Errorf("%w: got %d max %d", ErrTooManyHeaders, len(headers), c.cfg.MaxHeaderCount)
	}
	w := NewWireWriter(len(headers) * 24)
	w.WriteUvarint(uint64(len(headers)))

	totalLogicalBytes := 0
	for _, h := range headers {
		canon := CanonicalHeaderName(h.Name)
		if err := ValidateHeaderName(canon); err != nil {
			return nil, err
		}
		totalLogicalBytes += len(canon) + len(h.Value)
		if totalLogicalBytes > c.cfg.MaxHeaderBytes {
			return nil, fmt.Errorf("%w: %d > %d", ErrHeaderBlockTooLarge, totalLogicalBytes, c.cfg.MaxHeaderBytes)
		}

		idx, isStatic := staticHeaderIndex[canon]
		var prefix byte
		if isStatic && idx <= int(headerPrefixIndexBits) {
			prefix = headerPrefixIndexedMask | byte(idx)
		}
		if h.Sensitive {
			prefix |= headerPrefixSensitiveMask
		}

		_ = w.WriteByte(prefix)
		if !isStatic || idx > int(headerPrefixIndexBits) {
			w.WriteString(canon)
		}
		w.WriteString(h.Value)
	}
	return w.Bytes(), nil
}

// DecodeHeaderBlock parses a binary header block produced by EncodeHeaderBlock.
func (c *Codec) DecodeHeaderBlock(raw []byte) ([]HeaderField, error) {
	if len(raw) == 0 {
		return nil, nil
	}
	r := NewWireReader(raw)
	count, err := r.ReadUvarint()
	if err != nil {
		return nil, err
	}
	if count > uint64(c.cfg.MaxHeaderCount) {
		return nil, fmt.Errorf("%w: got %d max %d", ErrTooManyHeaders, count, c.cfg.MaxHeaderCount)
	}

	out := make([]HeaderField, 0, int(count))
	totalLogicalBytes := 0
	for i := uint64(0); i < count; i++ {
		prefix, err := r.ReadByte()
		if err != nil {
			return nil, err
		}

		indexed := (prefix & headerPrefixIndexedMask) != 0
		var name string
		if indexed {
			idx := int(prefix & 0x7F)
			if idx <= 0 || idx >= len(staticHeaderNames) {
				return nil, fmt.Errorf("%w: index %d", ErrInvalidStaticIndex, idx)
			}
			name = staticHeaderNames[idx]
		} else {
			litName, err := r.ReadString(c.cfg.MaxHeaderBytes)
			if err != nil {
				return nil, err
			}
			canon := CanonicalHeaderName(litName)
			if err := ValidateHeaderName(canon); err != nil {
				return nil, err
			}
			name = canon
		}

		val, err := r.ReadString(c.cfg.MaxHeaderBytes)
		if err != nil {
			return nil, err
		}

		totalLogicalBytes += len(name) + len(val)
		if totalLogicalBytes > c.cfg.MaxHeaderBytes {
			return nil, fmt.Errorf("%w: %d > %d", ErrHeaderBlockTooLarge, totalLogicalBytes, c.cfg.MaxHeaderBytes)
		}

		out = append(out, HeaderField{
			Name:  name,
			Value: val,
		})
	}

	if r.Remaining() != 0 {
		return nil, fmt.Errorf("%w: %d trailing bytes in header block", ErrTruncatedFrame, r.Remaining())
	}
	return out, nil
}

// RedactSensitiveHeaders copies headers, replacing values of Sensitive entries with "[REDACTED]".
func RedactSensitiveHeaders(headers []HeaderField) []HeaderField {
	out := make([]HeaderField, len(headers))
	for i, h := range headers {
		if h.Sensitive {
			out[i] = HeaderField{Name: h.Name, Value: "[REDACTED]", Sensitive: true}
		} else {
			out[i] = h
		}
	}
	return out
}

// HeadersToMap flattens headers into a canonical lowercase map, optionally redacting secrets.
func HeadersToMap(headers []HeaderField, redactSensitive bool) map[string]string {
	m := make(map[string]string, len(headers))
	for _, h := range headers {
		k := CanonicalHeaderName(h.Name)
		v := h.Value
		if redactSensitive && h.Sensitive {
			v = "[REDACTED]"
		}
		if prev, exists := m[k]; exists {
			m[k] = prev + ", " + v
		} else {
			m[k] = v
		}
	}
	return m
}

// ---------------------------------------------------------------------------
// Frame Header & Full Frame Wire Encoding / Decoding
// ---------------------------------------------------------------------------

func isValidFrameType(ft FrameType) bool {
	return ft >= FrameRequest && ft <= FrameTrailer
}

// EncodeFrameHeader serializes a fixed 16-byte wire header.
func (c *Codec) EncodeFrameHeader(h FrameHeader) ([]byte, error) {
	ver := h.Version
	if ver == 0 {
		ver = ProtocolVersion
	}
	if ver != ProtocolVersion {
		return nil, fmt.Errorf("%w: %d", ErrUnsupportedVersion, ver)
	}
	if !isValidFrameType(h.Type) {
		return nil, fmt.Errorf("%w: %d", ErrUnknownFrameType, uint8(h.Type))
	}
	if int(h.PayloadLen) > c.cfg.MaxFramePayload {
		return nil, fmt.Errorf("%w: %d > %d", ErrFrameTooLarge, h.PayloadLen, c.cfg.MaxFramePayload)
	}

	out := make([]byte, FrameHeaderSize)
	out[0] = MagicByte0
	out[1] = MagicByte1
	out[2] = ver
	out[3] = byte(h.Type)
	out[4] = byte(h.Flags)
	out[5] = h.Priority
	binary.BigEndian.PutUint32(out[6:10], h.StreamID)
	binary.BigEndian.PutUint16(out[10:12], h.Seq)
	binary.BigEndian.PutUint32(out[12:16], h.PayloadLen)
	return out, nil
}

// DecodeFrameHeader parses and validates a 16-byte wire header.
func (c *Codec) DecodeFrameHeader(raw []byte) (FrameHeader, error) {
	if len(raw) < FrameHeaderSize {
		return FrameHeader{}, ErrTruncatedFrame
	}
	if raw[0] != MagicByte0 || raw[1] != MagicByte1 {
		return FrameHeader{}, fmt.Errorf("%w: got 0x%02x%02x", ErrInvalidMagic, raw[0], raw[1])
	}
	ver := raw[2]
	if ver != ProtocolVersion {
		return FrameHeader{}, fmt.Errorf("%w: %d", ErrUnsupportedVersion, ver)
	}
	ft := FrameType(raw[3])
	if !isValidFrameType(ft) {
		return FrameHeader{}, fmt.Errorf("%w: %d", ErrUnknownFrameType, uint8(ft))
	}

	h := FrameHeader{
		Version:    ver,
		Type:       ft,
		Flags:      FrameFlags(raw[4]),
		Priority:   raw[5],
		StreamID:   binary.BigEndian.Uint32(raw[6:10]),
		Seq:        binary.BigEndian.Uint16(raw[10:12]),
		PayloadLen: binary.BigEndian.Uint32(raw[12:16]),
	}
	if int(h.PayloadLen) > c.cfg.MaxFramePayload {
		return FrameHeader{}, fmt.Errorf("%w: %d > %d", ErrFrameTooLarge, h.PayloadLen, c.cfg.MaxFramePayload)
	}
	return h, nil
}

// EncodeFrame encodes a complete Frame (16-byte header + encoded headers + payload).
func (c *Codec) EncodeFrame(f *Frame) ([]byte, error) {
	if f == nil {
		return nil, ErrTruncatedFrame
	}
	hdrBlock, err := c.EncodeHeaderBlock(f.Headers)
	if err != nil {
		return nil, err
	}

	bodyWriter := NewWireWriter(len(hdrBlock) + len(f.Payload) + 8)
	bodyWriter.WriteUvarint(uint64(len(hdrBlock)))
	bodyWriter.WriteRaw(hdrBlock)
	bodyWriter.WriteRaw(f.Payload)
	body := bodyWriter.Bytes()

	if len(body) > c.cfg.MaxFramePayload {
		return nil, fmt.Errorf("%w: %d > %d", ErrFrameTooLarge, len(body), c.cfg.MaxFramePayload)
	}

	hdr := f.Header
	if hdr.Version == 0 {
		hdr.Version = ProtocolVersion
	}
	hdr.PayloadLen = uint32(len(body))
	wireHdr, err := c.EncodeFrameHeader(hdr)
	if err != nil {
		return nil, err
	}

	out := make([]byte, FrameHeaderSize+len(body))
	copy(out[:FrameHeaderSize], wireHdr)
	copy(out[FrameHeaderSize:], body)
	c.recordEncode(len(out))
	return out, nil
}

// DecodeFrame decodes a single complete Frame from raw bytes.
func (c *Codec) DecodeFrame(raw []byte) (*Frame, error) {
	hdr, err := c.DecodeFrameHeader(raw)
	if err != nil {
		return nil, err
	}
	totalLen := FrameHeaderSize + int(hdr.PayloadLen)
	if len(raw) < totalLen {
		return nil, fmt.Errorf("%w: need %d bytes, got %d", ErrTruncatedFrame, totalLen, len(raw))
	}

	body := raw[FrameHeaderSize:totalLen]
	r := NewWireReader(body)
	hdrBlockLen, err := r.ReadUvarint()
	if err != nil {
		return nil, err
	}
	if hdrBlockLen > uint64(r.Remaining()) {
		return nil, ErrTruncatedFrame
	}
	hdrBytes, err := r.ReadSlice(int(hdrBlockLen))
	if err != nil {
		return nil, err
	}

	var headers []HeaderField
	if len(hdrBytes) > 0 {
		headers, err = c.DecodeHeaderBlock(hdrBytes)
		if err != nil {
			return nil, err
		}
	}

	payload, err := r.ReadSlice(r.Remaining())
	if err != nil {
		return nil, err
	}

	c.recordDecode(totalLen)
	return &Frame{Header: hdr, Headers: headers, Payload: payload}, nil
}

// ---------------------------------------------------------------------------
// Streaming FrameScanner (Handles Fragmented io.Reader Streams)
// ---------------------------------------------------------------------------

// FrameScanner incrementally reads frames from an arbitrary io.Reader.
type FrameScanner struct {
	codec *Codec
	src   io.Reader
	buf   []byte
	eof   bool
}

func NewFrameScanner(codec *Codec, src io.Reader) *FrameScanner {
	return &FrameScanner{codec: codec, src: src, buf: make([]byte, 0, 4096)}
}

func (s *FrameScanner) fillUntil(minBytes int) error {
	var scratch [4096]byte
	for len(s.buf) < minBytes {
		if s.eof {
			return io.ErrUnexpectedEOF
		}
		n, err := s.src.Read(scratch[:])
		if n > 0 {
			s.buf = append(s.buf, scratch[:n]...)
		}
		if err == io.EOF {
			s.eof = true
			if len(s.buf) < minBytes {
				if len(s.buf) == 0 {
					return io.EOF
				}
				return io.ErrUnexpectedEOF
			}
			return nil
		}
		if err != nil {
			return err
		}
	}
	return nil
}

// NextFrame reads and decodes the next complete Frame, returning io.EOF cleanly at boundaries.
func (s *FrameScanner) NextFrame() (*Frame, error) {
	if len(s.buf) < FrameHeaderSize {
		if err := s.fillUntil(FrameHeaderSize); err != nil {
			return nil, err
		}
	}

	hdr, err := s.codec.DecodeFrameHeader(s.buf[:FrameHeaderSize])
	if err != nil {
		return nil, err
	}

	frameSize := FrameHeaderSize + int(hdr.PayloadLen)
	if err := s.fillUntil(frameSize); err != nil {
		return nil, err
	}

	frame, err := s.codec.DecodeFrame(s.buf[:frameSize])
	if err != nil {
		return nil, err
	}

	rem := len(s.buf) - frameSize
	copy(s.buf[:rem], s.buf[frameSize:])
	s.buf = s.buf[:rem]
	return frame, nil
}

// ---------------------------------------------------------------------------
// Control Frames & Flow-Control Window Accounting
// ---------------------------------------------------------------------------

type ControlOp uint8

const (
	ControlWindowUpdate ControlOp = 1
	ControlResetStream  ControlOp = 2
	ControlGoAway       ControlOp = 3
)

// EncodeWindowUpdate builds a FrameControl carrying a signed ZigZag window delta.
func (c *Codec) EncodeWindowUpdate(streamID uint32, delta int32) ([]byte, error) {
	w := NewWireWriter(16)
	_ = w.WriteByte(byte(ControlWindowUpdate))
	w.WriteSvarint(int64(delta))
	return c.EncodeFrame(&Frame{
		Header: FrameHeader{
			Version:  ProtocolVersion,
			Type:     FrameControl,
			Flags:    FlagEndStream,
			StreamID: streamID,
		},
		Payload: w.Bytes(),
	})
}

// DecodeWindowUpdate extracts the signed credit delta from a window-update control frame.
func DecodeWindowUpdate(frame *Frame) (int32, error) {
	if frame == nil || frame.Header.Type != FrameControl {
		return 0, ErrInvalidControlFrame
	}
	r := NewWireReader(frame.Payload)
	op, err := r.ReadByte()
	if err != nil {
		return 0, ErrInvalidControlFrame
	}
	if ControlOp(op) != ControlWindowUpdate {
		return 0, fmt.Errorf("%w: unexpected control op %d", ErrInvalidControlFrame, op)
	}
	delta, err := r.ReadSvarint()
	if err != nil {
		return 0, err
	}
	return int32(delta), nil
}

// FlowController tracks connection-level and per-stream send/receive credit windows.
type FlowController struct {
	mu            sync.Mutex
	initialWindow int32
	connWindow    int32
	streamWindows map[uint32]int32
}

func NewFlowController(initialWindow int32) *FlowController {
	if initialWindow <= 0 {
		initialWindow = DefaultCodecConfig().InitialWindow
	}
	return &FlowController{
		initialWindow: initialWindow,
		connWindow:    initialWindow * 4,
		streamWindows: make(map[uint32]int32),
	}
}

func (fc *FlowController) Available(streamID uint32) int32 {
	fc.mu.Lock()
	defer fc.mu.Unlock()
	sw, ok := fc.streamWindows[streamID]
	if !ok {
		sw = fc.initialWindow
	}
	if fc.connWindow < sw {
		return fc.connWindow
	}
	return sw
}

func (fc *FlowController) Consume(streamID uint32, n int32) error {
	if n < 0 {
		return ErrWindowExhausted
	}
	fc.mu.Lock()
	defer fc.mu.Unlock()
	sw, ok := fc.streamWindows[streamID]
	if !ok {
		sw = fc.initialWindow
	}
	if n > sw || n > fc.connWindow {
		return fmt.Errorf("%w: need %d, stream=%d conn=%d", ErrWindowExhausted, n, sw, fc.connWindow)
	}
	fc.streamWindows[streamID] = sw - n
	fc.connWindow -= n
	return nil
}

func (fc *FlowController) Replenish(streamID uint32, delta int32) {
	fc.mu.Lock()
	defer fc.mu.Unlock()
	if streamID == 0 {
		fc.connWindow += delta
		return
	}
	sw, ok := fc.streamWindows[streamID]
	if !ok {
		sw = fc.initialWindow
	}
	fc.streamWindows[streamID] = sw + delta
	fc.connWindow += delta
}

// ---------------------------------------------------------------------------
// Chunked Message Splitting & StreamReassembler
// ---------------------------------------------------------------------------

// EncodeMessageChunks splits a logical RPC message into one or more ordered frames.
// When withChecksum is true, a 4-byte big-endian CRC32-IEEE checksum computed over the
// entire logical payload is appended to the final frame's Payload and FlagHasChecksum is set.
func EncodeMessageChunks(
	streamID uint32,
	ftype FrameType,
	priority uint8,
	headers []HeaderField,
	payload []byte,
	chunkSize int,
	withChecksum bool,
) ([]*Frame, error) {
	if !isValidFrameType(ftype) {
		return nil, fmt.Errorf("%w: %d", ErrUnknownFrameType, uint8(ftype))
	}
	if chunkSize <= 0 {
		chunkSize = 16384
	}

	var slices [][]byte
	if len(payload) == 0 {
		slices = [][]byte{nil}
	} else {
		for off := 0; off < len(payload); off += chunkSize {
			end := off + chunkSize
			if end > len(payload) {
				end = len(payload)
			}
			part := make([]byte, end-off)
			copy(part, payload[off:end])
			slices = append(slices, part)
		}
	}

	isMulti := len(slices) > 1
	frames := make([]*Frame, len(slices))
	for i, part := range slices {
		var flags FrameFlags
		if isMulti {
			flags |= FlagChunked
		}
		if priority > 0 {
			flags |= FlagPriority
		}
		if i == len(slices)-1 {
			flags |= FlagEndStream
			if withChecksum {
				flags |= FlagHasChecksum
				crc := crc32.ChecksumIEEE(payload)
				var trailer [ChecksumTrailerSize]byte
				binary.BigEndian.PutUint32(trailer[:], crc)
				part = append(part, trailer[:]...)
			}
		}

		var frameHeaders []HeaderField
		if i == 0 && len(headers) > 0 {
			frameHeaders = make([]HeaderField, len(headers))
			copy(frameHeaders, headers)
		}

		frames[i] = &Frame{
			Header: FrameHeader{
				Version:  ProtocolVersion,
				Type:     ftype,
				Flags:    flags,
				Priority: priority,
				StreamID: streamID,
				Seq:      uint16(i),
			},
			Headers: frameHeaders,
			Payload: part,
		}
	}
	return frames, nil
}

// ReassembledMessage represents a completed logical RPC message assembled from 1+ frames.
type ReassembledMessage struct {
	StreamID uint32
	Type     FrameType
	Priority uint8
	Headers  []HeaderField
	Payload  []byte
	Chunks   int
}

type streamAssembly struct {
	ftype    FrameType
	priority uint8
	nextSeq  uint16
	chunks   int
	headers  []HeaderField
	buf      bytes.Buffer
}

// StreamReassembler accumulates ordered chunk frames per StreamID, enforces stream size
// limits, validates end-of-stream CRC32-IEEE trailers, and emits completed messages.
type StreamReassembler struct {
	mu             sync.Mutex
	codec          *Codec
	maxStreamBytes int
	streams        map[uint32]*streamAssembly
}

func NewStreamReassembler(codec *Codec) *StreamReassembler {
	maxBytes := DefaultCodecConfig().MaxStreamBytes
	if codec != nil && codec.cfg.MaxStreamBytes > 0 {
		maxBytes = codec.cfg.MaxStreamBytes
	}
	return &StreamReassembler{
		codec:          codec,
		maxStreamBytes: maxBytes,
		streams:        make(map[uint32]*streamAssembly),
	}
}

func (r *StreamReassembler) ActiveStreams() []uint32 {
	r.mu.Lock()
	defer r.mu.Unlock()
	ids := make([]uint32, 0, len(r.streams))
	for id := range r.streams {
		ids = append(ids, id)
	}
	sort.Slice(ids, func(i, j int) bool { return ids[i] < ids[j] })
	return ids
}

// PushFrame ingests the next frame for a stream. When FlagEndStream is received, it
// validates any checksum trailer, deletes the stream's assembly state, and returns the
// completed ReassembledMessage with done=true.
func (r *StreamReassembler) PushFrame(f *Frame) (*ReassembledMessage, bool, error) {
	if f == nil {
		return nil, false, ErrTruncatedFrame
	}

	r.mu.Lock()
	defer r.mu.Unlock()

	sid := f.Header.StreamID
	state, exists := r.streams[sid]
	if !exists {
		if f.Header.Seq != 0 {
			return nil, false, fmt.Errorf("%w: stream %d expected seq 0 got %d", ErrOutOfOrderSeq, sid, f.Header.Seq)
		}
		state = &streamAssembly{
			ftype:    f.Header.Type,
			priority: f.Header.Priority,
		}
		r.streams[sid] = state
	} else if f.Header.Seq != state.nextSeq {
		delete(r.streams, sid)
		return nil, false, fmt.Errorf("%w: stream %d expected seq %d got %d", ErrOutOfOrderSeq, sid, state.nextSeq, f.Header.Seq)
	}

	state.nextSeq++
	state.chunks++
	if len(f.Headers) > 0 {
		state.headers = append(state.headers, f.Headers...)
	}

	chunkBody := f.Payload
	hasChecksum := f.Header.Flags.Has(FlagEndStream) && f.Header.Flags.Has(FlagHasChecksum)
	var expectedCRC uint32
	if hasChecksum {
		if len(chunkBody) < ChecksumTrailerSize {
			delete(r.streams, sid)
			return nil, false, fmt.Errorf("%w: missing 4-byte checksum trailer", ErrTruncatedFrame)
		}
		expectedCRC = binary.BigEndian.Uint32(chunkBody[len(chunkBody)-ChecksumTrailerSize:])
		chunkBody = chunkBody[:len(chunkBody)-ChecksumTrailerSize]
	}

	if state.buf.Len()+len(chunkBody) > r.maxStreamBytes {
		delete(r.streams, sid)
		return nil, false, fmt.Errorf("%w: stream %d exceeds %d bytes", ErrStreamTooLarge, sid, r.maxStreamBytes)
	}
	if len(chunkBody) > 0 {
		_, _ = state.buf.Write(chunkBody)
	}

	if !f.Header.Flags.Has(FlagEndStream) {
		return nil, false, nil
	}

	if hasChecksum {
		actualCRC := crc32.ChecksumIEEE(chunkBody)
		if actualCRC != expectedCRC {
			if r.codec != nil {
				r.codec.recordChecksumFailure()
			}
			return nil, false, fmt.Errorf("%w: stream %d got 0x%08x want 0x%08x", ErrChecksumMismatch, sid, actualCRC, expectedCRC)
		}
	}

	assembled := make([]byte, state.buf.Len())
	copy(assembled, state.buf.Bytes())
	msg := &ReassembledMessage{
		StreamID: sid,
		Type:     state.ftype,
		Priority: state.priority,
		Headers:  state.headers,
		Payload:  assembled,
		Chunks:   state.chunks,
	}
	delete(r.streams, sid)
	return msg, true, nil
}
"""

EVALUATOR_GO = r"""package veloxrpc

import (
	"fmt"
	"net/netip"
	"sort"
	"strconv"
	"strings"
	"unicode"
)

// ---------------------------------------------------------------------------
// Policy Expression Lexer
// ---------------------------------------------------------------------------

// TokenKind identifies lexical tokens recognized by the policy expression parser.
type TokenKind uint8

const (
	TokEOF TokenKind = iota
	TokIdent
	TokInt
	TokString
	TokBool
	TokNull
	TokLParen
	TokRParen
	TokLBracket
	TokRBracket
	TokComma
	TokDot
	TokPlus
	TokMinus
	TokStar
	TokSlash
	TokEq
	TokNeq
	TokLt
	TokLte
	TokGt
	TokGte
	TokAnd
	TokOr
	TokNot
	TokIn
	TokContains
	TokStartsWith
	TokEndsWith
	TokMatches
	TokCIDR
)

var tokenKindNames = [...]string{
	TokEOF: "EOF", TokIdent: "IDENT", TokInt: "INT",
	TokString: "STRING", TokBool: "BOOL", TokNull: "NULL",
	TokLParen: "(", TokRParen: ")", TokLBracket: "[", TokRBracket: "]",
	TokComma: ",", TokDot: ".", TokPlus: "+", TokMinus: "-",
	TokStar: "*", TokSlash: "/",
	TokEq: "==", TokNeq: "!=", TokLt: "<", TokLte: "<=", TokGt: ">", TokGte: ">=",
	TokAnd: "&&", TokOr: "||", TokNot: "!",
	TokIn: "in", TokContains: "contains", TokStartsWith: "startswith",
	TokEndsWith: "endswith", TokMatches: "matches", TokCIDR: "cidr",
}

func (k TokenKind) String() string {
	if int(k) < len(tokenKindNames) {
		return tokenKindNames[k]
	}
	return "UNKNOWN"
}

var singleCharTokens = map[byte]TokenKind{
	'(': TokLParen, ')': TokRParen, '[': TokLBracket, ']': TokRBracket,
	',': TokComma, '.': TokDot, '+': TokPlus, '-': TokMinus,
	'*': TokStar, '/': TokSlash,
}

var keywordTokens = map[string]TokenKind{
	"true": TokBool, "false": TokBool, "null": TokNull,
	"in": TokIn, "contains": TokContains, "startswith": TokStartsWith,
	"endswith": TokEndsWith, "matches": TokMatches, "cidr": TokCIDR,
	"and": TokAnd, "or": TokOr, "not": TokNot,
}

// Token holds a single scanned lexical token and its byte offset.
type Token struct {
	Kind TokenKind
	Text string
	Pos  int
}

type lexer struct {
	src string
	pos int
}

// Tokenize converts an expression source string into a flat slice of Tokens terminated by TokEOF.
func Tokenize(src string) ([]Token, error) {
	l := &lexer{src: src}
	var tokens []Token
	for {
		tok, err := l.nextToken()
		if err != nil {
			return nil, err
		}
		tokens = append(tokens, tok)
		if tok.Kind == TokEOF {
			return tokens, nil
		}
	}
}

func (l *lexer) skipWhitespaceAndComments() {
	for l.pos < len(l.src) {
		ch := l.src[l.pos]
		if ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r' {
			l.pos++
			continue
		}
		if ch == '/' && l.pos+1 < len(l.src) && l.src[l.pos+1] == '/' {
			l.pos += 2
			for l.pos < len(l.src) && l.src[l.pos] != '\n' {
				l.pos++
			}
			continue
		}
		break
	}
}

var twoCharOps = map[byte]struct {
	second byte
	pair   TokenKind
	single TokenKind
}{
	'=': {'=', TokEq, TokEOF},
	'!': {'=', TokNeq, TokNot},
	'<': {'=', TokLte, TokLt},
	'>': {'=', TokGte, TokGt},
	'&': {'&', TokAnd, TokEOF},
	'|': {'|', TokOr, TokEOF},
}

var escapeChars = map[byte]byte{
	'n': '\n', 't': '\t', 'r': '\r', '\\': '\\', '"': '"', '\'': '\'',
}

func (l *lexer) nextToken() (Token, error) {
	l.skipWhitespaceAndComments()
	if l.pos >= len(l.src) {
		return Token{Kind: TokEOF, Pos: l.pos}, nil
	}

	start := l.pos
	ch := l.src[l.pos]
	if kind, ok := singleCharTokens[ch]; ok {
		l.pos++
		return Token{Kind: kind, Text: string(ch), Pos: start}, nil
	}
	if op, ok := twoCharOps[ch]; ok {
		l.pos++
		if l.pos < len(l.src) && l.src[l.pos] == op.second {
			l.pos++
			return Token{Kind: op.pair, Text: l.src[start:l.pos], Pos: start}, nil
		}
		if op.single != TokEOF {
			return Token{Kind: op.single, Text: string(ch), Pos: start}, nil
		}
		return Token{}, fmt.Errorf("%w: unexpected %q at offset %d", ErrSyntax, ch, start)
	}
	if ch == '"' || ch == '\'' {
		return l.scanString(ch)
	}
	if ch >= '0' && ch <= '9' {
		return l.scanNumber(), nil
	}
	if unicode.IsLetter(rune(ch)) || ch == '_' {
		return l.scanIdentOrKeyword(), nil
	}
	return Token{}, fmt.Errorf("%w: unexpected character %q at offset %d", ErrSyntax, ch, start)
}

func (l *lexer) scanString(quote byte) (Token, error) {
	start := l.pos
	l.pos++
	var sb strings.Builder
	for l.pos < len(l.src) {
		ch := l.src[l.pos]
		l.pos++
		if ch == quote {
			return Token{Kind: TokString, Text: sb.String(), Pos: start}, nil
		}
		if ch == '\\' {
			if l.pos >= len(l.src) {
				return Token{}, fmt.Errorf("%w: unterminated escape at offset %d", ErrSyntax, start)
			}
			esc := l.src[l.pos]
			l.pos++
			mapped, ok := escapeChars[esc]
			if !ok {
				return Token{}, fmt.Errorf("%w: unknown escape '\\%c' at offset %d", ErrSyntax, esc, l.pos-1)
			}
			sb.WriteByte(mapped)
			continue
		}
		sb.WriteByte(ch)
	}
	return Token{}, fmt.Errorf("%w: unterminated string literal at offset %d", ErrSyntax, start)
}

func (l *lexer) scanNumber() Token {
	start := l.pos
	for l.pos < len(l.src) && l.src[l.pos] >= '0' && l.src[l.pos] <= '9' {
		l.pos++
	}
	return Token{Kind: TokInt, Text: l.src[start:l.pos], Pos: start}
}

func (l *lexer) scanIdentOrKeyword() Token {
	start := l.pos
	for l.pos < len(l.src) {
		r := rune(l.src[l.pos])
		if !unicode.IsLetter(r) && !unicode.IsDigit(r) && r != '_' {
			break
		}
		l.pos++
	}
	text := l.src[start:l.pos]
	if kind, ok := keywordTokens[text]; ok {
		return Token{Kind: kind, Text: text, Pos: start}
	}
	return Token{Kind: TokIdent, Text: text, Pos: start}
}

// ---------------------------------------------------------------------------
// Policy Expression AST & Recursive-Descent Parser
// ---------------------------------------------------------------------------

// Expr is implemented by all AST nodes in the policy expression grammar.
type Expr interface{ exprNode() }

type LiteralExpr struct{ Val Value }
type PathExpr struct{ Segments []string }
type IndexExpr struct{ Target, Index Expr }
type ListExpr struct{ Elements []Expr }
type UnaryExpr struct {
	Op      TokenKind
	Operand Expr
}
type BinaryExpr struct {
	Op          TokenKind
	Left, Right Expr
}
type CallExpr struct {
	Name string
	Args []Expr
}

func (*LiteralExpr) exprNode() {}
func (*PathExpr) exprNode()    {}
func (*IndexExpr) exprNode()   {}
func (*ListExpr) exprNode()    {}
func (*UnaryExpr) exprNode()   {}
func (*BinaryExpr) exprNode()  {}
func (*CallExpr) exprNode()    {}

type parser struct {
	tokens []Token
	pos    int
}

// ParseExpression tokenizes and parses a policy expression into an AST.
func ParseExpression(src string) (Expr, error) {
	tokens, err := Tokenize(src)
	if err != nil {
		return nil, err
	}
	p := &parser{tokens: tokens}
	expr, err := p.parseOr()
	if err != nil {
		return nil, err
	}
	if p.peek().Kind != TokEOF {
		return nil, fmt.Errorf("%w: unexpected trailing token %s (%q) at offset %d", ErrSyntax, p.peek().Kind, p.peek().Text, p.peek().Pos)
	}
	return expr, nil
}

func (p *parser) peek() Token {
	if p.pos >= len(p.tokens) {
		return Token{Kind: TokEOF}
	}
	return p.tokens[p.pos]
}

func (p *parser) advance() Token {
	tok := p.peek()
	if p.pos < len(p.tokens) {
		p.pos++
	}
	return tok
}

func (p *parser) expect(kind TokenKind) (Token, error) {
	tok := p.peek()
	if tok.Kind != kind {
		return Token{}, fmt.Errorf("%w: expected %s got %s at offset %d", ErrSyntax, kind, tok.Kind, tok.Pos)
	}
	p.pos++
	return tok, nil
}

func binaryPrecedence(k TokenKind) int {
	switch k {
	case TokOr:
		return 1
	case TokAnd:
		return 2
	case TokEq, TokNeq, TokLt, TokLte, TokGt, TokGte,
		TokIn, TokContains, TokStartsWith, TokEndsWith, TokMatches, TokCIDR:
		return 3
	case TokPlus, TokMinus:
		return 4
	case TokStar, TokSlash:
		return 5
	default:
		return 0
	}
}

func (p *parser) parseOr() (Expr, error) { return p.parsePrecedence(1) }

func (p *parser) parsePrecedence(minPrec int) (Expr, error) {
	left, err := p.parseUnary()
	if err != nil {
		return nil, err
	}
	for {
		prec := binaryPrecedence(p.peek().Kind)
		if prec < minPrec {
			return left, nil
		}
		op := p.advance().Kind
		right, err := p.parsePrecedence(prec + 1)
		if err != nil {
			return nil, err
		}
		left = &BinaryExpr{Op: op, Left: left, Right: right}
	}
}

func (p *parser) parseUnary() (Expr, error) {
	if p.peek().Kind == TokNot || p.peek().Kind == TokMinus {
		op := p.advance().Kind
		operand, err := p.parseUnary()
		if err != nil {
			return nil, err
		}
		return &UnaryExpr{Op: op, Operand: operand}, nil
	}
	return p.parsePostfix()
}

func (p *parser) parsePostfix() (Expr, error) {
	expr, err := p.parsePrimary()
	if err != nil {
		return nil, err
	}
	for {
		switch p.peek().Kind {
		case TokDot:
			p.advance()
			seg, err := p.expect(TokIdent)
			if err != nil {
				return nil, err
			}
			pe, ok := expr.(*PathExpr)
			if !ok {
				return nil, fmt.Errorf("%w: cannot apply '.%s' to non-path expression", ErrSyntax, seg.Text)
			}
			pe.Segments = append(pe.Segments, seg.Text)
		case TokLBracket:
			p.advance()
			idxExpr, err := p.parseOr()
			if err != nil {
				return nil, err
			}
			if _, err := p.expect(TokRBracket); err != nil {
				return nil, err
			}
			expr = &IndexExpr{Target: expr, Index: idxExpr}
		default:
			return expr, nil
		}
	}
}

func (p *parser) parseExprList(endKind TokenKind) ([]Expr, error) {
	var elems []Expr
	if p.peek().Kind != endKind {
		for {
			el, err := p.parseOr()
			if err != nil {
				return nil, err
			}
			elems = append(elems, el)
			if p.peek().Kind != TokComma {
				break
			}
			p.advance()
		}
	}
	if _, err := p.expect(endKind); err != nil {
		return nil, err
	}
	return elems, nil
}

func (p *parser) parsePrimary() (Expr, error) {
	tok := p.peek()
	switch tok.Kind {
	case TokInt:
		p.advance()
		n, err := strconv.ParseInt(tok.Text, 10, 64)
		if err != nil {
			return nil, fmt.Errorf("%w: invalid integer %q", ErrSyntax, tok.Text)
		}
		return &LiteralExpr{Val: IntValue(n)}, nil
	case TokString:
		p.advance()
		return &LiteralExpr{Val: StringValue(tok.Text)}, nil
	case TokBool:
		p.advance()
		return &LiteralExpr{Val: BoolValue(tok.Text == "true")}, nil
	case TokNull:
		p.advance()
		return &LiteralExpr{Val: NullValue()}, nil
	case TokLParen:
		p.advance()
		inner, err := p.parseOr()
		if err != nil {
			return nil, err
		}
		_, err = p.expect(TokRParen)
		return inner, err
	case TokLBracket:
		p.advance()
		elems, err := p.parseExprList(TokRBracket)
		return &ListExpr{Elements: elems}, err
	case TokIdent:
		p.advance()
		if p.peek().Kind == TokLParen {
			p.advance()
			args, err := p.parseExprList(TokRParen)
			return &CallExpr{Name: tok.Text, Args: args}, err
		}
		return &PathExpr{Segments: []string{tok.Text}}, nil
	default:
		return nil, fmt.Errorf("%w: unexpected token %s (%q) at offset %d", ErrSyntax, tok.Kind, tok.Text, tok.Pos)
	}
}

// ---------------------------------------------------------------------------
// Static AST Analysis, Validation & Constant Folding
// ---------------------------------------------------------------------------

const maxExprDepth = 64

var builtinArity = map[string][2]int{
	"lower": {1, 1}, "len": {1, 1}, "int": {1, 1},
	"header": {1, 1}, "has_header": {1, 1}, "coalesce": {1, 16},
	"semver_gte": {2, 2},
}

// ValidateExpr verifies AST nesting depth and statically checks built-in function arity.
func ValidateExpr(expr Expr) error { return validateDepth(expr, 1) }

func validateDepth(expr Expr, depth int) error {
	if depth > maxExprDepth {
		return ErrDepthExceeded
	}
	var children []Expr
	switch n := expr.(type) {
	case *LiteralExpr, *PathExpr:
		return nil
	case *IndexExpr:
		children = []Expr{n.Target, n.Index}
	case *ListExpr:
		children = n.Elements
	case *UnaryExpr:
		children = []Expr{n.Operand}
	case *BinaryExpr:
		children = []Expr{n.Left, n.Right}
	case *CallExpr:
		bounds, ok := builtinArity[n.Name]
		if !ok {
			return fmt.Errorf("%w: %q", ErrUnknownFunction, n.Name)
		}
		if len(n.Args) < bounds[0] || len(n.Args) > bounds[1] {
			return fmt.Errorf("%w: %s expects %d..%d args, got %d", ErrInvalidArgCount, n.Name, bounds[0], bounds[1], len(n.Args))
		}
		children = n.Args
	default:
		return fmt.Errorf("%w: unsupported AST node %T", ErrSyntax, expr)
	}
	for _, ch := range children {
		if err := validateDepth(ch, depth+1); err != nil {
			return err
		}
	}
	return nil
}

// ---------------------------------------------------------------------------
// Runtime Expression Evaluator
// ---------------------------------------------------------------------------

// Evaluator executes parsed policy ASTs against a RequestContext.
type Evaluator struct{}

func NewEvaluator() *Evaluator { return &Evaluator{} }

// EvalString parses, validates, and evaluates src against ctx.
func (e *Evaluator) EvalString(src string, ctx *RequestContext) (Value, error) {
	ast, err := ParseExpression(src)
	if err != nil {
		return NullValue(), err
	}
	if err := ValidateExpr(ast); err != nil {
		return NullValue(), err
	}
	return e.Eval(ast, ctx)
}

func (e *Evaluator) Eval(expr Expr, ctx *RequestContext) (Value, error) {
	if ctx == nil {
		ctx = &RequestContext{}
	}
	return e.evalNode(expr, ctx)
}

func (e *Evaluator) evalNode(expr Expr, ctx *RequestContext) (Value, error) {
	switch n := expr.(type) {
	case *LiteralExpr:
		return n.Val, nil
	case *PathExpr:
		return e.evalPath(n.Segments, ctx)
	case *IndexExpr:
		return e.evalIndex(n, ctx)
	case *ListExpr:
		items := make([]Value, len(n.Elements))
		for i, el := range n.Elements {
			v, err := e.evalNode(el, ctx)
			if err != nil {
				return NullValue(), err
			}
			items[i] = v
		}
		return ListValue(items), nil
	case *UnaryExpr:
		return e.evalUnary(n, ctx)
	case *BinaryExpr:
		return e.evalBinary(n, ctx)
	case *CallExpr:
		return e.evalBuiltin(n, ctx)
	default:
		return NullValue(), fmt.Errorf("%w: unexpected AST node %T", ErrSyntax, expr)
	}
}

func lookupContextHeader(headers map[string]string, name string) (string, bool) {
	if v, ok := headers[name]; ok {
		return v, true
	}
	if v, ok := headers[strings.ToLower(name)]; ok {
		return v, true
	}
	for k, v := range headers {
		if strings.EqualFold(k, name) {
			return v, true
		}
	}
	return "", false
}

func (e *Evaluator) evalPath(segments []string, ctx *RequestContext) (Value, error) {
	if len(segments) < 2 || segments[0] != "req" {
		return NullValue(), fmt.Errorf("%w: %s", ErrUnknownIdentifier, strings.Join(segments, "."))
	}
	switch segments[1] {
	case "method":
		return StringValue(ctx.Method), nil
	case "path":
		return StringValue(ctx.Path), nil
	case "ip":
		return StringValue(ctx.SourceIP), nil
	case "tenant":
		return StringValue(ctx.Tenant), nil
	case "size":
		return IntValue(ctx.Size), nil
	case "latency_ms":
		return IntValue(ctx.LatencyMs), nil
	case "tags":
		vals := make([]Value, len(ctx.Tags))
		for i, t := range ctx.Tags {
			vals[i] = StringValue(t)
		}
		return ListValue(vals), nil
	default:
		return NullValue(), fmt.Errorf("%w: %s", ErrUnknownIdentifier, strings.Join(segments, "."))
	}
}

func (e *Evaluator) evalIndex(expr *IndexExpr, ctx *RequestContext) (Value, error) {
	if pe, ok := expr.Target.(*PathExpr); ok && len(pe.Segments) == 2 && pe.Segments[0] == "req" && pe.Segments[1] == "headers" {
		keyVal, err := e.evalNode(expr.Index, ctx)
		if err != nil {
			return NullValue(), err
		}
		if keyVal.Kind != KindString {
			return NullValue(), fmt.Errorf("%w: header index must be string", ErrTypeMismatch)
		}
		if v, ok := lookupContextHeader(ctx.Headers, keyVal.StrVal); ok {
			return StringValue(v), nil
		}
		return NullValue(), nil
	}

	target, err := e.evalNode(expr.Target, ctx)
	if err != nil {
		return NullValue(), err
	}
	idxVal, err := e.evalNode(expr.Index, ctx)
	if err != nil {
		return NullValue(), err
	}
	if target.Kind != KindList || idxVal.Kind != KindInt {
		return NullValue(), fmt.Errorf("%w: cannot index %s with %s", ErrTypeMismatch, target.Kind, idxVal.Kind)
	}
	i := int(idxVal.IntVal)
	if i < 0 || i >= len(target.ListVal) {
		return NullValue(), nil
	}
	return target.ListVal[i], nil
}

func (e *Evaluator) evalUnary(expr *UnaryExpr, ctx *RequestContext) (Value, error) {
	val, err := e.evalNode(expr.Operand, ctx)
	if err != nil {
		return NullValue(), err
	}
	switch expr.Op {
	case TokNot:
		if val.Kind != KindBool {
			return NullValue(), fmt.Errorf("%w: '!' requires bool, got %s", ErrTypeMismatch, val.Kind)
		}
		return BoolValue(!val.BoolVal), nil
	case TokMinus:
		if val.Kind == KindInt {
			return IntValue(-val.IntVal), nil
		}
		return NullValue(), fmt.Errorf("%w: unary '-' requires int, got %s", ErrTypeMismatch, val.Kind)
	default:
		return NullValue(), fmt.Errorf("%w: unsupported unary operator %s", ErrSyntax, expr.Op)
	}
}

func (e *Evaluator) evalBinary(expr *BinaryExpr, ctx *RequestContext) (Value, error) {
	left, err := e.evalNode(expr.Left, ctx)
	if err != nil {
		return NullValue(), err
	}
	right, err := e.evalNode(expr.Right, ctx)
	if err != nil {
		return NullValue(), err
	}

	switch expr.Op {
	case TokAnd:
		if left.Kind != KindBool || right.Kind != KindBool {
			return NullValue(), fmt.Errorf("%w: '&&' requires bool operands, got %s and %s", ErrTypeMismatch, left.Kind, right.Kind)
		}
		return BoolValue(left.BoolVal && right.BoolVal), nil
	case TokOr:
		if left.Kind != KindBool || right.Kind != KindBool {
			return NullValue(), fmt.Errorf("%w: '||' requires bool operands, got %s and %s", ErrTypeMismatch, left.Kind, right.Kind)
		}
		return BoolValue(left.BoolVal || right.BoolVal), nil
	case TokEq:
		return BoolValue(left.Equal(right)), nil
	case TokNeq:
		return BoolValue(!left.Equal(right)), nil
	case TokLt, TokLte, TokGt, TokGte:
		return evalOrdering(expr.Op, left, right)
	case TokPlus, TokMinus, TokStar, TokSlash:
		return evalArithmetic(expr.Op, left, right)
	case TokIn:
		if right.Kind != KindList {
			return NullValue(), fmt.Errorf("%w: 'in' requires list RHS, got %s", ErrTypeMismatch, right.Kind)
		}
		for _, item := range right.ListVal {
			if left.Equal(item) {
				return BoolValue(true), nil
			}
		}
		return BoolValue(false), nil
	case TokContains:
		if left.Kind == KindString && right.Kind == KindString {
			return BoolValue(strings.Contains(left.StrVal, right.StrVal)), nil
		}
		if left.Kind == KindList {
			for _, item := range left.ListVal {
				if item.Equal(right) {
					return BoolValue(true), nil
				}
			}
			return BoolValue(false), nil
		}
		return NullValue(), fmt.Errorf("%w: 'contains' unsupported for %s and %s", ErrTypeMismatch, left.Kind, right.Kind)
	case TokStartsWith:
		if left.Kind != KindString || right.Kind != KindString {
			return NullValue(), fmt.Errorf("%w: 'startswith' requires string operands", ErrTypeMismatch)
		}
		return BoolValue(strings.HasPrefix(left.StrVal, right.StrVal)), nil
	case TokEndsWith:
		if left.Kind != KindString || right.Kind != KindString {
			return NullValue(), fmt.Errorf("%w: 'endswith' requires string operands", ErrTypeMismatch)
		}
		return BoolValue(strings.HasSuffix(left.StrVal, right.StrVal)), nil
	case TokMatches:
		if left.Kind != KindString || right.Kind != KindString {
			return NullValue(), fmt.Errorf("%w: 'matches' requires string operands", ErrTypeMismatch)
		}
		return BoolValue(globMatch(left.StrVal, right.StrVal)), nil
	case TokCIDR:
		if left.Kind != KindString || right.Kind != KindString {
			return NullValue(), fmt.Errorf("%w: 'cidr' requires string operands", ErrTypeMismatch)
		}
		ok, err := matchCIDR(left.StrVal, right.StrVal)
		if err != nil {
			return NullValue(), err
		}
		return BoolValue(ok), nil
	default:
		return NullValue(), fmt.Errorf("%w: unsupported binary operator %s", ErrSyntax, expr.Op)
	}
}

func evalOrdering(op TokenKind, left, right Value) (Value, error) {
	var cmp int
	switch {
	case left.Kind == KindString && right.Kind == KindString:
		cmp = strings.Compare(left.StrVal, right.StrVal)
	case left.Kind == KindInt && right.Kind == KindInt:
		if left.IntVal < right.IntVal {
			cmp = -1
		} else if left.IntVal > right.IntVal {
			cmp = 1
		}
	default:
		return NullValue(), fmt.Errorf("%w: cannot compare %s and %s with %s", ErrTypeMismatch, left.Kind, right.Kind, op)
	}
	switch op {
	case TokLt:
		return BoolValue(cmp < 0), nil
	case TokLte:
		return BoolValue(cmp <= 0), nil
	case TokGt:
		return BoolValue(cmp > 0), nil
	default:
		return BoolValue(cmp >= 0), nil
	}
}

func evalArithmetic(op TokenKind, left, right Value) (Value, error) {
	if op == TokPlus && left.Kind == KindString && right.Kind == KindString {
		return StringValue(left.StrVal + right.StrVal), nil
	}
	if left.Kind != KindInt || right.Kind != KindInt {
		return NullValue(), fmt.Errorf("%w: operator %s unsupported for %s and %s", ErrTypeMismatch, op, left.Kind, right.Kind)
	}
	switch op {
	case TokPlus:
		return IntValue(left.IntVal + right.IntVal), nil
	case TokMinus:
		return IntValue(left.IntVal - right.IntVal), nil
	case TokStar:
		return IntValue(left.IntVal * right.IntVal), nil
	case TokSlash:
		if right.IntVal == 0 {
			return NullValue(), ErrDivisionByZero
		}
		return IntValue(left.IntVal / right.IntVal), nil
	default:
		return NullValue(), fmt.Errorf("%w: unknown arithmetic op %s", ErrSyntax, op)
	}
}

// ---------------------------------------------------------------------------
// Built-in Functions & Pattern / Network / SemVer Helpers
// ---------------------------------------------------------------------------

func (e *Evaluator) evalBuiltin(call *CallExpr, ctx *RequestContext) (Value, error) {
	args := make([]Value, len(call.Args))
	for i, argExpr := range call.Args {
		v, err := e.evalNode(argExpr, ctx)
		if err != nil {
			return NullValue(), err
		}
		args[i] = v
	}

	switch call.Name {
	case "lower":
		if args[0].Kind != KindString {
			return NullValue(), fmt.Errorf("%w: lower() requires string", ErrTypeMismatch)
		}
		return StringValue(strings.ToLower(args[0].StrVal)), nil
	case "len":
		if args[0].Kind == KindString {
			return IntValue(int64(len(args[0].StrVal))), nil
		}
		if args[0].Kind == KindList {
			return IntValue(int64(len(args[0].ListVal))), nil
		}
		return NullValue(), fmt.Errorf("%w: len() requires string or list", ErrTypeMismatch)
	case "int":
		if args[0].Kind == KindInt {
			return args[0], nil
		}
		if args[0].Kind == KindString {
			n, err := strconv.ParseInt(strings.TrimSpace(args[0].StrVal), 10, 64)
			if err != nil {
				return NullValue(), fmt.Errorf("%w: cannot convert %q to int", ErrTypeMismatch, args[0].StrVal)
			}
			return IntValue(n), nil
		}
		return NullValue(), fmt.Errorf("%w: int() cannot convert %s", ErrTypeMismatch, args[0].Kind)
	case "header":
		if args[0].Kind != KindString {
			return NullValue(), fmt.Errorf("%w: header() requires string name", ErrTypeMismatch)
		}
		v, _ := lookupContextHeader(ctx.Headers, args[0].StrVal)
		return StringValue(v), nil
	case "has_header":
		if args[0].Kind != KindString {
			return NullValue(), fmt.Errorf("%w: has_header() requires string name", ErrTypeMismatch)
		}
		_, ok := lookupContextHeader(ctx.Headers, args[0].StrVal)
		return BoolValue(ok), nil
	case "coalesce":
		for _, v := range args {
			if v.Kind != KindNull {
				return v, nil
			}
		}
		return NullValue(), nil
	case "semver_gte":
		if args[0].Kind != KindString || args[1].Kind != KindString {
			return NullValue(), fmt.Errorf("%w: semver_gte() requires string arguments", ErrTypeMismatch)
		}
		cmp, err := compareSemver(args[0].StrVal, args[1].StrVal)
		if err != nil {
			return NullValue(), err
		}
		return BoolValue(cmp >= 0), nil
	default:
		return NullValue(), fmt.Errorf("%w: %q", ErrUnknownFunction, call.Name)
	}
}

func matchCIDR(ipStr, cidrStr string) (bool, error) {
	addr, err := netip.ParseAddr(strings.TrimSpace(ipStr))
	if err != nil {
		return false, fmt.Errorf("%w: invalid ip %q", ErrInvalidCIDR, ipStr)
	}
	prefix, err := netip.ParsePrefix(strings.TrimSpace(cidrStr))
	if err != nil {
		return false, fmt.Errorf("%w: invalid prefix %q", ErrInvalidCIDR, cidrStr)
	}
	return prefix.Contains(addr), nil
}

// globMatch supports '*' (zero or more arbitrary bytes) and '?' (single byte).
func globMatch(text, pattern string) bool {
	ti, pi, starIdx, matchIdx := 0, 0, -1, 0
	for ti < len(text) {
		if pi < len(pattern) && (pattern[pi] == '?' || pattern[pi] == text[ti]) {
			ti++
			pi++
		} else if pi < len(pattern) && pattern[pi] == '*' {
			starIdx = pi
			matchIdx = ti
			pi++
		} else if starIdx != -1 {
			pi = starIdx + 1
			matchIdx++
			ti = matchIdx
		} else {
			return false
		}
	}
	for pi < len(pattern) && pattern[pi] == '*' {
		pi++
	}
	return pi == len(pattern)
}

type semver struct{ major, minor, patch int }

func parseSemver(raw string) (semver, error) {
	s := strings.TrimSpace(strings.TrimPrefix(raw, "v"))
	parts := strings.Split(s, ".")
	if len(parts) != 3 {
		return semver{}, fmt.Errorf("%w: %q", ErrInvalidSemver, raw)
	}
	nums := [3]int{}
	for i, part := range parts {
		n, err := strconv.Atoi(part)
		if err != nil || n < 0 {
			return semver{}, fmt.Errorf("%w: %q", ErrInvalidSemver, raw)
		}
		nums[i] = n
	}
	return semver{nums[0], nums[1], nums[2]}, nil
}

func compareSemver(a, b string) (int, error) {
	va, err := parseSemver(a)
	if err != nil {
		return 0, err
	}
	vb, err := parseSemver(b)
	if err != nil {
		return 0, err
	}
	for _, p := range [3][2]int{{va.major, vb.major}, {va.minor, vb.minor}, {va.patch, vb.patch}} {
		if p[0] != p[1] {
			if p[0] < p[1] {
				return -1, nil
			}
			return 1, nil
		}
	}
	return 0, nil
}

// ---------------------------------------------------------------------------
// PolicyEngine: Priority Compilation & Deterministic Rule Evaluation
// ---------------------------------------------------------------------------

type CompiledRule struct {
	Rule Rule
	AST  Expr
}

type PolicyEngine struct {
	rules []*CompiledRule
	eval  *Evaluator
}

// CompileRules parses, validates, and orders all enabled rules by descending Priority.
func CompileRules(rules []Rule) (*PolicyEngine, error) {
	compiled := make([]*CompiledRule, 0, len(rules))
	for _, r := range rules {
		if !r.Enabled {
			continue
		}
		ast, err := ParseExpression(r.Expression)
		if err != nil {
			return nil, fmt.Errorf("rule %q: %w", r.ID, err)
		}
		if err := ValidateExpr(ast); err != nil {
			return nil, fmt.Errorf("rule %q: %w", r.ID, err)
		}
		compiled = append(compiled, &CompiledRule{Rule: r, AST: ast})
	}

	sort.Slice(compiled, func(i, j int) bool {
		if compiled[i].Rule.Priority != compiled[j].Rule.Priority {
			return compiled[i].Rule.Priority > compiled[j].Rule.Priority
		}
		return compiled[i].Rule.ID < compiled[j].Rule.ID
	})

	return &PolicyEngine{rules: compiled, eval: NewEvaluator()}, nil
}

func (pe *PolicyEngine) RuleCount() int { return len(pe.rules) }

// Evaluate tests compiled rules in priority order and returns the first match (or default ActionAllow).
func (pe *PolicyEngine) Evaluate(ctx *RequestContext) (EvalDecision, error) {
	trace := make([]TraceEntry, 0, len(pe.rules))
	for _, cr := range pe.rules {
		val, err := pe.eval.Eval(cr.AST, ctx)
		if err != nil {
			trace = append(trace, TraceEntry{RuleID: cr.Rule.ID, Priority: cr.Rule.Priority, Error: err.Error()})
			return EvalDecision{Action: ActionDeny, Trace: trace}, fmt.Errorf("rule %q: %w", cr.Rule.ID, err)
		}
		if val.Kind != KindBool {
			return EvalDecision{Action: ActionDeny, Trace: trace}, fmt.Errorf("rule %q: %w: must return bool, got %s", cr.Rule.ID, ErrTypeMismatch, val.Kind)
		}
		trace = append(trace, TraceEntry{RuleID: cr.Rule.ID, Priority: cr.Rule.Priority, Matched: val.BoolVal})
		if val.BoolVal {
			return EvalDecision{
				Action:        cr.Rule.Action,
				MatchedRuleID: cr.Rule.ID,
				Target:        cr.Rule.Target,
				QuotaPerMin:   cr.Rule.QuotaPerMin,
				Trace:         trace,
			}, nil
		}
	}
	return EvalDecision{Action: ActionAllow, Trace: trace}, nil
}
"""

DISPATCHER_GO = r"""package veloxrpc

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"strconv"
	"strings"
)

// DispatchResult summarizes end-to-end wire ingestion, policy decision, and encoded reply.
type DispatchResult struct {
	StreamID      uint32
	Message       *ReassembledMessage
	Context       *RequestContext
	Decision      EvalDecision
	AuditHeaders  map[string]string
	ResponseWire  []byte
	PayloadLength int
}

// Dispatcher coordinates framing, chunk reassembly, flow control, and policy evaluation.
type Dispatcher struct {
	codec       *Codec
	reassembler *StreamReassembler
	flow        *FlowController
	engine      *PolicyEngine
}

func NewDispatcher(cfg CodecConfig, rules []Rule) (*Dispatcher, error) {
	codec := NewCodec(cfg)
	engine, err := CompileRules(rules)
	if err != nil {
		return nil, err
	}
	return &Dispatcher{
		codec:       codec,
		reassembler: NewStreamReassembler(codec),
		flow:        NewFlowController(codec.Config().InitialWindow),
		engine:      engine,
	}, nil
}

func (d *Dispatcher) Codec() *Codec                   { return d.codec }
func (d *Dispatcher) Reassembler() *StreamReassembler { return d.reassembler }

// BuildRequestContext translates a reassembled RPC message into a policy RequestContext.
func BuildRequestContext(msg *ReassembledMessage) *RequestContext {
	hdrMap := HeadersToMap(msg.Headers, false)
	method := strings.ToUpper(hdrMap[":method"])
	if method == "" {
		method = "POST"
	}
	path := hdrMap[":path"]
	if path == "" {
		path = "/"
	}
	srcIP := hdrMap["x-forwarded-for"]
	if idx := strings.IndexByte(srcIP, ','); idx >= 0 {
		srcIP = strings.TrimSpace(srcIP[:idx])
	}
	latencyMs := int64(0)
	if rawLat, ok := hdrMap["x-latency-ms"]; ok {
		if parsed, err := strconv.ParseInt(strings.TrimSpace(rawLat), 10, 64); err == nil {
			latencyMs = parsed
		}
	}
	var tags []string
	if rawTags, ok := hdrMap["x-tags"]; ok && strings.TrimSpace(rawTags) != "" {
		for _, t := range strings.Split(rawTags, ",") {
			if trimmed := strings.TrimSpace(t); trimmed != "" {
				tags = append(tags, trimmed)
			}
		}
	}
	return &RequestContext{
		Method:    method,
		Path:      path,
		SourceIP:  srcIP,
		Tenant:    hdrMap["x-tenant-id"],
		Size:      int64(len(msg.Payload)),
		LatencyMs: latencyMs,
		Headers:   hdrMap,
		Tags:      tags,
	}
}

// AuditHeaders returns a canonical map of headers with all Sensitive values redacted.
func AuditHeaders(headers []HeaderField) map[string]string {
	return HeadersToMap(headers, true)
}

// ProcessWireBytes parses frames from raw wire bytes, reassembles streams, evaluates policy,
// and emits an encoded response frame for every completed stream.
func (d *Dispatcher) ProcessWireBytes(raw []byte) ([]*DispatchResult, error) {
	scanner := NewFrameScanner(d.codec, bytes.NewReader(raw))
	var results []*DispatchResult
	for {
		frame, err := scanner.NextFrame()
		if errors.Is(err, io.EOF) {
			break
		}
		if err != nil {
			return nil, err
		}
		if frame.Header.Type == FrameControl {
			delta, err := DecodeWindowUpdate(frame)
			if err != nil {
				return nil, err
			}
			d.flow.Replenish(frame.Header.StreamID, delta)
			continue
		}
		if frame.Header.Type == FramePing {
			continue
		}

		msg, done, err := d.reassembler.PushFrame(frame)
		if err != nil {
			return nil, err
		}
		if !done {
			continue
		}

		ctx := BuildRequestContext(msg)
		decision, err := d.engine.Evaluate(ctx)
		if err != nil {
			return nil, err
		}

		respHeaders := []HeaderField{{Name: "x-policy-action", Value: string(decision.Action)}}
		if decision.MatchedRuleID != "" {
			respHeaders = append(respHeaders, HeaderField{Name: "x-policy-rule", Value: decision.MatchedRuleID})
		}
		if decision.Target != "" {
			respHeaders = append(respHeaders, HeaderField{Name: "x-route-target", Value: decision.Target})
		}
		respWire, err := d.codec.EncodeFrame(&Frame{
			Header: FrameHeader{
				Version:  ProtocolVersion,
				Type:     FrameResponse,
				Flags:    FlagEndStream,
				StreamID: msg.StreamID,
			},
			Headers: respHeaders,
			Payload: []byte(fmt.Sprintf("action=%s;rule=%s", decision.Action, decision.MatchedRuleID)),
		})
		if err != nil {
			return nil, err
		}

		results = append(results, &DispatchResult{
			StreamID:      msg.StreamID,
			Message:       msg,
			Context:       ctx,
			Decision:      decision,
			AuditHeaders:  AuditHeaders(msg.Headers),
			ResponseWire:  respWire,
			PayloadLength: len(msg.Payload),
		})
	}
	return results, nil
}
"""

VELOXRPC_TEST_GO = r"""package veloxrpc

import (
	"bytes"
	"errors"
	"io"
	"strings"
	"testing"
)

func TestVarintAndZigZagRoundTrip(t *testing.T) {
	uvals := []uint64{0, 1, 127, 128, 16384, 1<<32 - 1, ^uint64(0)}
	svals := []int64{0, -1, 1, -2, 2, -1024, 1024, -1 << 40, 1 << 40}
	w := NewWireWriter(128)
	for _, v := range uvals {
		w.WriteUvarint(v)
	}
	for _, v := range svals {
		w.WriteSvarint(v)
	}
	r := NewWireReader(w.Bytes())
	for _, want := range uvals {
		if got, err := r.ReadUvarint(); err != nil || got != want {
			t.Fatalf("ReadUvarint got (%d, %v) want %d", got, err, want)
		}
	}
	for _, want := range svals {
		if got, err := r.ReadSvarint(); err != nil || got != want {
			t.Fatalf("ReadSvarint got (%d, %v) want %d", got, err, want)
		}
	}
	if r.Remaining() != 0 {
		t.Fatalf("expected 0 remaining bytes, got %d", r.Remaining())
	}
}

func TestHeaderBlockRoundTripNonSensitive(t *testing.T) {
	codec := NewCodec(DefaultCodecConfig())
	input := []HeaderField{
		{Name: ":method", Value: "POST"}, {Name: ":path", Value: "/v1/orders"},
		{Name: "X-Tenant-ID", Value: "acme-prod"}, {Name: "x-custom-flag", Value: "enabled"},
	}
	raw, err := codec.EncodeHeaderBlock(input)
	if err != nil {
		t.Fatalf("EncodeHeaderBlock failed: %v", err)
	}
	decoded, err := codec.DecodeHeaderBlock(raw)
	if err != nil || len(decoded) != len(input) || decoded[2].Name != "x-tenant-id" || decoded[3].Name != "x-custom-flag" {
		t.Fatalf("unexpected decoded headers: %+v err=%v", decoded, err)
	}
}

func TestFrameEncodeDecodeRoundTrip(t *testing.T) {
	codec := NewCodec(DefaultCodecConfig())
	frame := &Frame{
		Header:  FrameHeader{Version: ProtocolVersion, Type: FrameRequest, Flags: FlagEndStream | FlagPriority, Priority: 9, StreamID: 42},
		Headers: []HeaderField{{Name: ":method", Value: "GET"}, {Name: ":path", Value: "/healthz"}},
		Payload: []byte("ping-body"),
	}
	wire, err := codec.EncodeFrame(frame)
	if err != nil {
		t.Fatalf("EncodeFrame failed: %v", err)
	}
	got, err := codec.DecodeFrame(wire)
	if err != nil || got.Header.StreamID != 42 || !bytes.Equal(got.Payload, frame.Payload) {
		t.Fatalf("DecodeFrame mismatch: got=%+v err=%v", got, err)
	}
}

type trickleReader struct {
	data        []byte
	step, index int
}

func (tr *trickleReader) Read(p []byte) (int, error) {
	if tr.index >= len(tr.data) {
		return 0, io.EOF
	}
	n := min(tr.step, len(p), len(tr.data)-tr.index)
	copy(p[:n], tr.data[tr.index:tr.index+n])
	tr.index += n
	return n, nil
}

func TestFrameScannerFragmentedReads(t *testing.T) {
	codec := NewCodec(DefaultCodecConfig())
	var wire bytes.Buffer
	for sid := uint32(1); sid <= 3; sid++ {
		raw, err := codec.EncodeFrame(&Frame{
			Header:  FrameHeader{Type: FrameRequest, Flags: FlagEndStream, StreamID: sid},
			Headers: []HeaderField{{Name: ":path", Value: "/item"}},
			Payload: []byte(strings.Repeat("ab", int(sid)*5)),
		})
		if err != nil {
			t.Fatalf("EncodeFrame %d failed: %v", sid, err)
		}
		wire.Write(raw)
	}

	scanner := NewFrameScanner(codec, &trickleReader{data: wire.Bytes(), step: 3})
	for sid := uint32(1); sid <= 3; sid++ {
		f, err := scanner.NextFrame()
		if err != nil || f.Header.StreamID != sid {
			t.Fatalf("NextFrame %d failed: f=%+v err=%v", sid, f, err)
		}
	}
	if _, err := scanner.NextFrame(); !errors.Is(err, io.EOF) {
		t.Fatalf("expected io.EOF, got %v", err)
	}
}

func TestSingleFrameChecksumValidation(t *testing.T) {
	codec := NewCodec(DefaultCodecConfig())
	reasm := NewStreamReassembler(codec)
	payload := []byte("single-frame-checksummed-payload")
	frames, err := EncodeMessageChunks(7, FrameRequest, 1, nil, payload, 1024, true)
	if err != nil || len(frames) != 1 {
		t.Fatalf("expected 1 frame, got %d err=%v", len(frames), err)
	}
	msg, done, err := reasm.PushFrame(frames[0])
	if err != nil || !done || !bytes.Equal(msg.Payload, payload) {
		t.Fatalf("PushFrame failed: done=%v err=%v", done, err)
	}

	badFrames, _ := EncodeMessageChunks(8, FrameRequest, 1, nil, payload, 1024, true)
	badFrames[0].Payload[0] ^= 0xFF
	if _, _, err := reasm.PushFrame(badFrames[0]); !errors.Is(err, ErrChecksumMismatch) {
		t.Fatalf("expected ErrChecksumMismatch, got %v", err)
	}
}

func TestMultiChunkReassemblyWithoutChecksum(t *testing.T) {
	codec := NewCodec(DefaultCodecConfig())
	reasm := NewStreamReassembler(codec)
	payload := []byte(strings.Repeat("velox-chunk-data-", 20))
	frames, err := EncodeMessageChunks(11, FrameRequest, 2, []HeaderField{{Name: ":method", Value: "PUT"}}, payload, 32, false)
	if err != nil || len(frames) < 4 {
		t.Fatalf("expected >=4 chunks, got %d err=%v", len(frames), err)
	}
	var got *ReassembledMessage
	for i, f := range frames {
		msg, done, err := reasm.PushFrame(f)
		if err != nil {
			t.Fatalf("chunk %d failed: %v", i, err)
		}
		if i < len(frames)-1 && done {
			t.Fatalf("premature completion at chunk %d", i)
		}
		if i == len(frames)-1 {
			got = msg
		}
	}
	if got == nil || !bytes.Equal(got.Payload, payload) || got.Chunks != len(frames) {
		t.Fatalf("reassembled payload mismatch")
	}
}

func TestFlowControllerWindowAccounting(t *testing.T) {
	codec := NewCodec(DefaultCodecConfig())
	fc := NewFlowController(1000)
	if err := fc.Consume(1, 600); err != nil || fc.Available(1) != 400 {
		t.Fatalf("Consume failed: avail=%d err=%v", fc.Available(1), err)
	}
	if err := fc.Consume(1, 500); !errors.Is(err, ErrWindowExhausted) {
		t.Fatalf("expected ErrWindowExhausted, got %v", err)
	}
	raw, _ := codec.EncodeWindowUpdate(1, 300)
	f, _ := codec.DecodeFrame(raw)
	if delta, err := DecodeWindowUpdate(f); err != nil || delta != 300 {
		t.Fatalf("DecodeWindowUpdate got %d err=%v", delta, err)
	} else {
		fc.Replenish(1, delta)
	}
	if fc.Available(1) != 700 {
		t.Fatalf("Available=%d want 700", fc.Available(1))
	}
}

func TestExpressionLexerAndParserPrecedence(t *testing.T) {
	eval := NewEvaluator()
	v, err := eval.EvalString("2 + 3 * 4 == 14 && (2 + 3) * 4 == 20", &RequestContext{})
	if err != nil || v.Kind != KindBool || !v.BoolVal {
		t.Fatalf("precedence test failed: val=%v err=%v", v, err)
	}
}

func TestEvaluatorComparisonsAndBuiltins(t *testing.T) {
	eval := NewEvaluator()
	ctx := &RequestContext{
		Method: "POST", Path: "/v2/payments/charge", SourceIP: "10.24.5.19", Tenant: "AcmeCorp",
		Size: 2048, LatencyMs: 120,
		Headers: map[string]string{"x-api-version": "2.4.1", "x-retry-after": "45"},
		Tags:    []string{"pci", "priority"},
	}
	exprs := []string{
		`req.method in ["POST", "PUT"]`,
		`req.path startswith "/v2/" && req.path endswith "/charge"`,
		`req.path matches "/v2/*/charge"`,
		`req.ip cidr "10.24.0.0/16"`,
		`lower(req.tenant) == "acmecorp"`,
		`semver_gte(header("x-api-version"), "2.4.0")`,
		`int(req.headers["x-retry-after"]) == 45`,
		`req.tags contains "pci" && len(req.tags) == 2`,
		`coalesce(req.headers["x-missing"], "fallback") == "fallback"`,
	}
	for _, expr := range exprs {
		val, err := eval.EvalString(expr, ctx)
		if err != nil || val.Kind != KindBool || !val.BoolVal {
			t.Fatalf("expr %q = (%v, %v) want true", expr, val, err)
		}
	}
}

func TestEvaluatorBooleanOperatorsSafeOperands(t *testing.T) {
	eval := NewEvaluator()
	ctx := &RequestContext{Method: "GET", Size: 100, LatencyMs: 500}
	cases := []struct {
		expr string
		want bool
	}{
		{`true && true`, true},
		{`true && false`, false},
		{`false && true`, false},
		{`false || true`, true},
		{`false || false`, false},
		{`!(req.method == "POST") && (req.latency_ms / req.size) == 5`, true},
	}
	for _, tc := range cases {
		val, err := eval.EvalString(tc.expr, ctx)
		if err != nil || val.Kind != KindBool || val.BoolVal != tc.want {
			t.Fatalf("expr %q = (%v, %v) want %v", tc.expr, val, err, tc.want)
		}
	}
}

func TestPolicyEnginePriorityOrdering(t *testing.T) {
	rules := []Rule{
		{ID: "low-allow", Priority: 10, Expression: `req.path startswith "/api"`, Action: ActionAllow, Enabled: true},
		{ID: "high-deny", Priority: 100, Expression: `req.ip cidr "198.51.100.0/24"`, Action: ActionDeny, Enabled: true},
		{ID: "disabled-rule", Priority: 999, Expression: `true`, Action: ActionDeny, Enabled: false},
	}
	engine, err := CompileRules(rules)
	if err != nil || engine.RuleCount() != 2 {
		t.Fatalf("CompileRules failed: count=%d err=%v", engine.RuleCount(), err)
	}
	dec, err := engine.Evaluate(&RequestContext{Path: "/api/v1", SourceIP: "198.51.100.42"})
	if err != nil || dec.Action != ActionDeny || dec.MatchedRuleID != "high-deny" {
		t.Fatalf("unexpected decision: %+v err=%v", dec, err)
	}
}

func TestDispatcherEndToEndAllowAndDeny(t *testing.T) {
	disp, err := NewDispatcher(DefaultCodecConfig(), []Rule{
		{ID: "block-admin-external", Priority: 50, Expression: `req.path startswith "/admin" && !(req.ip cidr "10.0.0.0/8")`, Action: ActionDeny, Enabled: true},
		{ID: "route-v1", Priority: 10, Expression: `req.path startswith "/v1/"`, Action: ActionRoute, Target: "backend-v1", Enabled: true},
	})
	if err != nil {
		t.Fatalf("NewDispatcher failed: %v", err)
	}
	reqWire, err := disp.Codec().EncodeFrame(&Frame{
		Header:  FrameHeader{Type: FrameRequest, Flags: FlagEndStream, StreamID: 1},
		Headers: []HeaderField{{Name: ":method", Value: "POST"}, {Name: ":path", Value: "/v1/events"}, {Name: "x-forwarded-for", Value: "203.0.113.5"}},
		Payload: []byte(`{"ok":true}`),
	})
	if err != nil {
		t.Fatalf("EncodeFrame failed: %v", err)
	}
	results, err := disp.ProcessWireBytes(reqWire)
	if err != nil || len(results) != 1 || results[0].Decision.Action != ActionRoute || results[0].Decision.Target != "backend-v1" {
		t.Fatalf("ProcessWireBytes mismatch: results=%+v err=%v", results, err)
	}
}
"""

FILES: dict[str, str] = {
    "go.mod": GO_MOD,
    "types.go": TYPES_GO,
    "codec.go": CODEC_GO,
    "evaluator.go": EVALUATOR_GO,
    "dispatcher.go": DISPATCHER_GO,
    "veloxrpc_test.go": VELOXRPC_TEST_GO,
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
