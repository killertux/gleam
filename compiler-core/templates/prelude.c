/*
 * Gleam C runtime prelude — implementation.
 * See prelude.h for the ABI documentation.
 *
 * Built and linked alongside generated module `.c` files. Depends on libgc
 * (Boehm-Demers-Weiser conservative collector). Link with -lgc.
 */

#include "prelude.h"

#include <gc.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* ---------------------------------------------------------------------------
 * Primitives
 * ------------------------------------------------------------------------ */

const gleam_nil_t gleam_nil = {0};

/* ---------------------------------------------------------------------------
 * Allocator
 * ------------------------------------------------------------------------ */

void gleam_init(void) {
    GC_INIT();
}

void *gleam_alloc(size_t bytes) {
    void *p = GC_MALLOC(bytes);
    if (!p) {
        fputs("gleam: out of memory\n", stderr);
        abort();
    }
    return p;
}

void *gleam_alloc_atomic(size_t bytes) {
    void *p = GC_MALLOC_ATOMIC(bytes);
    if (!p) {
        fputs("gleam: out of memory\n", stderr);
        abort();
    }
    /* GC_MALLOC_ATOMIC is not guaranteed to zero memory. */
    memset(p, 0, bytes);
    return p;
}

/* ---------------------------------------------------------------------------
 * Strings
 *
 * Byte buffers live in atomic GC memory (no pointers to scan). The
 * gleam_string_t struct itself is a value type passed by value.
 * ------------------------------------------------------------------------ */

static gleam_string_t string_from_bytes(const uint8_t *src, size_t len) {
    if (len == 0) {
        return (gleam_string_t){ .len = 0, .bytes = (const uint8_t *)"" };
    }
    uint8_t *buf = (uint8_t *)gleam_alloc_atomic(len);
    memcpy(buf, src, len);
    return (gleam_string_t){ .len = len, .bytes = buf };
}

gleam_string_t gleam_string_concat(gleam_string_t a, gleam_string_t b) {
    if (a.len == 0) return b;
    if (b.len == 0) return a;
    size_t total = a.len + b.len;
    uint8_t *buf = (uint8_t *)gleam_alloc_atomic(total);
    memcpy(buf, a.bytes, a.len);
    memcpy(buf + a.len, b.bytes, b.len);
    return (gleam_string_t){ .len = total, .bytes = buf };
}

bool gleam_string_eq(gleam_string_t a, gleam_string_t b) {
    return a.len == b.len && memcmp(a.bytes, b.bytes, a.len) == 0;
}

gleam_int_t gleam_string_compare(gleam_string_t a, gleam_string_t b) {
    size_t min_len = a.len < b.len ? a.len : b.len;
    int cmp = memcmp(a.bytes, b.bytes, min_len);
    if (cmp != 0) return cmp < 0 ? -1 : 1;
    if (a.len == b.len) return 0;
    return a.len < b.len ? -1 : 1;
}

gleam_int_t gleam_string_byte_size(gleam_string_t s) {
    return (gleam_int_t)s.len;
}

gleam_string_t gleam_int_to_string(gleam_int_t n) {
    char buf[32];
    int written = snprintf(buf, sizeof(buf), "%lld", (long long)n);
    if (written < 0) written = 0;
    return string_from_bytes((const uint8_t *)buf, (size_t)written);
}

gleam_string_t gleam_float_to_string(gleam_float_t f) {
    char buf[64];
    int written = snprintf(buf, sizeof(buf), "%g", f);
    if (written < 0) written = 0;
    return string_from_bytes((const uint8_t *)buf, (size_t)written);
}

gleam_string_t gleam_bool_to_string(gleam_bool_t b) {
    return b ? GLEAM_STRING_LITERAL("True") : GLEAM_STRING_LITERAL("False");
}

/* ---------------------------------------------------------------------------
 * Bit arrays
 * ------------------------------------------------------------------------ */

gleam_bitarray_t gleam_bitarray_new(const uint8_t *bytes, size_t len) {
    uint8_t *buf = (uint8_t *)gleam_alloc_atomic(len == 0 ? 1 : len);
    if (len > 0) memcpy(buf, bytes, len);
    return (gleam_bitarray_t){
        .bit_size = len * 8,
        .bit_offset = 0,
        .byte_size = len,
        .raw_buffer = buf,
    };
}

gleam_bitarray_t gleam_bitarray_concat(gleam_bitarray_t a, gleam_bitarray_t b) {
    /* v1 only handles byte-aligned concatenation. Bit-level alignment will be
     * handled when the codegen emits non-byte segments. */
    if ((a.bit_size % 8) != 0 || (b.bit_size % 8) != 0 ||
        (a.bit_offset % 8) != 0 || (b.bit_offset % 8) != 0) {
        gleam_unreachable("bitarray concat with sub-byte alignment (TODO)");
    }
    size_t a_bytes = a.bit_size / 8;
    size_t b_bytes = b.bit_size / 8;
    size_t total = a_bytes + b_bytes;
    uint8_t *buf = (uint8_t *)gleam_alloc_atomic(total == 0 ? 1 : total);
    memcpy(buf, a.raw_buffer + (a.bit_offset / 8), a_bytes);
    memcpy(buf + a_bytes, b.raw_buffer + (b.bit_offset / 8), b_bytes);
    return (gleam_bitarray_t){
        .bit_size = total * 8,
        .bit_offset = 0,
        .byte_size = total,
        .raw_buffer = buf,
    };
}

gleam_bitarray_t gleam_bitarray_slice(gleam_bitarray_t b, size_t bit_offset,
                                      size_t bit_size) {
    return (gleam_bitarray_t){
        .bit_size = bit_size,
        .bit_offset = b.bit_offset + bit_offset,
        .byte_size = b.byte_size,
        .raw_buffer = b.raw_buffer,
    };
}

bool gleam_bitarray_eq(gleam_bitarray_t a, gleam_bitarray_t b) {
    if (a.bit_size != b.bit_size) return false;
    if ((a.bit_offset % 8) != 0 || (b.bit_offset % 8) != 0 ||
        (a.bit_size % 8) != 0) {
        gleam_unreachable("bitarray eq with sub-byte alignment (TODO)");
    }
    return memcmp(a.raw_buffer + (a.bit_offset / 8),
                  b.raw_buffer + (b.bit_offset / 8),
                  a.bit_size / 8) == 0;
}

/* ---------------------------------------------------------------------------
 * Panics
 * ------------------------------------------------------------------------ */

void gleam_panic(gleam_string_t msg) {
    fputs("gleam panic: ", stderr);
    fwrite(msg.bytes, 1, msg.len, stderr);
    fputc('\n', stderr);
    abort();
}

void gleam_unreachable(const char *site) {
    fprintf(stderr, "gleam unreachable: %s\n", site);
    abort();
}

/* ---------------------------------------------------------------------------
 * I/O
 * ------------------------------------------------------------------------ */

void gleam_io_print(gleam_string_t s) {
    fwrite(s.bytes, 1, s.len, stdout);
}

void gleam_io_println(gleam_string_t s) {
    fwrite(s.bytes, 1, s.len, stdout);
    fputc('\n', stdout);
}

void gleam_io_print_error(gleam_string_t s) {
    fwrite(s.bytes, 1, s.len, stderr);
}
