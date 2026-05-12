/* C externals for `gleam/string`. See `gleam_string.h` for the v1
 * caveats (codepoint-not-cluster boundaries, ASCII-only case, etc).
 */
#include "gleam_string.h"

#include <stdint.h>
#include <string.h>

/* Decode one UTF-8 codepoint starting at `s + offset`. Returns the
 * codepoint and writes the byte width consumed into `*width`. Invalid
 * sequences return U+FFFD and width 1 (replacement strategy).
 */
static uint32_t decode_one(const uint8_t *s, size_t len, size_t offset, size_t *width) {
    if (offset >= len) {
        *width = 0;
        return 0;
    }
    uint8_t b0 = s[offset];
    if (b0 < 0x80) {
        *width = 1;
        return b0;
    }
    if ((b0 & 0xE0) == 0xC0 && offset + 1 < len) {
        uint8_t b1 = s[offset + 1];
        if ((b1 & 0xC0) == 0x80) {
            *width = 2;
            return ((uint32_t)(b0 & 0x1F) << 6) | (b1 & 0x3F);
        }
    } else if ((b0 & 0xF0) == 0xE0 && offset + 2 < len) {
        uint8_t b1 = s[offset + 1];
        uint8_t b2 = s[offset + 2];
        if ((b1 & 0xC0) == 0x80 && (b2 & 0xC0) == 0x80) {
            *width = 3;
            return ((uint32_t)(b0 & 0x0F) << 12) | ((uint32_t)(b1 & 0x3F) << 6) | (b2 & 0x3F);
        }
    } else if ((b0 & 0xF8) == 0xF0 && offset + 3 < len) {
        uint8_t b1 = s[offset + 1];
        uint8_t b2 = s[offset + 2];
        uint8_t b3 = s[offset + 3];
        if ((b1 & 0xC0) == 0x80 && (b2 & 0xC0) == 0x80 && (b3 & 0xC0) == 0x80) {
            *width = 4;
            return ((uint32_t)(b0 & 0x07) << 18) | ((uint32_t)(b1 & 0x3F) << 12)
                 | ((uint32_t)(b2 & 0x3F) << 6)  | (b3 & 0x3F);
        }
    }
    *width = 1;
    return 0xFFFD;
}

/* Count UTF-8 codepoints. Approximates "graphemes" for v1. */
gleam_int_t gleam_string__length(gleam_string_t s) {
    gleam_int_t count = 0;
    size_t i = 0;
    while (i < s.len) {
        size_t w = 0;
        (void)decode_one(s.bytes, s.len, i, &w);
        if (w == 0) break;
        i += w;
        count += 1;
    }
    return count;
}

gleam_string_t gleam_string__lowercase(gleam_string_t s) {
    uint8_t *out = (uint8_t*)gleam_alloc_atomic(s.len == 0 ? 1 : s.len);
    for (size_t i = 0; i < s.len; i++) {
        uint8_t b = s.bytes[i];
        out[i] = (b >= 'A' && b <= 'Z') ? (uint8_t)(b + 32) : b;
    }
    return (gleam_string_t){ .len = s.len, .bytes = out };
}

gleam_string_t gleam_string__uppercase(gleam_string_t s) {
    uint8_t *out = (uint8_t*)gleam_alloc_atomic(s.len == 0 ? 1 : s.len);
    for (size_t i = 0; i < s.len; i++) {
        uint8_t b = s.bytes[i];
        out[i] = (b >= 'a' && b <= 'z') ? (uint8_t)(b - 32) : b;
    }
    return (gleam_string_t){ .len = s.len, .bytes = out };
}

gleam_bool_t gleam_string__less_than(gleam_string_t a, gleam_string_t b) {
    return gleam_string_compare(a, b) < 0;
}

/* Boyer–Moore would be faster; the naive search is fine for v1. */
static int find_substring(gleam_string_t haystack, gleam_string_t needle, size_t *out_offset) {
    if (needle.len == 0) {
        *out_offset = 0;
        return 1;
    }
    if (needle.len > haystack.len) return 0;
    for (size_t i = 0; i + needle.len <= haystack.len; i++) {
        if (memcmp(haystack.bytes + i, needle.bytes, needle.len) == 0) {
            *out_offset = i;
            return 1;
        }
    }
    return 0;
}

gleam_bool_t gleam_string__contains(gleam_string_t haystack, gleam_string_t needle) {
    size_t off;
    return (gleam_bool_t)find_substring(haystack, needle, &off);
}

