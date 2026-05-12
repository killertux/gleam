/* C externals for `gleam/uri`. See `gleam_uri.h`. */
#include "gleam_uri.h"

#include <stdint.h>
#include <string.h>

/* Byte-level slice. Mirrors `binary:part/3` semantics: out-of-range
 * indices clamp to the valid window. */
gleam_string_t gleam_uri__codeunit_slice(gleam_string_t s, gleam_int_t at_index, gleam_int_t length) {
    if (at_index < 0 || (size_t)at_index > s.len) at_index = (gleam_int_t)s.len;
    size_t available = s.len - (size_t)at_index;
    size_t take = (length < 0 || (size_t)length > available) ? available : (size_t)length;
    return (gleam_string_t){ .len = take, .bytes = s.bytes + at_index };
}

/* RFC 3986 percent-encoding for the "unreserved" set:
 *   A-Z a-z 0-9 - _ . ~
 * Every other byte is encoded as `%XX` (uppercase hex), matching
 * the behaviour of `encodeURIComponent` and the stdlib's Erlang
 * implementation. */
static int is_unreserved(uint8_t b) {
    return (b >= 'A' && b <= 'Z')
        || (b >= 'a' && b <= 'z')
        || (b >= '0' && b <= '9')
        || b == '-' || b == '_' || b == '.' || b == '~';
}

static const char HEX[] = "0123456789ABCDEF";

gleam_string_t gleam_uri__percent_encode(gleam_string_t value) {
    /* Worst case: every byte expands to 3. */
    size_t cap = value.len * 3 + 1;
    uint8_t *out = (uint8_t*)gleam_alloc_atomic(cap);
    size_t o = 0;
    for (size_t i = 0; i < value.len; i++) {
        uint8_t b = value.bytes[i];
        if (is_unreserved(b)) {
            out[o++] = b;
        } else {
            out[o++] = (uint8_t)'%';
            out[o++] = (uint8_t)HEX[(b >> 4) & 0x0F];
            out[o++] = (uint8_t)HEX[b & 0x0F];
        }
    }
    return (gleam_string_t){ .len = o, .bytes = out };
}

/* RFC 3986 percent-decoding. Returns Error(Nil) on a malformed `%XX`
 * escape (incomplete, non-hex digits, or `%00` outside the
 * decodable surface — we treat all `%XX` as valid 0..255 bytes). */
static int hex_value(uint8_t b) {
    if (b >= '0' && b <= '9') return b - '0';
    if (b >= 'A' && b <= 'F') return b - 'A' + 10;
    if (b >= 'a' && b <= 'f') return b - 'a' + 10;
    return -1;
}

gleam_extern_result__string__nil_t gleam_uri__percent_decode(gleam_string_t value) {
    gleam_extern_result__string__nil_t r = {
        .is_ok = 0,
        .ok_value = (gleam_string_t){ .len = 0, .bytes = (const uint8_t*)"" },
        .err_value = gleam_nil,
    };
    uint8_t *out = (uint8_t*)gleam_alloc_atomic(value.len == 0 ? 1 : value.len);
    size_t o = 0;
    for (size_t i = 0; i < value.len; i++) {
        uint8_t b = value.bytes[i];
        if (b == '%') {
            if (i + 2 >= value.len) return r;
            int hi = hex_value(value.bytes[i + 1]);
            int lo = hex_value(value.bytes[i + 2]);
            if (hi < 0 || lo < 0) return r;
            out[o++] = (uint8_t)((hi << 4) | lo);
            i += 2;
        } else {
            out[o++] = b;
        }
    }
    r.is_ok = 1;
    r.ok_value = (gleam_string_t){ .len = o, .bytes = out };
    return r;
}

/* Pop the first UTF-8 codepoint as an Int, returning the remainder.
 * Empty input → #(-1, ""); the Gleam wrapper handles "empty" before
 * calling this. (Erlang/JS return undefined behaviour on empty too.) */
