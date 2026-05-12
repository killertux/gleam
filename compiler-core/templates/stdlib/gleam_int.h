/* C externals for `gleam/int`.
 *
 * Mangled symbols: `gleam_int__<gleam_fn>`.
 *
 * `Result(_, _)`-returning externals use the stable C ABI agreed
 * with the codegen (AGENTS.md §5.4): the extern returns a
 * `{ is_ok, ok_value, err_value }` POD struct typedef'd as
 * `gleam_extern_result__<T>__<E>_t`, and the user's calling module
 * unpacks it into the monomorphised `gleam__Result__T__E_t`.
 */
#ifndef GLEAM_STDLIB_INT_H
#define GLEAM_STDLIB_INT_H

#include "prelude.h"
#include <stdint.h>

/* Stable extern ABI for `Result(Int, Nil)`. Matches the typedef the
 * C codegen emits in any calling module. POD with the same layout
 * by C standard, so the typedef-shared-across-TUs pattern is safe. */
typedef struct {
    uint8_t      is_ok;
    gleam_int_t  ok_value;
    gleam_nil_t  err_value;
} gleam_extern_result__int__nil_t;

gleam_extern_result__int__nil_t gleam_int__parse(gleam_string_t s);
gleam_extern_result__int__nil_t gleam_int__parse_base(gleam_string_t s, gleam_int_t base);

gleam_string_t gleam_int__to_string(gleam_int_t n);
gleam_string_t gleam_int__to_base_string(gleam_int_t n, gleam_int_t base);
gleam_float_t  gleam_int__to_float(gleam_int_t n);

gleam_int_t    gleam_int__bitwise_and(gleam_int_t a, gleam_int_t b);
gleam_int_t    gleam_int__bitwise_or(gleam_int_t a, gleam_int_t b);
gleam_int_t    gleam_int__bitwise_exclusive_or(gleam_int_t a, gleam_int_t b);
gleam_int_t    gleam_int__bitwise_not(gleam_int_t a);
gleam_int_t    gleam_int__bitwise_shift_left(gleam_int_t a, gleam_int_t b);
gleam_int_t    gleam_int__bitwise_shift_right(gleam_int_t a, gleam_int_t b);

#endif
