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

bool gleam_string_starts_with(gleam_string_t s, gleam_string_t prefix) {
    return s.len >= prefix.len
        && (prefix.len == 0 || memcmp(s.bytes, prefix.bytes, prefix.len) == 0);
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

gleam_bitarray_t gleam_bitarray_from_int_be(gleam_int_t value, size_t byte_size) {
    if (byte_size == 0) {
        return gleam_bitarray_new(NULL, 0);
    }
    uint8_t *buf = (uint8_t *)gleam_alloc_atomic(byte_size);
    uint64_t bits = (uint64_t)value;
    for (size_t i = 0; i < byte_size; i++) {
        buf[byte_size - 1 - i] = (uint8_t)(bits & 0xFF);
        bits >>= 8;
    }
    return (gleam_bitarray_t){
        .bit_size = byte_size * 8,
        .bit_offset = 0,
        .byte_size = byte_size,
        .raw_buffer = buf,
    };
}

gleam_bitarray_t gleam_bitarray_from_int_le(gleam_int_t value, size_t byte_size) {
    if (byte_size == 0) {
        return gleam_bitarray_new(NULL, 0);
    }
    uint8_t *buf = (uint8_t *)gleam_alloc_atomic(byte_size);
    uint64_t bits = (uint64_t)value;
    for (size_t i = 0; i < byte_size; i++) {
        buf[i] = (uint8_t)(bits & 0xFF);
        bits >>= 8;
    }
    return (gleam_bitarray_t){
        .bit_size = byte_size * 8,
        .bit_offset = 0,
        .byte_size = byte_size,
        .raw_buffer = buf,
    };
}

/* Read a single bit from a bit array at the given absolute bit
 * position (relative to `raw_buffer`'s start). Bits are numbered
 * MSB-first within each byte: bit 0 is the high bit of byte 0,
 * matching Erlang's bit-syntax convention and Gleam's `<<n:k>>`
 * semantics. */
static inline uint8_t gleam_bitarray__bit_at(const gleam_bitarray_t *b,
                                              size_t bit_pos) {
    size_t byte_idx = bit_pos / 8;
    size_t shift = 7 - (bit_pos % 8);
    return (b->raw_buffer[byte_idx] >> shift) & 1;
}

/* Set a single bit in `buf` at the given absolute position
 * (MSB-first within each byte). Caller must have zero-initialised
 * the underlying byte first. */
static inline void gleam_bitarray__set_bit(uint8_t *buf, size_t bit_pos,
                                           uint8_t value) {
    size_t byte_idx = bit_pos / 8;
    size_t shift = 7 - (bit_pos % 8);
    buf[byte_idx] |= (uint8_t)((value & 1) << shift);
}

/* Bit-level int write at arbitrary bit_size (1-64). The result has
 * `bit_size` bits, `byte_size = ceil(bit_size/8)`, and `bit_offset
 * = 0`. The low `bit_size` bits of `value` are written MSB-first
 * starting at bit 0 of `raw_buffer`; trailing bits in the final
 * byte are zeroed. */
gleam_bitarray_t gleam_bitarray_from_int_be_bits(gleam_int_t value, size_t bit_size) {
    if (bit_size > 64) {
        gleam_unreachable("variable-size int segment > 64 bits");
    }
    if (bit_size == 0) {
        return gleam_bitarray_new(NULL, 0);
    }
    if (bit_size % 8 == 0) {
        return gleam_bitarray_from_int_be(value, bit_size / 8);
    }
    /* Sub-byte path. */
    size_t byte_size = (bit_size + 7) / 8;
    uint8_t *buf = (uint8_t *)gleam_alloc_atomic(byte_size);
    memset(buf, 0, byte_size);
    uint64_t bits = (uint64_t)value;
    /* Mask off bits above `bit_size` so we write exactly the low
     * `bit_size` bits of the value. */
    if (bit_size < 64) {
        bits &= (((uint64_t)1 << bit_size) - 1);
    }
    for (size_t i = 0; i < bit_size; i++) {
        /* MSB-first: bit i of the output is bit (bit_size-1-i) of
         * `bits`. */
        uint8_t bit = (uint8_t)((bits >> (bit_size - 1 - i)) & 1);
        gleam_bitarray__set_bit(buf, i, bit);
    }
    return (gleam_bitarray_t){
        .bit_size = bit_size,
        .bit_offset = 0,
        .byte_size = byte_size,
        .raw_buffer = buf,
    };
}

gleam_bitarray_t gleam_bitarray_from_int_le_bits(gleam_int_t value, size_t bit_size) {
    /* Little-endian has no portable meaning for sub-byte sizes;
     * the byte-order swap is only well-defined when the value
     * occupies an integral number of bytes. */
    if (bit_size % 8 != 0) {
        gleam_unreachable("little-endian int segment requires byte-aligned size");
    }
    return gleam_bitarray_from_int_le(value, bit_size / 8);
}

gleam_bitarray_t gleam_bitarray_from_int_native_bits(gleam_int_t value, size_t bit_size) {
    if (bit_size % 8 != 0) {
        gleam_unreachable("native-endian int segment requires byte-aligned size");
    }
    return gleam_bitarray_from_int_native(value, bit_size / 8);
}

gleam_bitarray_t gleam_bitarray_from_int_native(gleam_int_t value, size_t byte_size) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    return gleam_bitarray_from_int_be(value, byte_size);
#else
    return gleam_bitarray_from_int_le(value, byte_size);
#endif
}

