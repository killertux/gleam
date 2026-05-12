/* C externals for `gleam/bit_array`. `Result(_, _)` / tuple-
 * returning externs use the stable ABIs from AGENTS.md §5.4.
 *
 * `to_string`, `starts_with`, and `concat(List(BitArray))` have
 * Gleam-body fallbacks that work on the C target; no extern here.
 */
#ifndef GLEAM_STDLIB_BIT_ARRAY_H
#define GLEAM_STDLIB_BIT_ARRAY_H

#include "prelude.h"
#include <stdint.h>

/* Stable extern ABI for `Result(BitArray, Nil)`. */
typedef struct {
    uint8_t          is_ok;
    gleam_bitarray_t ok_value;
    gleam_nil_t      err_value;
} gleam_extern_result__bitarray__nil_t;

/* Stable extern ABI for `#(Int, Int)` (bit_array_to_int_and_size). */
typedef struct {
    gleam_int_t _0;
    gleam_int_t _1;
} gleam_extern_tuple__int__int_t;

gleam_bitarray_t gleam_bit_array__from_string(gleam_string_t s);
gleam_int_t      gleam_bit_array__bit_size(gleam_bitarray_t b);
gleam_int_t      gleam_bit_array__byte_size(gleam_bitarray_t b);
gleam_bitarray_t gleam_bit_array__pad_to_bytes(gleam_bitarray_t b);
gleam_string_t   gleam_bit_array__base64_encode(gleam_bitarray_t b, gleam_bool_t padding);
gleam_string_t   gleam_bit_array__base16_encode(gleam_bitarray_t b);

gleam_extern_result__bitarray__nil_t gleam_bit_array__slice(
    gleam_bitarray_t b, gleam_int_t position, gleam_int_t length);
gleam_extern_result__bitarray__nil_t gleam_bit_array__decode64(gleam_string_t s);
gleam_extern_result__bitarray__nil_t gleam_bit_array__base16_decode(gleam_string_t s);
gleam_extern_tuple__int__int_t       gleam_bit_array__bit_array_to_int_and_size(
    gleam_bitarray_t b);

#endif