gleam_bool_t gleam_string__starts_with(gleam_string_t s, gleam_string_t prefix) {
    return (gleam_bool_t)gleam_string_starts_with(s, prefix);
}

gleam_bool_t gleam_string__ends_with(gleam_string_t s, gleam_string_t suffix) {
    if (suffix.len > s.len) return (gleam_bool_t)false;
    return (gleam_bool_t)(memcmp(s.bytes + s.len - suffix.len, suffix.bytes, suffix.len) == 0);
}

gleam_string_t gleam_string__crop(gleam_string_t s, gleam_string_t before) {
    size_t off;
    if (!find_substring(s, before, &off)) {
        return s;
    }
    return (gleam_string_t){ .len = s.len - off, .bytes = s.bytes + off };
}

gleam_string_t gleam_string__unsafe_byte_slice(gleam_string_t s, gleam_int_t index, gleam_int_t length) {
    if (index < 0 || (size_t)index > s.len) index = (gleam_int_t)s.len;
    size_t available = s.len - (size_t)index;
    size_t take = (length < 0 || (size_t)length > available) ? available : (size_t)length;
    return (gleam_string_t){ .len = take, .bytes = s.bytes + index };
}

/* Codepoint-based slice. Same v1 caveat as `length`. */
gleam_string_t gleam_string__grapheme_slice(gleam_string_t s, gleam_int_t index, gleam_int_t length) {
    if (index < 0 || length <= 0) {
        return (gleam_string_t){ .len = 0, .bytes = (const uint8_t*)"" };
    }
    /* Walk to the codepoint at `index`. */
    size_t byte_start = 0;
    for (gleam_int_t i = 0; i < index && byte_start < s.len; i++) {
        size_t w = 0;
        (void)decode_one(s.bytes, s.len, byte_start, &w);
        if (w == 0) break;
        byte_start += w;
    }
    /* Walk `length` codepoints further. */
    size_t byte_end = byte_start;
    for (gleam_int_t i = 0; i < length && byte_end < s.len; i++) {
        size_t w = 0;
        (void)decode_one(s.bytes, s.len, byte_end, &w);
        if (w == 0) break;
        byte_end += w;
    }
    return (gleam_string_t){ .len = byte_end - byte_start, .bytes = s.bytes + byte_start };
}

static int is_ascii_ws(uint8_t b) {
    return b == ' ' || b == '\t' || b == '\n' || b == '\r' || b == 0x0B || b == 0x0C;
}

gleam_string_t gleam_string__trim_start(gleam_string_t s) {
    size_t i = 0;
    while (i < s.len && is_ascii_ws(s.bytes[i])) i++;
    return (gleam_string_t){ .len = s.len - i, .bytes = s.bytes + i };
}

gleam_string_t gleam_string__trim_end(gleam_string_t s) {
    size_t j = s.len;
    while (j > 0 && is_ascii_ws(s.bytes[j - 1])) j--;
    return (gleam_string_t){ .len = j, .bytes = s.bytes };
}

gleam_string_t gleam_string__trim(gleam_string_t s) {
    return gleam_string__trim_end(gleam_string__trim_start(s));
}

/* Pop the first codepoint as a single-codepoint string + the rest.
 * v1 caveat (same as `length` / `to_graphemes`): codepoint, not UAX
 * #29 grapheme cluster. Empty input → Error(Nil). */
gleam_extern_result__tuple2_string_string__nil_t gleam_string__pop_grapheme(gleam_string_t s) {
    gleam_extern_result__tuple2_string_string__nil_t r = {
        .is_ok = 0,
        .ok_value = (gleam_extern_tuple__string__string_t){
            ._0 = (gleam_string_t){ .len = 0, .bytes = (const uint8_t*)"" },
            ._1 = (gleam_string_t){ .len = 0, .bytes = (const uint8_t*)"" },
        },
        .err_value = gleam_nil,
    };
    if (s.len == 0) return r;
    size_t w = 0;
    (void)decode_one(s.bytes, s.len, 0, &w);
    if (w == 0) return r;
    r.is_ok = 1;
    r.ok_value._0 = (gleam_string_t){ .len = w, .bytes = s.bytes };
    r.ok_value._1 = (gleam_string_t){ .len = s.len - w, .bytes = s.bytes + w };
    return r;
}