/* Internal: write `byte_size` bytes representing `value` (as a float
 * or double) into `buf`, byte-swapping if `little_endian` disagrees
 * with the host. Caller has already validated `byte_size` ∈ {4, 8}. */
/* Forward declarations used by the half-precision encoder below;
 * the full definitions live further down with the rest of the
 * UTF helpers. */
static void gleam_write_u16(uint8_t *buf, uint16_t v, bool little_endian);

/* IEEE-754 binary16 (half-precision) encoding from a `double`.
 * Handles overflow → ±inf, underflow → ±0 (flush-to-zero), and
 * inf/NaN. Subnormals on the half-precision side are flushed to
 * zero — matches the conservative end of common implementations. */
static uint16_t gleam_double_to_half(double value) {
    /* Round to float first so we can read sign/exp/mantissa
     * out of an IEEE-754 binary32 word. */
    float f = (float)value;
    uint32_t bits;
    memcpy(&bits, &f, 4);
    uint32_t sign = (bits >> 31) & 0x1u;
    int32_t exp = (int32_t)((bits >> 23) & 0xFFu) - 127;
    uint32_t mantissa = bits & 0x7FFFFFu;
    if (exp == 128) { /* inf or nan */
        uint32_t half_mant = mantissa ? 0x200u : 0u;
        return (uint16_t)((sign << 15) | (0x1Fu << 10) | half_mant);
    }
    if (exp > 15) { /* overflow */
        return (uint16_t)((sign << 15) | (0x1Fu << 10));
    }
    if (exp < -14) { /* underflow → ±0 */
        return (uint16_t)(sign << 15);
    }
    uint32_t half_exp = (uint32_t)(exp + 15) & 0x1Fu;
    uint32_t half_mant = mantissa >> 13;
    return (uint16_t)((sign << 15) | (half_exp << 10) | half_mant);
}

static void gleam_bitarray__write_float_bytes(uint8_t *buf, gleam_float_t value,
                                              size_t byte_size,
                                              bool little_endian) {
    if (byte_size == 2) {
        uint16_t h = gleam_double_to_half((double)value);
        gleam_write_u16(buf, h, little_endian);
        return;
    }
    if (byte_size == 4) {
        float f = (float)value;
        memcpy(buf, &f, 4);
    } else {
        double d = (double)value;
        memcpy(buf, &d, 8);
    }
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    bool host_little = false;
#else
    bool host_little = true;
#endif
    if (host_little != little_endian) {
        for (size_t i = 0, j = byte_size - 1; i < j; i++, j--) {
            uint8_t tmp = buf[i];
            buf[i] = buf[j];
            buf[j] = tmp;
        }
    }
}

gleam_bitarray_t gleam_bitarray_from_float_be(gleam_float_t value, size_t byte_size) {
    if (byte_size != 2 && byte_size != 4 && byte_size != 8) {
        gleam_unreachable("float bit-array segment must be 16, 32, or 64 bits");
    }
    uint8_t *buf = (uint8_t *)gleam_alloc_atomic(byte_size);
    gleam_bitarray__write_float_bytes(buf, value, byte_size, /* little_endian = */ false);
    return (gleam_bitarray_t){
        .bit_size = byte_size * 8,
        .bit_offset = 0,
        .byte_size = byte_size,
        .raw_buffer = buf,
    };
}

gleam_bitarray_t gleam_bitarray_from_float_le(gleam_float_t value, size_t byte_size) {
    if (byte_size != 2 && byte_size != 4 && byte_size != 8) {
        gleam_unreachable("float bit-array segment must be 16, 32, or 64 bits");
    }
    uint8_t *buf = (uint8_t *)gleam_alloc_atomic(byte_size);
    gleam_bitarray__write_float_bytes(buf, value, byte_size, /* little_endian = */ true);
    return (gleam_bitarray_t){
        .bit_size = byte_size * 8,
        .bit_offset = 0,
        .byte_size = byte_size,
        .raw_buffer = buf,
    };
}

gleam_bitarray_t gleam_bitarray_from_float_be_bits(gleam_float_t value, size_t bit_size) {
    if (bit_size != 32 && bit_size != 64) {
        gleam_unreachable("variable-size float segment must be 32 or 64 bits");
    }
    return gleam_bitarray_from_float_be(value, bit_size / 8);
}

gleam_bitarray_t gleam_bitarray_from_float_le_bits(gleam_float_t value, size_t bit_size) {
    if (bit_size != 32 && bit_size != 64) {
        gleam_unreachable("variable-size float segment must be 32 or 64 bits");
    }
    return gleam_bitarray_from_float_le(value, bit_size / 8);
}

gleam_bitarray_t gleam_bitarray_from_float_native_bits(gleam_float_t value, size_t bit_size) {
    if (bit_size != 32 && bit_size != 64) {
        gleam_unreachable("variable-size float segment must be 32 or 64 bits");
    }
    return gleam_bitarray_from_float_native(value, bit_size / 8);
}

