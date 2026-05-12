/* C externals for `gleam/bit_array`. See `gleam_bit_array.h`. */
#include "gleam_bit_array.h"

#include <stdint.h>
#include <string.h>

/* Local helpers — `gleam_bitarray__bit_at` is `static inline` in
 * `prelude.c` and not exposed across translation units. The bit
 * indexing convention is MSB-first within each byte, matching the
 * prelude. */
static inline uint8_t bit_at_local(const gleam_bitarray_t *b, size_t absolute_bit) {
    size_t bit = b->bit_offset + absolute_bit;
    return (uint8_t)((b->raw_buffer[bit / 8] >> (7 - (bit % 8))) & 1u);
}

static inline uint8_t byte_at_local(const gleam_bitarray_t *b, size_t byte_index) {
    /* Fast path: byte-aligned. */
    if (b->bit_offset % 8 == 0) {
        return b->raw_buffer[b->bit_offset / 8 + byte_index];
    }
    /* Otherwise read 8 consecutive bits MSB-first. */
    uint8_t v = 0;
    for (size_t i = 0; i < 8; i++) {
        v = (uint8_t)((v << 1) | bit_at_local(b, byte_index * 8 + i));
    }
    return v;
}

gleam_bitarray_t gleam_bit_array__from_string(gleam_string_t s) {
    return gleam_bitarray_from_string(s);
}

gleam_int_t gleam_bit_array__bit_size(gleam_bitarray_t b) {
    return (gleam_int_t)b.bit_size;
}

gleam_int_t gleam_bit_array__byte_size(gleam_bitarray_t b) {
    /* Mirror BEAM/JS semantics: byte_size rounds up. A 9-bit array
     * occupies 2 bytes; a 0-bit one occupies 0. */
    return (gleam_int_t)((b.bit_size + 7) / 8);
}

/* Round a sub-byte-sized bit array up to the next byte boundary,
 * padding the trailing bits with zero. Already-aligned arrays are
 * returned unchanged. */
gleam_bitarray_t gleam_bit_array__pad_to_bytes(gleam_bitarray_t b) {
    if (b.bit_size % 8 == 0) {
        return b;
    }
    size_t byte_count = (b.bit_size + 7) / 8;
    uint8_t *buf = (uint8_t*)gleam_alloc_atomic(byte_count == 0 ? 1 : byte_count);
    /* Copy byte-aligned portion. */
    size_t whole_bytes = b.bit_size / 8;
    for (size_t i = 0; i < whole_bytes; i++) {
        buf[i] = byte_at_local(&b, i);
    }
    /* Final partial byte: read remaining bits MSB-first; LSBs zero. */
    size_t leftover_bits = b.bit_size - whole_bytes * 8;
    if (leftover_bits > 0) {
        uint8_t last = 0;
        for (size_t i = 0; i < leftover_bits; i++) {
            last = (uint8_t)(last | (uint8_t)(bit_at_local(&b, whole_bytes * 8 + i) << (7 - i)));
        }
        buf[whole_bytes] = last;
    }
    return (gleam_bitarray_t){
        .bit_size = byte_count * 8,
        .bit_offset = 0,
        .byte_size = byte_count,
        .raw_buffer = buf,
    };
}

static const char BASE64_ALPHABET[] =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

gleam_string_t gleam_bit_array__base64_encode(gleam_bitarray_t b, gleam_bool_t padding) {
    /* Force byte alignment first — base64 is defined on bytes. */
    gleam_bitarray_t aligned = gleam_bit_array__pad_to_bytes(b);
    size_t n = aligned.bit_size / 8;
    /* Each 3 input bytes → 4 output chars. Round up; pad later. */
    size_t groups = (n + 2) / 3;
    size_t out_len = groups * 4;
    uint8_t *out = (uint8_t*)gleam_alloc_atomic(out_len == 0 ? 1 : out_len);
    size_t oi = 0;
    for (size_t i = 0; i < n; i += 3) {
        uint8_t b0 = byte_at_local(&aligned, i);
        uint8_t b1 = (i + 1 < n) ? byte_at_local(&aligned, i + 1) : 0;
        uint8_t b2 = (i + 2 < n) ? byte_at_local(&aligned, i + 2) : 0;
        uint32_t v = ((uint32_t)b0 << 16) | ((uint32_t)b1 << 8) | (uint32_t)b2;
        out[oi++] = (uint8_t)BASE64_ALPHABET[(v >> 18) & 0x3F];
        out[oi++] = (uint8_t)BASE64_ALPHABET[(v >> 12) & 0x3F];
        out[oi++] = (i + 1 < n) ? (uint8_t)BASE64_ALPHABET[(v >> 6) & 0x3F] : (uint8_t)'=';
        out[oi++] = (i + 2 < n) ? (uint8_t)BASE64_ALPHABET[v & 0x3F]        : (uint8_t)'=';
    }
    if (!padding) {
        /* Trim any trailing '=' padding. */
        while (out_len > 0 && out[out_len - 1] == (uint8_t)'=') {
            out_len--;
        }
    }
    return (gleam_string_t){ .len = out_len, .bytes = out };
}

