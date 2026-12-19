#!/usr/bin/env python3
"""Setup script for HO31_c_multifile_ringbuf_wal."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

BASE_FILES: dict[str, str] = {
    ".gitignore": """build/
*.o
test_wal
""",
    "Makefile": """CC := gcc
CFLAGS := -std=c11 -Wall -Wextra -Werror -O2 -Iinclude

SRCS := src/crc32.c src/ringbuf.c src/wal.c

.PHONY: test clean

test: test_wal
\t./test_wal

test_wal: $(SRCS) tests/test_wal.c include/wal_types.h include/crc32.h include/ringbuf.h include/wal.h
\t$(CC) $(CFLAGS) $(SRCS) tests/test_wal.c -o test_wal

clean:
\trm -f test_wal
""",
    "README.md": """# walring

Strict C11 CRC32-framed write-ahead log and byte ring buffer library.
""",
    "include/wal_types.h": """#ifndef WAL_TYPES_H
#define WAL_TYPES_H

#include <stddef.h>
#include <stdint.h>

#define WAL_MAGIC 0x57414C31u /* "WAL1" */
#define WAL_HEADER_SIZE 12u

typedef struct {
    uint8_t *buf;
    size_t cap;
    size_t head;
    size_t used;
} wal_ring_t;

typedef enum {
    WAL_OK = 0,
    WAL_ERR_ARG = -1,
    WAL_ERR_SPACE = -2,
    WAL_ERR_CORRUPT = -3,
    WAL_ERR_TRUNCATED = -4
} wal_status_t;

typedef void (*wal_record_cb)(const uint8_t *payload, size_t len, void *ctx);

#endif
""",
    "include/crc32.h": """#ifndef WAL_CRC32_H
#define WAL_CRC32_H

#include <stddef.h>
#include <stdint.h>

uint32_t crc32_compute(const uint8_t *data, size_t len);

#endif
""",
    "include/ringbuf.h": """#ifndef WAL_RINGBUF_H
#define WAL_RINGBUF_H

#include "wal_types.h"

int rb_init(wal_ring_t *rb, uint8_t *storage, size_t cap);
size_t rb_used(const wal_ring_t *rb);
size_t rb_free(const wal_ring_t *rb);
size_t rb_write(wal_ring_t *rb, const uint8_t *src, size_t len);
size_t rb_read(wal_ring_t *rb, uint8_t *dst, size_t len);

#endif
""",
    "include/wal.h": """#ifndef WAL_H
#define WAL_H

#include "wal_types.h"

wal_status_t wal_encode_frame(
    const uint8_t *payload,
    size_t len,
    uint8_t *out_buf,
    size_t out_cap,
    size_t *out_written
);

wal_status_t wal_replay(
    const uint8_t *data,
    size_t data_len,
    wal_record_cb cb,
    void *ctx,
    size_t *out_valid_bytes,
    size_t *out_records
);

#endif
""",
    "src/crc32.c": """#include "crc32.h"

uint32_t crc32_compute(const uint8_t *data, size_t len) {
    uint32_t crc = 0xFFFFFFFFu;
    if (data == NULL && len > 0) {
        return 0;
    }
    for (size_t i = 0; i < len; i++) {
        crc ^= (uint32_t)data[i];
        for (int bit = 0; bit < 8; bit++) {
            if (crc & 1u) {
                crc = (crc >> 1) ^ 0xEDB88320u;
            } else {
                crc >>= 1;
            }
        }
    }
    /* BUG: missing final XOR with 0xFFFFFFFFu */
    return crc;
}
""",
    "src/ringbuf.c": """#include "ringbuf.h"

int rb_init(wal_ring_t *rb, uint8_t *storage, size_t cap) {
    if (!rb || !storage || cap == 0) {
        return WAL_ERR_ARG;
    }
    rb->buf = storage;
    rb->cap = cap;
    rb->head = 0;
    rb->used = 0;
    return WAL_OK;
}

size_t rb_used(const wal_ring_t *rb) {
    return rb ? rb->used : 0;
}

size_t rb_free(const wal_ring_t *rb) {
    if (!rb || rb->used >= rb->cap) {
        return 0;
    }
    return rb->cap - rb->used;
}

size_t rb_write(wal_ring_t *rb, const uint8_t *src, size_t len) {
    if (!rb || !src || len == 0) {
        return 0;
    }
    /* BUG: silently truncates and allows overwriting unread data instead of all-or-nothing */
    size_t tail = (rb->head + rb->used) % rb->cap;
    for (size_t i = 0; i < len; i++) {
        rb->buf[(tail + i) % rb->cap] = src[i];
    }
    rb->used = (rb->used + len > rb->cap) ? rb->cap : (rb->used + len);
    return len;
}

size_t rb_read(wal_ring_t *rb, uint8_t *dst, size_t len) {
    if (!rb || !dst || len == 0 || rb->used == 0) {
        return 0;
    }
    size_t to_read = (len < rb->used) ? len : rb->used;
    for (size_t i = 0; i < to_read; i++) {
        dst[i] = rb->buf[(rb->head + i) % rb->cap];
    }
    rb->head = (rb->head + to_read) % rb->cap;
    rb->used -= to_read;
    return to_read;
}
""",
    "src/wal.c": """#include "wal.h"