gleam_bitarray_t gleam_bitarray_from_float_native(gleam_float_t value, size_t byte_size) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    return gleam_bitarray_from_float_be(value, byte_size);
#else
    return gleam_bitarray_from_float_le(value, byte_size);
#endif
}

gleam_bitarray_t gleam_bitarray_from_string(gleam_string_t s) {
    return gleam_bitarray_new(s.bytes, s.len);
}

/* Decode the codepoint starting at `bytes[pos]`. Returns the number
 * of bytes consumed and writes the codepoint to `*cp_out`. Caller
 * has already validated that the input is well-formed UTF-8. */
static size_t gleam_utf8_decode_one(const uint8_t *bytes, size_t pos,
                                    uint32_t *cp_out) {
    uint8_t c = bytes[pos];
    if (c < 0x80) {
        *cp_out = c;
        return 1;
    }
    if ((c & 0xE0) == 0xC0) {
        *cp_out = (uint32_t)(c & 0x1F) << 6
                | (uint32_t)(bytes[pos + 1] & 0x3F);
        return 2;
    }
    if ((c & 0xF0) == 0xE0) {
        *cp_out = (uint32_t)(c & 0x0F) << 12
                | (uint32_t)(bytes[pos + 1] & 0x3F) << 6
                | (uint32_t)(bytes[pos + 2] & 0x3F);
        return 3;
    }
    *cp_out = (uint32_t)(c & 0x07) << 18
            | (uint32_t)(bytes[pos + 1] & 0x3F) << 12
            | (uint32_t)(bytes[pos + 2] & 0x3F) << 6
            | (uint32_t)(bytes[pos + 3] & 0x3F);
    return 4;
}

/* Count codepoints in a UTF-8 string and the number of UTF-16 code
 * units the string would expand into (1 per BMP codepoint, 2 per
 * supplementary). */
static void gleam_utf16_sizes(gleam_string_t s, size_t *cp_count_out,
                              size_t *utf16_units_out) {
    size_t cps = 0, units = 0;
    for (size_t i = 0; i < s.len;) {
        uint32_t cp;
        i += gleam_utf8_decode_one(s.bytes, i, &cp);
        cps += 1;
        units += (cp >= 0x10000) ? 2 : 1;
    }
    *cp_count_out = cps;
    *utf16_units_out = units;
}

static void gleam_write_u16(uint8_t *buf, uint16_t v, bool little_endian) {
    if (little_endian) {
        buf[0] = (uint8_t)(v & 0xFF);
        buf[1] = (uint8_t)((v >> 8) & 0xFF);
    } else {
        buf[0] = (uint8_t)((v >> 8) & 0xFF);
        buf[1] = (uint8_t)(v & 0xFF);
    }
}

static void gleam_write_u32(uint8_t *buf, uint32_t v, bool little_endian) {
    if (little_endian) {
        buf[0] = (uint8_t)(v & 0xFF);
        buf[1] = (uint8_t)((v >> 8) & 0xFF);
        buf[2] = (uint8_t)((v >> 16) & 0xFF);
        buf[3] = (uint8_t)((v >> 24) & 0xFF);
    } else {
        buf[0] = (uint8_t)((v >> 24) & 0xFF);
        buf[1] = (uint8_t)((v >> 16) & 0xFF);
        buf[2] = (uint8_t)((v >> 8) & 0xFF);
        buf[3] = (uint8_t)(v & 0xFF);
    }
}

static gleam_bitarray_t gleam_bitarray_from_string_utf16(gleam_string_t s,
                                                        bool little_endian) {
    size_t cps, units;
    gleam_utf16_sizes(s, &cps, &units);
    size_t byte_size = units * 2;
    uint8_t *buf = (uint8_t *)gleam_alloc_atomic(byte_size == 0 ? 1 : byte_size);
    size_t out = 0;
    for (size_t i = 0; i < s.len;) {
        uint32_t cp;
        i += gleam_utf8_decode_one(s.bytes, i, &cp);
        if (cp < 0x10000) {
            gleam_write_u16(buf + out, (uint16_t)cp, little_endian);
            out += 2;
        } else {
            uint32_t adjusted = cp - 0x10000;
            uint16_t high = (uint16_t)(0xD800 | (adjusted >> 10));
            uint16_t low = (uint16_t)(0xDC00 | (adjusted & 0x3FF));
            gleam_write_u16(buf + out, high, little_endian);
            gleam_write_u16(buf + out + 2, low, little_endian);
            out += 4;
        }
    }
    return (gleam_bitarray_t){
        .bit_size = byte_size * 8,
        .bit_offset = 0,
        .byte_size = byte_size,
        .raw_buffer = buf,
    };
}

gleam_bitarray_t gleam_bitarray_from_string_utf16_be(gleam_string_t s) {
    return gleam_bitarray_from_string_utf16(s, /* little_endian = */ false);
}

gleam_bitarray_t gleam_bitarray_from_string_utf16_le(gleam_string_t s) {
    return gleam_bitarray_from_string_utf16(s, /* little_endian = */ true);
}

gleam_bitarray_t gleam_bitarray_from_string_utf16_native(gleam_string_t s) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    return gleam_bitarray_from_string_utf16_be(s);
#else
    return gleam_bitarray_from_string_utf16_le(s);