static const char BASE16_ALPHABET[] = "0123456789ABCDEF";

gleam_string_t gleam_bit_array__base16_encode(gleam_bitarray_t b) {
    gleam_bitarray_t aligned = gleam_bit_array__pad_to_bytes(b);
    size_t n = aligned.bit_size / 8;
    size_t out_len = n * 2;
    uint8_t *out = (uint8_t*)gleam_alloc_atomic(out_len == 0 ? 1 : out_len);
    for (size_t i = 0; i < n; i++) {
        uint8_t v = byte_at_local(&aligned, i);
        out[i * 2]     = (uint8_t)BASE16_ALPHABET[(v >> 4) & 0x0F];
        out[i * 2 + 1] = (uint8_t)BASE16_ALPHABET[v & 0x0F];
    }
    return (gleam_string_t){ .len = out_len, .bytes = out };
}

/* `slice(b, position, length)` mirrors BEAM's `binary:part/3` /
 * JS's `bit_array_slice`: position and length are in *bytes*. Out-
 * of-range or sub-byte-misaligned slices return Error(Nil). */
gleam_extern_result__bitarray__nil_t gleam_bit_array__slice(
    gleam_bitarray_t b, gleam_int_t position, gleam_int_t length
) {
    gleam_extern_result__bitarray__nil_t r = {
        .is_ok = 0,
        .ok_value = (gleam_bitarray_t){0},
        .err_value = gleam_nil,
    };
    if (position < 0 || length < 0) return r;
    size_t total_bytes = b.bit_size / 8;
    if (b.bit_size % 8 != 0) return r;
    if ((size_t)position + (size_t)length > total_bytes) return r;
    /* Build a slice that shares the underlying buffer. The bit_offset
     * accounts for the existing offset plus the byte position. */
    r.is_ok = 1;
    r.ok_value = (gleam_bitarray_t){
        .bit_size = (size_t)length * 8,
        .bit_offset = b.bit_offset + (size_t)position * 8,
        .byte_size = b.byte_size,
        .raw_buffer = b.raw_buffer,
    };
    return r;
}

/* base64 decode (no padding required in input; both `+/` and `-_`
 * URL-safe alphabets accepted). */
static int b64_value(uint8_t c) {
    if (c >= 'A' && c <= 'Z') return c - 'A';
    if (c >= 'a' && c <= 'z') return c - 'a' + 26;
    if (c >= '0' && c <= '9') return c - '0' + 52;
    if (c == '+' || c == '-') return 62;
    if (c == '/' || c == '_') return 63;
    return -1;
}