#include <string.h>

#include "crc32.h"

static void write_le32(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)(v & 0xFFu);
    p[1] = (uint8_t)((v >> 8) & 0xFFu);
    p[2] = (uint8_t)((v >> 16) & 0xFFu);
    p[3] = (uint8_t)((v >> 24) & 0xFFu);
}

static uint32_t read_le32(const uint8_t *p) {
    return ((uint32_t)p[0]) |
           ((uint32_t)p[1] << 8) |
           ((uint32_t)p[2] << 16) |
           ((uint32_t)p[3] << 24);
}

wal_status_t wal_encode_frame(
    const uint8_t *payload,
    size_t len,
    uint8_t *out_buf,
    size_t out_cap,
    size_t *out_written
) {
    if (!out_buf || !out_written || (!payload && len > 0)) {
        return WAL_ERR_ARG;
    }
    if (len > (size_t)UINT32_MAX || out_cap < WAL_HEADER_SIZE + len) {
        return WAL_ERR_SPACE;
    }
    uint32_t crc = crc32_compute(payload, len);
    write_le32(out_buf, WAL_MAGIC);
    /* BUG: writes length big-endian instead of little-endian */
    out_buf[4] = (uint8_t)((len >> 24) & 0xFFu);
    out_buf[5] = (uint8_t)((len >> 16) & 0xFFu);
    out_buf[6] = (uint8_t)((len >> 8) & 0xFFu);
    out_buf[7] = (uint8_t)(len & 0xFFu);
    write_le32(out_buf + 8, crc);
    if (len > 0) {
        memcpy(out_buf + WAL_HEADER_SIZE, payload, len);
    }
    *out_written = WAL_HEADER_SIZE + len;
    return WAL_OK;
}

wal_status_t wal_replay(
    const uint8_t *data,
    size_t data_len,
    wal_record_cb cb,
    void *ctx,
    size_t *out_valid_bytes,
    size_t *out_records
) {
    if ((!data && data_len > 0) || !out_valid_bytes || !out_records) {
        return WAL_ERR_ARG;
    }
    size_t offset = 0;
    size_t records = 0;
    while (offset < data_len) {
        if (data_len - offset < WAL_HEADER_SIZE) {
            *out_valid_bytes = offset;
            *out_records = records;
            return WAL_ERR_TRUNCATED;
        }
        uint32_t magic = read_le32(data + offset);
        uint32_t payload_len = read_le32(data + offset + 4);
        uint32_t expected_crc = read_le32(data + offset + 8);
        /* BUG: fails to check WAL_MAGIC */
        (void)magic;
        if (data_len - (offset + WAL_HEADER_SIZE) < (size_t)payload_len) {
            *out_valid_bytes = offset;
            *out_records = records;
            return WAL_ERR_TRUNCATED;
        }
        const uint8_t *payload = data + offset + WAL_HEADER_SIZE;
        uint32_t actual_crc = crc32_compute(payload, payload_len);
        if (actual_crc != expected_crc) {
            /* BUG: reports total data_len instead of offset where corruption began */
            *out_valid_bytes = data_len;
            *out_records = records;
            return WAL_ERR_CORRUPT;
        }
        if (cb) {
            cb(payload, payload_len, ctx);
        }
        offset += WAL_HEADER_SIZE + (size_t)payload_len;
        records++;
    }
    *out_valid_bytes = offset;
    *out_records = records;
    return WAL_OK;
}
""",
    "tests/test_wal.c": """#include <stdio.h>
#include <string.h>

#include "crc32.h"
#include "ringbuf.h"
#include "wal.h"

static int g_passed = 0;
static int g_failed = 0;

#define CHECK(cond, msg) do { \\
    if (!(cond)) { \\
        printf("FAIL: %s\\n", msg); \\
        return 0; \\
    } \\
    return 1; \\
} while (0)

#define RUN_TEST(fn) do { \\
    if (fn()) { \\
        g_passed++; \\
    } else { \\
        g_failed++; \\
    } \\
} while (0)

typedef struct {
    size_t count;
    size_t total_len;
    char last[64];
} replay_ctx_t;

static void record_cb(const uint8_t *payload, size_t len, void *ctx) {
    replay_ctx_t *rc = (replay_ctx_t *)ctx;
    rc->count++;
    rc->total_len += len;
    if (len < sizeof(rc->last)) {
        memcpy(rc->last, payload, len);
        rc->last[len] = '\\0';
    }
}

static int test_crc32_standard_vector(void) {
    const uint8_t *msg = (const uint8_t *)"123456789";
    uint32_t crc = crc32_compute(msg, 9);
    CHECK(crc == 0xCBF43926u, "crc32 of 123456789 must be 0xCBF43926");
}