#endif
}

static gleam_bitarray_t gleam_bitarray_from_string_utf32(gleam_string_t s,
                                                        bool little_endian) {
    size_t cps = 0;
    for (size_t i = 0; i < s.len;) {
        uint32_t cp;
        i += gleam_utf8_decode_one(s.bytes, i, &cp);
        cps += 1;
    }
    size_t byte_size = cps * 4;
    uint8_t *buf = (uint8_t *)gleam_alloc_atomic(byte_size == 0 ? 1 : byte_size);
    size_t out = 0;
    for (size_t i = 0; i < s.len;) {
        uint32_t cp;
        i += gleam_utf8_decode_one(s.bytes, i, &cp);
        gleam_write_u32(buf + out, cp, little_endian);
        out += 4;
    }
    return (gleam_bitarray_t){
        .bit_size = byte_size * 8,
        .bit_offset = 0,
        .byte_size = byte_size,
        .raw_buffer = buf,
    };
}

gleam_bitarray_t gleam_bitarray_from_string_utf32_be(gleam_string_t s) {
    return gleam_bitarray_from_string_utf32(s, /* little_endian = */ false);
}

gleam_bitarray_t gleam_bitarray_from_string_utf32_le(gleam_string_t s) {
    return gleam_bitarray_from_string_utf32(s, /* little_endian = */ true);
}

gleam_bitarray_t gleam_bitarray_from_utf8_codepoint(gleam_utf_codepoint_t cp) {
    uint32_t c = cp;
    size_t len;
    uint8_t bytes[4];
    if (c < 0x80) {
        bytes[0] = (uint8_t)c;
        len = 1;
    } else if (c < 0x800) {
        bytes[0] = (uint8_t)(0xC0 | (c >> 6));
        bytes[1] = (uint8_t)(0x80 | (c & 0x3F));
        len = 2;
    } else if (c < 0x10000) {
        bytes[0] = (uint8_t)(0xE0 | (c >> 12));
        bytes[1] = (uint8_t)(0x80 | ((c >> 6) & 0x3F));
        bytes[2] = (uint8_t)(0x80 | (c & 0x3F));
        len = 3;
    } else {
        bytes[0] = (uint8_t)(0xF0 | (c >> 18));
        bytes[1] = (uint8_t)(0x80 | ((c >> 12) & 0x3F));
        bytes[2] = (uint8_t)(0x80 | ((c >> 6) & 0x3F));
        bytes[3] = (uint8_t)(0x80 | (c & 0x3F));
        len = 4;
    }
    return gleam_bitarray_new(bytes, len);
}

static gleam_bitarray_t gleam_bitarray_from_utf16_codepoint(gleam_utf_codepoint_t cp,
                                                            bool little_endian) {
    uint32_t c = cp;
    size_t byte_size = (c < 0x10000) ? 2 : 4;
    uint8_t *buf = (uint8_t *)gleam_alloc_atomic(byte_size);
    if (c < 0x10000) {
        gleam_write_u16(buf, (uint16_t)c, little_endian);
    } else {
        uint32_t adjusted = c - 0x10000;
        uint16_t high = (uint16_t)(0xD800 | (adjusted >> 10));
        uint16_t low = (uint16_t)(0xDC00 | (adjusted & 0x3FF));
        gleam_write_u16(buf, high, little_endian);
        gleam_write_u16(buf + 2, low, little_endian);
    }
    return (gleam_bitarray_t){
        .bit_size = byte_size * 8,
        .bit_offset = 0,
        .byte_size = byte_size,
        .raw_buffer = buf,
    };
}

gleam_bitarray_t gleam_bitarray_from_utf16_codepoint_be(gleam_utf_codepoint_t cp) {
    return gleam_bitarray_from_utf16_codepoint(cp, /* little_endian = */ false);
}

gleam_bitarray_t gleam_bitarray_from_utf16_codepoint_le(gleam_utf_codepoint_t cp) {
    return gleam_bitarray_from_utf16_codepoint(cp, /* little_endian = */ true);
}

gleam_bitarray_t gleam_bitarray_from_utf16_codepoint_native(gleam_utf_codepoint_t cp) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    return gleam_bitarray_from_utf16_codepoint_be(cp);
#else
    return gleam_bitarray_from_utf16_codepoint_le(cp);
#endif
}

static gleam_bitarray_t gleam_bitarray_from_utf32_codepoint(gleam_utf_codepoint_t cp,
                                                            bool little_endian) {
    uint8_t *buf = (uint8_t *)gleam_alloc_atomic(4);
    gleam_write_u32(buf, cp, little_endian);
    return (gleam_bitarray_t){
        .bit_size = 32,
        .bit_offset = 0,
        .byte_size = 4,
        .raw_buffer = buf,
    };
}

gleam_bitarray_t gleam_bitarray_from_utf32_codepoint_be(gleam_utf_codepoint_t cp) {
    return gleam_bitarray_from_utf32_codepoint(cp, /* little_endian = */ false);
}

gleam_bitarray_t gleam_bitarray_from_utf32_codepoint_le(gleam_utf_codepoint_t cp) {
    return gleam_bitarray_from_utf32_codepoint(cp, /* little_endian = */ true);
}