gleam_extern_result__bitarray__nil_t gleam_bit_array__decode64(gleam_string_t s) {
    gleam_extern_result__bitarray__nil_t r = {
        .is_ok = 0,
        .ok_value = (gleam_bitarray_t){0},
        .err_value = gleam_nil,
    };
    /* Trim trailing '=' padding. */
    size_t in_len = s.len;
    while (in_len > 0 && s.bytes[in_len - 1] == '=') in_len--;
    /* Each group of 4 chars decodes to 3 bytes; partial groups
     * decode to 1 or 2 bytes. A length of 1 mod 4 is invalid. */
    if (in_len % 4 == 1) return r;
    size_t full_groups = in_len / 4;
    size_t tail = in_len % 4;
    size_t out_len = full_groups * 3;
    if (tail == 2) out_len += 1;
    else if (tail == 3) out_len += 2;
    uint8_t *out = (uint8_t*)gleam_alloc_atomic(out_len == 0 ? 1 : out_len);
    size_t oi = 0;
    for (size_t g = 0; g < full_groups; g++) {
        int v0 = b64_value(s.bytes[g*4 + 0]);
        int v1 = b64_value(s.bytes[g*4 + 1]);
        int v2 = b64_value(s.bytes[g*4 + 2]);
        int v3 = b64_value(s.bytes[g*4 + 3]);
        if (v0 < 0 || v1 < 0 || v2 < 0 || v3 < 0) return r;
        uint32_t v = ((uint32_t)v0 << 18) | ((uint32_t)v1 << 12)
                   | ((uint32_t)v2 << 6)  |  (uint32_t)v3;
        out[oi++] = (uint8_t)((v >> 16) & 0xFF);
        out[oi++] = (uint8_t)((v >> 8) & 0xFF);
        out[oi++] = (uint8_t)(v & 0xFF);
    }
    if (tail >= 2) {
        int v0 = b64_value(s.bytes[full_groups*4 + 0]);
        int v1 = b64_value(s.bytes[full_groups*4 + 1]);
        if (v0 < 0 || v1 < 0) return r;
        uint32_t v = ((uint32_t)v0 << 18) | ((uint32_t)v1 << 12);
        if (tail == 3) {
            int v2 = b64_value(s.bytes[full_groups*4 + 2]);
            if (v2 < 0) return r;
            v |= ((uint32_t)v2 << 6);
        }
        out[oi++] = (uint8_t)((v >> 16) & 0xFF);
        if (tail == 3) out[oi++] = (uint8_t)((v >> 8) & 0xFF);
    }
    r.is_ok = 1;
    r.ok_value = (gleam_bitarray_t){
        .bit_size = out_len * 8,
        .bit_offset = 0,
        .byte_size = out_len,
        .raw_buffer = out,
    };
    return r;
}

gleam_extern_result__bitarray__nil_t gleam_bit_array__base16_decode(gleam_string_t s) {
    gleam_extern_result__bitarray__nil_t r = {
        .is_ok = 0,
        .ok_value = (gleam_bitarray_t){0},
        .err_value = gleam_nil,
    };
    if (s.len % 2 != 0) return r;
    size_t out_len = s.len / 2;
    uint8_t *out = (uint8_t*)gleam_alloc_atomic(out_len == 0 ? 1 : out_len);
    for (size_t i = 0; i < out_len; i++) {
        int hi, lo;
        uint8_t hb = s.bytes[i*2], lb = s.bytes[i*2 + 1];
        if      (hb >= '0' && hb <= '9') hi = hb - '0';
        else if (hb >= 'A' && hb <= 'F') hi = hb - 'A' + 10;
        else if (hb >= 'a' && hb <= 'f') hi = hb - 'a' + 10;
        else return r;
        if      (lb >= '0' && lb <= '9') lo = lb - '0';
        else if (lb >= 'A' && lb <= 'F') lo = lb - 'A' + 10;
        else if (lb >= 'a' && lb <= 'f') lo = lb - 'a' + 10;
        else return r;
        out[i] = (uint8_t)((hi << 4) | lo);
    }
    r.is_ok = 1;
    r.ok_value = (gleam_bitarray_t){
        .bit_size = out_len * 8,
        .bit_offset = 0,
        .byte_size = out_len,
        .raw_buffer = out,
    };
    return r;
}

/* Decode a (possibly sub-byte) bit array into a signed integer.
 * Returns `#(value, bit_size)` where `bit_size` is the number of
 * bits read. Matches BEAM's `bit_array_to_int_and_size` semantics. */
gleam_extern_tuple__int__int_t gleam_bit_array__bit_array_to_int_and_size(
    gleam_bitarray_t b
) {
    gleam_int_t value = 0;
    size_t bits = b.bit_size;
    for (size_t i = 0; i < bits; i++) {
        value = (gleam_int_t)((uint64_t)value << 1) | bit_at_local(&b, i);
    }
    return (gleam_extern_tuple__int__int_t){
        ._0 = value,
        ._1 = (gleam_int_t)bits,
    };
}
