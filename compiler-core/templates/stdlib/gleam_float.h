/* C externals for `gleam/float`.
 *
 * Mangled symbols: `gleam_float__<gleam_fn>`. `Result(_, _)`-returning
 * externs use the stable ABI from AGENTS.md §5.4.
 */
#ifndef GLEAM_STDLIB_FLOAT_H
#define GLEAM_STDLIB_FLOAT_H

#include "prelude.h"
#include <stdint.h>

/* Stable extern ABI for `Result(Float, Nil)`. */
typedef struct {
    uint8_t       is_ok;
    gleam_float_t ok_value;
    gleam_nil_t   err_value;
} gleam_extern_result__float__nil_t;

gleam_extern_result__float__nil_t gleam_float__parse(gleam_string_t s);

gleam_string_t gleam_float__to_string(gleam_float_t x);
gleam_float_t  gleam_float__ceiling(gleam_float_t x);
gleam_float_t  gleam_float__floor(gleam_float_t x);
/* `js_round`: ties-to-even like `Math.round` (banker's rounding). */
gleam_int_t    gleam_float__js_round(gleam_float_t x);
gleam_int_t    gleam_float__truncate(gleam_float_t x);
gleam_float_t  gleam_float__power(gleam_float_t base, gleam_float_t exponent);
gleam_float_t  gleam_float__square_root(gleam_float_t x);
gleam_float_t  gleam_float__log(gleam_float_t x);
gleam_float_t  gleam_float__exponential(gleam_float_t x);
gleam_float_t  gleam_float__random(void);

#endif