gleam_bitarray_t gleam_bitarray_from_utf32_codepoint_native(gleam_utf_codepoint_t cp) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    return gleam_bitarray_from_utf32_codepoint_be(cp);
#else
    return gleam_bitarray_from_utf32_codepoint_le(cp);
#endif
}

/* -- Variable-width codepoint reads ------------------------------- */

gleam_utf_codepoint_t gleam_bitarray_read_utf8_codepoint(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits
) {
    if (bit_offset % 8 != 0) {
        gleam_unreachable("utf8 codepoint read: non-byte-aligned offset");
    }
    size_t byte_index = bit_offset / 8;
    if (b.bit_size <= bit_offset) { *consumed_bits = 0; return 0xFFFD; }
    uint8_t b0 = gleam_bitarray_byte_at(b, byte_index);
    if (b0 < 0x80) { *consumed_bits = 8; return b0; }
    size_t remaining_bytes = (b.bit_size - bit_offset) / 8;
    if ((b0 & 0xE0) == 0xC0 && remaining_bytes >= 2) {
        uint8_t b1 = gleam_bitarray_byte_at(b, byte_index + 1);
        if ((b1 & 0xC0) == 0x80) {
            *consumed_bits = 16;
            return ((gleam_utf_codepoint_t)(b0 & 0x1F) << 6) | (b1 & 0x3F);
        }
    } else if ((b0 & 0xF0) == 0xE0 && remaining_bytes >= 3) {
        uint8_t b1 = gleam_bitarray_byte_at(b, byte_index + 1);
        uint8_t b2 = gleam_bitarray_byte_at(b, byte_index + 2);
        if ((b1 & 0xC0) == 0x80 && (b2 & 0xC0) == 0x80) {
            *consumed_bits = 24;
            return ((gleam_utf_codepoint_t)(b0 & 0x0F) << 12)
                 | ((gleam_utf_codepoint_t)(b1 & 0x3F) << 6)
                 |  (b2 & 0x3F);
        }
    } else if ((b0 & 0xF8) == 0xF0 && remaining_bytes >= 4) {
        uint8_t b1 = gleam_bitarray_byte_at(b, byte_index + 1);
        uint8_t b2 = gleam_bitarray_byte_at(b, byte_index + 2);
        uint8_t b3 = gleam_bitarray_byte_at(b, byte_index + 3);
        if ((b1 & 0xC0) == 0x80 && (b2 & 0xC0) == 0x80 && (b3 & 0xC0) == 0x80) {
            *consumed_bits = 32;
            return ((gleam_utf_codepoint_t)(b0 & 0x07) << 18)
                 | ((gleam_utf_codepoint_t)(b1 & 0x3F) << 12)
                 | ((gleam_utf_codepoint_t)(b2 & 0x3F) << 6)
                 |  (b3 & 0x3F);
        }
    }
    *consumed_bits = 8;
    return 0xFFFD;
}

static gleam_utf_codepoint_t read_utf16_codepoint(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits, bool little_endian
) {
    if (bit_offset % 8 != 0) {
        gleam_unreachable("utf16 codepoint read: non-byte-aligned offset");
    }
    size_t byte_index = bit_offset / 8;
    size_t remaining = (b.bit_size - bit_offset) / 8;
    if (remaining < 2) { *consumed_bits = 0; return 0xFFFD; }
    uint8_t b0 = gleam_bitarray_byte_at(b, byte_index);
    uint8_t b1 = gleam_bitarray_byte_at(b, byte_index + 1);
    uint16_t u0 = little_endian ? (uint16_t)(b0 | ((uint16_t)b1 << 8))
                                : (uint16_t)((uint16_t)b0 << 8 | b1);
    /* Lone code unit (not a surrogate) — done in 16 bits. */
    if (u0 < 0xD800 || u0 > 0xDFFF) {
        *consumed_bits = 16;
        return u0;
    }
    /* Surrogate pair. */
    if (u0 < 0xDC00 && remaining >= 4) {
        uint8_t b2 = gleam_bitarray_byte_at(b, byte_index + 2);
        uint8_t b3 = gleam_bitarray_byte_at(b, byte_index + 3);
        uint16_t u1 = little_endian ? (uint16_t)(b2 | ((uint16_t)b3 << 8))
                                    : (uint16_t)((uint16_t)b2 << 8 | b3);
        if (u1 >= 0xDC00 && u1 <= 0xDFFF) {
            *consumed_bits = 32;
            return (gleam_utf_codepoint_t)0x10000
                 + (((gleam_utf_codepoint_t)(u0 - 0xD800)) << 10)
                 +  ((gleam_utf_codepoint_t)(u1 - 0xDC00));
        }
    }
    *consumed_bits = 16;
    return 0xFFFD;
}

gleam_utf_codepoint_t gleam_bitarray_read_utf16_codepoint_be(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits
) {
    return read_utf16_codepoint(b, bit_offset, consumed_bits, /* little_endian = */ false);
}

gleam_utf_codepoint_t gleam_bitarray_read_utf16_codepoint_le(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits
) {
    return read_utf16_codepoint(b, bit_offset, consumed_bits, /* little_endian = */ true);
}