gleam_extern_tuple__int__string_t gleam_uri__pop_codeunit(gleam_string_t s) {
    if (s.len == 0) {
        return (gleam_extern_tuple__int__string_t){
            ._0 = -1,
            ._1 = (gleam_string_t){ .len = 0, .bytes = (const uint8_t*)"" },
        };
    }
    /* The Gleam stdlib uses "code unit" meaning a byte for Erlang
     * (since strings are binaries) and a UTF-16 unit for JS. For C,
     * matching the Erlang semantics is simpler and more useful here. */
    return (gleam_extern_tuple__int__string_t){
        ._0 = (gleam_int_t)s.bytes[0],
        ._1 = (gleam_string_t){ .len = s.len - 1, .bytes = s.bytes + 1 },
    };
}

/* Layout-compatible with what the user codegen emits for
 * `gleam_tuple2_string_string` and the corresponding list cons cell.
 * Same cross-TU compatibility argument as `gleam_dynamic__properties`. */
struct gleam_tuple2_string_string {
    gleam_string_t _0;
    gleam_string_t _1;
};
struct gleam_list_gleam_tuple2_string_string {
    struct gleam_tuple2_string_string head;
    struct gleam_list_gleam_tuple2_string_string *tail;
};

/* Helper: percent-decode a window of bytes. Returns the new gleam_string_t. */
static gleam_string_t pct_decode_in_place(const uint8_t *src, size_t len, int *ok) {
    uint8_t *out = (uint8_t *)gleam_alloc_atomic(len == 0 ? 1 : len);
    size_t o = 0;
    for (size_t i = 0; i < len; i++) {
        uint8_t b = src[i];
        if (b == '+') { out[o++] = ' '; continue; }
        if (b == '%') {
            if (i + 2 >= len) { *ok = 0; return (gleam_string_t){0}; }
            int hi = hex_value(src[i + 1]);
            int lo = hex_value(src[i + 2]);
            if (hi < 0 || lo < 0) { *ok = 0; return (gleam_string_t){0}; }
            out[o++] = (uint8_t)((hi << 4) | lo);
            i += 2;
        } else {
            out[o++] = b;
        }
    }
    *ok = 1;
    return (gleam_string_t){ .len = o, .bytes = out };
}

/* Parse `a=1&b=2&c=` into a list of (key, value) pairs. Each side is
 * percent-decoded ('+' → space, %HH → byte). A pair missing its `=`
 * is treated as `key=""`. Returns Error(Nil) on a malformed escape. */
gleam_extern_result__gleam_list_gleam_tuple2_string_string__nil_t
    gleam_uri__parse_query(gleam_string_t s)
{
    gleam_extern_result__gleam_list_gleam_tuple2_string_string__nil_t r;
    r.is_ok = 0;
    r.ok_value = 0;
    r.err_value = gleam_nil;

    /* Build the list in reverse, then flip to preserve input order. */
    struct gleam_list_gleam_tuple2_string_string *rev = 0;
    size_t i = 0;
    while (i < s.len) {
        size_t key_start = i;
        while (i < s.len && s.bytes[i] != '=' && s.bytes[i] != '&') i++;
        size_t key_end = i;
        size_t val_start, val_end;
        if (i < s.len && s.bytes[i] == '=') {
            i++; /* consume '=' */
            val_start = i;
            while (i < s.len && s.bytes[i] != '&') i++;
            val_end = i;
        } else {
            val_start = i;
            val_end = i;
        }
        if (i < s.len && s.bytes[i] == '&') i++;

        int ok = 0;
        gleam_string_t key = pct_decode_in_place(
            s.bytes + key_start, key_end - key_start, &ok);
        if (!ok) return r;
        gleam_string_t val = pct_decode_in_place(
            s.bytes + val_start, val_end - val_start, &ok);
        if (!ok) return r;

        struct gleam_list_gleam_tuple2_string_string *node =
            (struct gleam_list_gleam_tuple2_string_string *)gleam_alloc(sizeof(*node));
        node->head._0 = key;
        node->head._1 = val;
        node->tail = rev;
        rev = node;
    }
    /* Reverse to restore source order. */
    struct gleam_list_gleam_tuple2_string_string *out = 0;
    while (rev) {
        struct gleam_list_gleam_tuple2_string_string *next = rev->tail;
        rev->tail = out;
        out = rev;
        rev = next;
    }
    r.is_ok = 1;
    r.ok_value = out;
    return r;
}