static int test_crc32_empty(void) {
    CHECK(crc32_compute((const uint8_t *)"", 0) == 0x00000000u, "crc32 of empty must be 0");
}

static int test_ringbuf_basic_fifo(void) {
    uint8_t storage[8];
    wal_ring_t rb;
    rb_init(&rb, storage, sizeof(storage));
    const uint8_t in[4] = {1, 2, 3, 4};
    uint8_t out[4] = {0};
    if (rb_write(&rb, in, 4) != 4) return 0;
    if (rb_read(&rb, out, 4) != 4) return 0;
    CHECK(memcmp(in, out, 4) == 0 && rb_used(&rb) == 0, "basic FIFO failed");
}

static int test_ringbuf_atomic_overflow_reject(void) {
    uint8_t storage[6];
    wal_ring_t rb;
    rb_init(&rb, storage, sizeof(storage));
    const uint8_t a[4] = {'a', 'b', 'c', 'd'};
    const uint8_t b[3] = {'x', 'y', 'z'};
    uint8_t out[4] = {0};
    if (rb_write(&rb, a, 4) != 4) return 0;
    if (rb_write(&rb, b, 3) != 0) {
        printf("FAIL: rb_write must reject overflow atomically\\n");
        return 0;
    }
    if (rb_used(&rb) != 4) return 0;
    rb_read(&rb, out, 4);
    CHECK(memcmp(out, a, 4) == 0, "overflow mutated existing ringbuf bytes");
}

static int test_ringbuf_wraparound(void) {
    uint8_t storage[6];
    wal_ring_t rb;
    rb_init(&rb, storage, sizeof(storage));
    const uint8_t a[4] = {10, 20, 30, 40};
    const uint8_t b[4] = {50, 60, 70, 80};
    uint8_t tmp[4] = {0};
    rb_write(&rb, a, 4);
    rb_read(&rb, tmp, 4);
    if (rb_write(&rb, b, 4) != 4) return 0;
    memset(tmp, 0, sizeof(tmp));
    if (rb_read(&rb, tmp, 4) != 4) return 0;
    CHECK(memcmp(tmp, b, 4) == 0, "wraparound data mismatch");
}

static int test_wal_encode_and_replay_ok(void) {
    uint8_t buf[128];
    size_t w1 = 0, w2 = 0, valid = 0, recs = 0;
    const uint8_t p1[] = "hello";
    const uint8_t p2[] = "world!";
    if (wal_encode_frame(p1, 5, buf, sizeof(buf), &w1) != WAL_OK) return 0;
    if (wal_encode_frame(p2, 6, buf + w1, sizeof(buf) - w1, &w2) != WAL_OK) return 0;
    replay_ctx_t ctx = {0, 0, {0}};
    wal_status_t st = wal_replay(buf, w1 + w2, record_cb, &ctx, &valid, &recs);
    CHECK(st == WAL_OK && valid == w1 + w2 && recs == 2 && strcmp(ctx.last, "world!") == 0,
          "wal encode/replay roundtrip failed");
}

static int test_wal_rejects_bad_magic(void) {
    uint8_t buf[64];
    size_t w1 = 0, valid = 0, recs = 0;
    wal_encode_frame((const uint8_t *)"ok", 2, buf, sizeof(buf), &w1);
    buf[0] ^= 0xFFu;
    wal_status_t st = wal_replay(buf, w1, NULL, NULL, &valid, &recs);
    CHECK(st == WAL_ERR_CORRUPT && valid == 0 && recs == 0, "bad magic must fail at offset 0");
}

static int test_wal_corrupt_tail_reports_offset(void) {
    uint8_t buf[128];
    size_t w1 = 0, w2 = 0, valid = 0, recs = 0;
    wal_encode_frame((const uint8_t *)"first", 5, buf, sizeof(buf), &w1);
    wal_encode_frame((const uint8_t *)"second", 6, buf + w1, sizeof(buf) - w1, &w2);
    buf[w1 + WAL_HEADER_SIZE] ^= 0x01u;
    replay_ctx_t ctx = {0, 0, {0}};
    wal_status_t st = wal_replay(buf, w1 + w2, record_cb, &ctx, &valid, &recs);
    CHECK(st == WAL_ERR_CORRUPT && valid == w1 && recs == 1,
          "corrupt tail must stop at exact frame offset");
}

int main(void) {
    RUN_TEST(test_crc32_standard_vector);
    RUN_TEST(test_crc32_empty);
    RUN_TEST(test_ringbuf_basic_fifo);
    RUN_TEST(test_ringbuf_atomic_overflow_reject);
    RUN_TEST(test_ringbuf_wraparound);
    RUN_TEST(test_wal_encode_and_replay_ok);
    RUN_TEST(test_wal_rejects_bad_magic);
    RUN_TEST(test_wal_corrupt_tail_reports_offset);
    printf("SUMMARY: passed=%d failed=%d\\n", g_passed, g_failed);
    return g_failed == 0 ? 0 : 1;
}
""",
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel, content in BASE_FILES.items():
        target = workspace / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@example.com"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "baseline"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