gleam_utf_codepoint_t gleam_bitarray_read_utf16_codepoint_native(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits
) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    return gleam_bitarray_read_utf16_codepoint_be(b, bit_offset, consumed_bits);
#else
    return gleam_bitarray_read_utf16_codepoint_le(b, bit_offset, consumed_bits);
#endif
}

static gleam_utf_codepoint_t read_utf32_codepoint(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits, bool little_endian
) {
    if (bit_offset % 8 != 0) {
        gleam_unreachable("utf32 codepoint read: non-byte-aligned offset");
    }
    size_t byte_index = bit_offset / 8;
    size_t remaining = (b.bit_size - bit_offset) / 8;
    if (remaining < 4) { *consumed_bits = 0; return 0xFFFD; }
    uint8_t b0 = gleam_bitarray_byte_at(b, byte_index);
    uint8_t b1 = gleam_bitarray_byte_at(b, byte_index + 1);
    uint8_t b2 = gleam_bitarray_byte_at(b, byte_index + 2);
    uint8_t b3 = gleam_bitarray_byte_at(b, byte_index + 3);
    *consumed_bits = 32;
    if (little_endian) {
        return ((uint32_t)b0)
             | ((uint32_t)b1 << 8)
             | ((uint32_t)b2 << 16)
             | ((uint32_t)b3 << 24);
    }
    return ((uint32_t)b0 << 24)
         | ((uint32_t)b1 << 16)
         | ((uint32_t)b2 << 8)
         |  (uint32_t)b3;
}

gleam_utf_codepoint_t gleam_bitarray_read_utf32_codepoint_be(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits
) {
    return read_utf32_codepoint(b, bit_offset, consumed_bits, /* little_endian = */ false);
}

gleam_utf_codepoint_t gleam_bitarray_read_utf32_codepoint_le(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits
) {
    return read_utf32_codepoint(b, bit_offset, consumed_bits, /* little_endian = */ true);
}

gleam_utf_codepoint_t gleam_bitarray_read_utf32_codepoint_native(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits
) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    return gleam_bitarray_read_utf32_codepoint_be(b, bit_offset, consumed_bits);
#else
    return gleam_bitarray_read_utf32_codepoint_le(b, bit_offset, consumed_bits);
#endif
}

gleam_bitarray_t gleam_bitarray_from_string_utf32_native(gleam_string_t s) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    return gleam_bitarray_from_string_utf32_be(s);
#else
    return gleam_bitarray_from_string_utf32_le(s);
#endif
}

