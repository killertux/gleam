/* C externals for `gleam/int`. See `gleam_int.h`. */
#include "gleam_int.h"

#include <ctype.h>
#include <errno.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

gleam_string_t gleam_int__to_string(gleam_int_t n) {
    return gleam_int_to_string(n);
}

/* Parse a base-10 integer. Whitespace and trailing garbage cause failure;
 * leading `+`/`-` is allowed. Returns Ok(n) on full match, Error(Nil) otherwise. */
gleam_extern_result__int__nil_t gleam_int__parse(gleam_string_t s) {
    gleam_extern_result__int__nil_t r = { .is_ok = 0, .ok_value = 0, .err_value = gleam_nil };
    if (s.len == 0 || s.len > 64) return r;
    /* strto* needs a NUL terminator; copy into a small bounded buffer. */
    char buf[65];
    memcpy(buf, s.bytes, s.len);
    buf[s.len] = '\0';
    errno = 0;
    char *end;
    long long v = strtoll(buf, &end, 10);
    if (errno != 0 || end != buf + s.len || end == buf) return r;
    r.is_ok = 1;
    r.ok_value = (gleam_int_t)v;
    return r;
}

gleam_extern_result__int__nil_t gleam_int__parse_base(gleam_string_t s, gleam_int_t base) {
    gleam_extern_result__int__nil_t r = { .is_ok = 0, .ok_value = 0, .err_value = gleam_nil };
    if (s.len == 0 || s.len > 64 || base < 2 || base > 36) return r;
    char buf[65];
    memcpy(buf, s.bytes, s.len);
    buf[s.len] = '\0';
    errno = 0;
    char *end;
    long long v = strtoll(buf, &end, (int)base);
    if (errno != 0 || end != buf + s.len || end == buf) return r;
    r.is_ok = 1;
    r.ok_value = (gleam_int_t)v;
    return r;
}

/* Render `n` in base `base` (2..=36). Negative numbers are prefixed
 * with `-`. The buffer is `gleam_alloc_atomic`'d so it's tracked but
 * leaf-scanned.
 */
gleam_string_t gleam_int__to_base_string(gleam_int_t n, gleam_int_t base) {
    if (base < 2 || base > 36) {
        gleam_panic(GLEAM_STRING_LITERAL("int.to_base_string: base must be between 2 and 36"));
    }
    /* int64_t fits in at most 64 base-2 digits plus sign + NUL. */
    char buf[66];
    char *cur = buf + sizeof(buf);
    *--cur = '\0';

    int negative = 0;
    /* Use unsigned arithmetic so INT64_MIN doesn't overflow when negated. */
    uint64_t u;
    if (n < 0) {
        negative = 1;
        u = (uint64_t)(-(n + 1)) + 1u;
    } else {
        u = (uint64_t)n;
    }

    if (u == 0) {
        *--cur = '0';
    } else {
        while (u != 0) {
            uint64_t d = u % (uint64_t)base;
            u /= (uint64_t)base;
            *--cur = (char)(d < 10 ? ('0' + d) : ('A' + d - 10));
        }
    }
    if (negative) {
        *--cur = '-';
    }

    size_t len = strlen(cur);
    uint8_t *out = (uint8_t*)gleam_alloc_atomic(len);
    memcpy(out, cur, len);
    return (gleam_string_t){ .len = len, .bytes = out };
}

gleam_float_t gleam_int__to_float(gleam_int_t n) {
    return (gleam_float_t)n;
}

gleam_int_t gleam_int__bitwise_and(gleam_int_t a, gleam_int_t b) { return a & b; }
gleam_int_t gleam_int__bitwise_or(gleam_int_t a, gleam_int_t b)  { return a | b; }
gleam_int_t gleam_int__bitwise_exclusive_or(gleam_int_t a, gleam_int_t b) { return a ^ b; }
gleam_int_t gleam_int__bitwise_not(gleam_int_t a) { return ~a; }

/* Gleam's bitwise_shift_left/right semantics match Erlang's `bsl`/`bsr`:
 *  - shift by a negative count flips direction
 *  - bsr is *arithmetic* (sign-extending) on signed integers
 * Out-of-range shifts (>= 64 or <= -64) saturate to all-sign-bits / 0.
 */
gleam_int_t gleam_int__bitwise_shift_left(gleam_int_t a, gleam_int_t b) {
    if (b >= 64) return a < 0 ? -1 : 0;
    if (b <= -64) return 0;
    if (b < 0) {
        /* shift right by -b */
        return a >> (gleam_int_t)(-b);
    }
    /* C shift-left of negative signed is UB; cast through unsigned. */
    return (gleam_int_t)((uint64_t)a << (uint64_t)b);
}

gleam_int_t gleam_int__bitwise_shift_right(gleam_int_t a, gleam_int_t b) {
    if (b >= 64) return a < 0 ? -1 : 0;
    if (b <= -64) return 0;
    if (b < 0) {
        return (gleam_int_t)((uint64_t)a << (uint64_t)(-b));
    }
    return a >> (gleam_int_t)b;
}
