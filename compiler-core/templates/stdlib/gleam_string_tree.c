/* C externals for `gleam/string_tree`. See `gleam_string_tree.h`. */
#include "gleam_string_tree.h"

#include <stdint.h>
#include <string.h>

gleam_string_t gleam_string_tree__append_tree(gleam_string_t a, gleam_string_t b) {
    return gleam_string_concat(a, b);
}

gleam_string_t gleam_string_tree__from_string(gleam_string_t s) { return s; }
gleam_string_t gleam_string_tree__to_string(gleam_string_t t) { return t; }

gleam_int_t gleam_string_tree__byte_size(gleam_string_t t) {
    return (gleam_int_t)t.len;
}

/* ASCII-only case mapping for v1 — matches gleam_string__lowercase /
 * uppercase. UAX-aware case mapping is deferred. */
gleam_string_t gleam_string_tree__lowercase(gleam_string_t t) {
    uint8_t *out = (uint8_t*)gleam_alloc_atomic(t.len == 0 ? 1 : t.len);
    for (size_t i = 0; i < t.len; i++) {
        uint8_t b = t.bytes[i];
        out[i] = (b >= 'A' && b <= 'Z') ? (uint8_t)(b + 32) : b;
    }
    return (gleam_string_t){ .len = t.len, .bytes = out };
}

gleam_string_t gleam_string_tree__uppercase(gleam_string_t t) {
    uint8_t *out = (uint8_t*)gleam_alloc_atomic(t.len == 0 ? 1 : t.len);
    for (size_t i = 0; i < t.len; i++) {
        uint8_t b = t.bytes[i];
        out[i] = (b >= 'a' && b <= 'z') ? (uint8_t)(b - 32) : b;
    }
    return (gleam_string_t){ .len = t.len, .bytes = out };
}

gleam_string_t gleam_string_tree__replace(gleam_string_t in_, gleam_string_t each, gleam_string_t with) {
    if (each.len == 0) return in_;
    /* Worst case: every input byte spawns a `with` insertion. Cap at
     * in_.len * (with.len + 1) to be safe for short `each`. */
    size_t out_cap = in_.len + (in_.len / (each.len ? each.len : 1) + 1) * (with.len > each.len ? with.len - each.len : 0);
    if (out_cap < 1) out_cap = 1;
    uint8_t *out = (uint8_t*)gleam_alloc_atomic(out_cap);
    size_t o = 0;
    size_t i = 0;
    while (i < in_.len) {
        if (i + each.len <= in_.len && memcmp(in_.bytes + i, each.bytes, each.len) == 0) {
            if (o + with.len > out_cap) {
                /* Grow: simple doubling. */
                size_t new_cap = (o + with.len) * 2;
                uint8_t *new_out = (uint8_t*)gleam_alloc_atomic(new_cap);
                memcpy(new_out, out, o);
                out = new_out;
                out_cap = new_cap;
            }
            memcpy(out + o, with.bytes, with.len);
            o += with.len;
            i += each.len;
        } else {
            if (o + 1 > out_cap) {
                size_t new_cap = out_cap * 2;
                uint8_t *new_out = (uint8_t*)gleam_alloc_atomic(new_cap);
                memcpy(new_out, out, o);
                out = new_out;
                out_cap = new_cap;
            }
            out[o++] = in_.bytes[i++];
        }
    }
    return (gleam_string_t){ .len = o, .bytes = out };
}