gleam_bitarray_t gleam_bitarray_concat(gleam_bitarray_t a, gleam_bitarray_t b) {
    size_t total_bits = a.bit_size + b.bit_size;
    size_t total_bytes = (total_bits + 7) / 8;
    uint8_t *buf = (uint8_t *)gleam_alloc_atomic(total_bytes == 0 ? 1 : total_bytes);
    if (total_bytes > 0) {
        memset(buf, 0, total_bytes);
    }
    /* Fast path: both operands byte-aligned at offset and size →
     * single `memcpy` per operand. */
    if ((a.bit_offset % 8) == 0 && (a.bit_size % 8) == 0
        && (b.bit_offset % 8) == 0 && (b.bit_size % 8) == 0) {
        size_t a_bytes = a.bit_size / 8;
        size_t b_bytes = b.bit_size / 8;
        if (a_bytes > 0) {
            memcpy(buf, a.raw_buffer + (a.bit_offset / 8), a_bytes);
        }
        if (b_bytes > 0) {
            memcpy(buf + a_bytes, b.raw_buffer + (b.bit_offset / 8), b_bytes);
        }
    } else {
        /* Sub-byte path: copy each operand bit-by-bit. The bit
         * order matches the MSB-first convention. */
        for (size_t i = 0; i < a.bit_size; i++) {
            uint8_t bit = gleam_bitarray__bit_at(&a, a.bit_offset + i);
            gleam_bitarray__set_bit(buf, i, bit);
        }
        for (size_t i = 0; i < b.bit_size; i++) {
            uint8_t bit = gleam_bitarray__bit_at(&b, b.bit_offset + i);
            gleam_bitarray__set_bit(buf, a.bit_size + i, bit);
        }
    }
    return (gleam_bitarray_t){
        .bit_size = total_bits,
        .bit_offset = 0,
        .byte_size = total_bytes,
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

uint8_t gleam_bitarray_byte_at(gleam_bitarray_t b, size_t byte_offset) {
    size_t bit_start = b.bit_offset + byte_offset * 8;
    if ((bit_start % 8) == 0) {
        return b.raw_buffer[bit_start / 8];
    }
    /* Sub-byte slice: assemble a byte by reading 8 consecutive
     * bits MSB-first from the source. */
    uint8_t result = 0;
    for (size_t i = 0; i < 8; i++) {
        uint8_t bit = gleam_bitarray__bit_at(&b, bit_start + i);
        result = (uint8_t)((result << 1) | bit);
    }
    return result;
}

bool gleam_bitarray_bytes_match(gleam_bitarray_t b, size_t byte_offset,
                                const uint8_t *expected, size_t len) {
    if ((b.bit_offset % 8) == 0) {
        return memcmp(b.raw_buffer + (b.bit_offset / 8) + byte_offset,
                      expected, len) == 0;
    }
    for (size_t i = 0; i < len; i++) {
        if (gleam_bitarray_byte_at(b, byte_offset + i) != expected[i]) {
            return false;
        }
    }
    return true;
}

gleam_bitarray_t gleam_bitarray_take(gleam_bitarray_t b, size_t byte_offset,
                                     size_t byte_len) {
    return (gleam_bitarray_t){
        .bit_size = byte_len * 8,
        .bit_offset = b.bit_offset + byte_offset * 8,
        .byte_size = b.byte_size,
        .raw_buffer = b.raw_buffer,
    };
}

gleam_bitarray_t gleam_bitarray_rest(gleam_bitarray_t b, size_t byte_offset) {
    size_t taken_bits = byte_offset * 8;
    size_t remaining = (b.bit_size > taken_bits) ? (b.bit_size - taken_bits) : 0;
    return (gleam_bitarray_t){
        .bit_size = remaining,
        .bit_offset = b.bit_offset + taken_bits,
        .byte_size = b.byte_size,
        .raw_buffer = b.raw_buffer,
    };
}

gleam_int_t gleam_bitarray_read_uint_be(gleam_bitarray_t b, size_t byte_offset,
                                        size_t byte_len) {
    if ((b.bit_offset % 8) == 0) {
        const uint8_t *p = b.raw_buffer + (b.bit_offset / 8) + byte_offset;
        gleam_int_t acc = 0;
        for (size_t i = 0; i < byte_len; i++) {
            acc = (acc << 8) | (gleam_int_t)p[i];
        }
        return acc;
    }
    /* Sub-byte slice: walk byte-by-byte through `byte_at`, which
     * handles the misalignment. */
    gleam_int_t acc = 0;
    for (size_t i = 0; i < byte_len; i++) {
        acc = (acc << 8) | (gleam_int_t)gleam_bitarray_byte_at(b, byte_offset + i);
    }
    return acc;
}

gleam_int_t gleam_bitarray_read_uint_le(gleam_bitarray_t b, size_t byte_offset,
                                        size_t byte_len) {
    if ((b.bit_offset % 8) == 0) {
        const uint8_t *p = b.raw_buffer + (b.bit_offset / 8) + byte_offset;
        gleam_int_t acc = 0;
        for (size_t i = 0; i < byte_len; i++) {
            acc |= ((gleam_int_t)p[i]) << (i * 8);
        }
        return acc;
    }
    gleam_int_t acc = 0;
    for (size_t i = 0; i < byte_len; i++) {
        acc |= ((gleam_int_t)gleam_bitarray_byte_at(b, byte_offset + i)) << (i * 8);
    }
    return acc;
}

/* Big-endian bit-level int read: read exactly `bit_size` bits
 * (1-64) starting at `bit_offset` from the bit-array's logical
 * data window, returning the value as an unsigned integer.
 * Supports arbitrary alignment in both offset and size. */
gleam_int_t gleam_bitarray_read_uint_bits_be(gleam_bitarray_t b, size_t bit_offset,
                                             size_t bit_size) {
    if (bit_size > 64) {
        gleam_unreachable("bitarray int read > 64 bits");
    }
    if ((bit_offset % 8) == 0 && (bit_size % 8) == 0) {
        return gleam_bitarray_read_uint_be(b, bit_offset / 8, bit_size / 8);
    }
    uint64_t acc = 0;
    size_t start = b.bit_offset + bit_offset;
    for (size_t i = 0; i < bit_size; i++) {
        uint8_t bit = gleam_bitarray__bit_at(&b, start + i);
        acc = (acc << 1) | bit;
    }
    return (gleam_int_t)acc;
}

gleam_int_t gleam_bitarray_read_uint_bits_le(gleam_bitarray_t b, size_t bit_offset,
                                             size_t bit_size) {
    if ((bit_offset % 8) != 0 || (bit_size % 8) != 0) {
        /* Little-endian only has a well-defined byte order at
         * byte boundaries; sub-byte LE has no portable semantics. */
        gleam_unreachable("little-endian bitarray read requires byte alignment");
    }
    return gleam_bitarray_read_uint_le(b, bit_offset / 8, bit_size / 8);
}

gleam_int_t gleam_bitarray_read_int_bits_be(gleam_bitarray_t b, size_t bit_offset,
                                            size_t bit_size) {
    if (bit_size > 64) {
        gleam_unreachable("bitarray int read > 64 bits");
    }
    if ((bit_offset % 8) == 0 && (bit_size % 8) == 0) {
        return gleam_bitarray_read_int_be(b, bit_offset / 8, bit_size / 8);
    }
    /* Sub-byte signed: read unsigned, then sign-extend if the
     * top bit of the read value is set. */
    uint64_t raw = (uint64_t)gleam_bitarray_read_uint_bits_be(b, bit_offset, bit_size);
    if (bit_size > 0 && bit_size < 64 && ((raw >> (bit_size - 1)) & 1)) {
        raw |= ~(((uint64_t)1 << bit_size) - 1);
    }
    return (gleam_int_t)(int64_t)raw;
}

gleam_int_t gleam_bitarray_read_int_bits_le(gleam_bitarray_t b, size_t bit_offset,
                                            size_t bit_size) {
    if ((bit_offset % 8) != 0 || (bit_size % 8) != 0) {
        gleam_unreachable("little-endian bitarray read requires byte alignment");
    }
    return gleam_bitarray_read_int_le(b, bit_offset / 8, bit_size / 8);
}

gleam_bitarray_t gleam_bitarray_take_bits(gleam_bitarray_t b, size_t bit_offset,
                                          size_t bit_size) {
    return (gleam_bitarray_t){
        .bit_size = bit_size,
        .bit_offset = b.bit_offset + bit_offset,
        .byte_size = b.byte_size,
        .raw_buffer = b.raw_buffer,
    };
}

gleam_bitarray_t gleam_bitarray_rest_bits(gleam_bitarray_t b, size_t bit_offset) {
    size_t remaining = (b.bit_size > bit_offset) ? (b.bit_size - bit_offset) : 0;
    return (gleam_bitarray_t){
        .bit_size = remaining,
        .bit_offset = b.bit_offset + bit_offset,
        .byte_size = b.byte_size,
        .raw_buffer = b.raw_buffer,
    };
}

gleam_int_t gleam_bitarray_read_int_be(gleam_bitarray_t b, size_t byte_offset,
                                       size_t byte_len) {
    int64_t v = (int64_t)gleam_bitarray_read_uint_be(b, byte_offset, byte_len);
    if (byte_len < 8) {
        int shift = (int)((8 - byte_len) * 8);
        v = (v << shift) >> shift;
    }
    return v;
}

gleam_int_t gleam_bitarray_read_int_le(gleam_bitarray_t b, size_t byte_offset,
                                       size_t byte_len) {
    int64_t v = (int64_t)gleam_bitarray_read_uint_le(b, byte_offset, byte_len);
    if (byte_len < 8) {
        int shift = (int)((8 - byte_len) * 8);
        v = (v << shift) >> shift;
    }
    return v;
}

gleam_float_t gleam_bitarray_read_f32_be(gleam_bitarray_t b, size_t byte_offset) {
    uint32_t bits = (uint32_t)gleam_bitarray_read_uint_be(b, byte_offset, 4);
    float f;
    memcpy(&f, &bits, 4);
    return (gleam_float_t)f;
}

gleam_float_t gleam_bitarray_read_f32_le(gleam_bitarray_t b, size_t byte_offset) {
    uint32_t bits = (uint32_t)gleam_bitarray_read_uint_le(b, byte_offset, 4);
    float f;
    memcpy(&f, &bits, 4);
    return (gleam_float_t)f;
}

gleam_float_t gleam_bitarray_read_f64_be(gleam_bitarray_t b, size_t byte_offset) {
    uint64_t bits = (uint64_t)gleam_bitarray_read_uint_be(b, byte_offset, 8);
    double d;
    memcpy(&d, &bits, 8);
    return d;
}

gleam_float_t gleam_bitarray_read_f64_le(gleam_bitarray_t b, size_t byte_offset) {
    uint64_t bits = (uint64_t)gleam_bitarray_read_uint_le(b, byte_offset, 8);
    double d;
    memcpy(&d, &bits, 8);
    return d;
}

gleam_float_t gleam_bitarray_read_float_bits_be(gleam_bitarray_t b,
                                                 size_t bit_offset,
                                                 size_t bit_size) {
    if (bit_offset % 8 != 0) {
        gleam_unreachable("bitarray float read with sub-byte offset");
    }
    size_t byte_offset = bit_offset / 8;
    if (bit_size == 32) {
        return gleam_bitarray_read_f32_be(b, byte_offset);
    } else if (bit_size == 64) {
        return gleam_bitarray_read_f64_be(b, byte_offset);
    }
    gleam_unreachable("bitarray float read with non-32/64 bit size");
}

gleam_float_t gleam_bitarray_read_float_bits_le(gleam_bitarray_t b,
                                                 size_t bit_offset,
                                                 size_t bit_size) {
    if (bit_offset % 8 != 0) {
        gleam_unreachable("bitarray float read with sub-byte offset");
    }
    size_t byte_offset = bit_offset / 8;
    if (bit_size == 32) {
        return gleam_bitarray_read_f32_le(b, byte_offset);
    } else if (bit_size == 64) {
        return gleam_bitarray_read_f64_le(b, byte_offset);
    }
    gleam_unreachable("bitarray float read with non-32/64 bit size");
}

bool gleam_bitarray_eq(gleam_bitarray_t a, gleam_bitarray_t b) {
    if (a.bit_size != b.bit_size) return false;
    /* Fast path: both byte-aligned. */
    if ((a.bit_offset % 8) == 0 && (b.bit_offset % 8) == 0
        && (a.bit_size % 8) == 0) {
        return memcmp(a.raw_buffer + (a.bit_offset / 8),
                      b.raw_buffer + (b.bit_offset / 8),
                      a.bit_size / 8) == 0;
    }
    /* Sub-byte path: compare bit-by-bit. */
    for (size_t i = 0; i < a.bit_size; i++) {
        if (gleam_bitarray__bit_at(&a, a.bit_offset + i)
            != gleam_bitarray__bit_at(&b, b.bit_offset + i)) {
            return false;
        }
    }
    return true;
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
