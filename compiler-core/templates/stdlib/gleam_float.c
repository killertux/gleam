/* C externals for `gleam/float`. See `gleam_float.h`.
 *
 * Linker flag: `-lm` (math library, added by the build pipeline when
 * this file is in the link set).
 */
#include "gleam_float.h"

#include <math.h>
#include <stdint.h>

#if defined(__APPLE__) || defined(BSD) || defined(__FreeBSD__) || defined(__OpenBSD__) || defined(__NetBSD__)
#include <stdlib.h>
#define GLEAM_HAS_ARC4RANDOM 1
#elif defined(__linux__)
#include <sys/random.h>
#define GLEAM_HAS_GETRANDOM 1
#else
#include <stdio.h>
#endif

gleam_string_t gleam_float__to_string(gleam_float_t x) {
    return gleam_float_to_string(x);
}

#include <errno.h>
#include <stdlib.h>
#include <string.h>

/* Parse a Gleam-formatted float. Gleam requires a decimal point;
 * "1" parses as Int, not Float, so `parse("1")` fails. We mirror that
 * by checking for at least one `.` in the input. */
gleam_extern_result__float__nil_t gleam_float__parse(gleam_string_t s) {
    gleam_extern_result__float__nil_t r = { .is_ok = 0, .ok_value = 0.0, .err_value = gleam_nil };
    if (s.len == 0 || s.len > 64) return r;
    int saw_dot = 0;
    for (size_t i = 0; i < s.len; i++) {
        if (s.bytes[i] == '.') { saw_dot = 1; break; }
    }
    if (!saw_dot) return r;
    char buf[65];
    memcpy(buf, s.bytes, s.len);
    buf[s.len] = '\0';
    errno = 0;
    char *end;
    double v = strtod(buf, &end);
    if (errno != 0 || end != buf + s.len || end == buf) return r;
    r.is_ok = 1;
    r.ok_value = (gleam_float_t)v;
    return r;
}

gleam_float_t gleam_float__ceiling(gleam_float_t x)  { return ceil(x); }
gleam_float_t gleam_float__floor(gleam_float_t x)    { return floor(x); }

/* Banker's rounding: round-half-to-even. C99 `rint` with the default
 * rounding mode (FE_TONEAREST) matches `Math.round`'s ties-to-even.
 */
gleam_int_t gleam_float__js_round(gleam_float_t x) {
    return (gleam_int_t)rint(x);
}

gleam_int_t   gleam_float__truncate(gleam_float_t x)        { return (gleam_int_t)trunc(x); }
gleam_float_t gleam_float__power(gleam_float_t b, gleam_float_t e) { return pow(b, e); }
gleam_float_t gleam_float__square_root(gleam_float_t x)     { return sqrt(x); }
gleam_float_t gleam_float__log(gleam_float_t x)             { return log(x); }
gleam_float_t gleam_float__exponential(gleam_float_t x)     { return exp(x); }

/* Uniform random in [0, 1). Source preference:
 *  1. arc4random_buf (BSD, macOS) — no syscall, no /dev/urandom open.
 *  2. getrandom(2) on Linux.
 *  3. fopen("/dev/urandom") fallback.
 */
gleam_float_t gleam_float__random(void) {
    uint64_t bits;
#if GLEAM_HAS_ARC4RANDOM
    arc4random_buf(&bits, sizeof(bits));
#elif GLEAM_HAS_GETRANDOM
    ssize_t got = getrandom(&bits, sizeof(bits), 0);
    if (got != (ssize_t)sizeof(bits)) {
        gleam_panic(GLEAM_STRING_LITERAL("float.random: getrandom failed"));
    }
#else
    FILE *fp = fopen("/dev/urandom", "rb");
    if (!fp || fread(&bits, sizeof(bits), 1, fp) != 1) {
        gleam_panic(GLEAM_STRING_LITERAL("float.random: /dev/urandom unavailable"));
    }
    fclose(fp);
#endif
    /* Take the top 53 bits (IEEE-754 double mantissa) and divide by 2^53. */
    uint64_t mantissa = bits >> 11;
    return (gleam_float_t)mantissa * (1.0 / 9007199254740992.0);
}
