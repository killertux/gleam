/* C externals for `gleam/uri`. `Result(_, _)` / tuple-returning
 * externs use the stable ABIs from AGENTS.md §5.4.
 */
#ifndef GLEAM_STDLIB_URI_H
#define GLEAM_STDLIB_URI_H

#include "prelude.h"
#include <stdint.h>

/* Stable extern ABI for `Result(String, Nil)`. */
typedef struct {
    uint8_t        is_ok;
    gleam_string_t ok_value;
    gleam_nil_t    err_value;
} gleam_extern_result__string__nil_t;

/* Stable extern ABI for `#(Int, String)`. Layout matches the user-
 * monomorphised tuple struct (codegen emits `gleam_tuple2_int_string`). */
typedef struct {
    gleam_int_t    _0;
    gleam_string_t _1;
} gleam_extern_tuple__int__string_t;

gleam_string_t gleam_uri__codeunit_slice(gleam_string_t s, gleam_int_t at_index, gleam_int_t length);
gleam_string_t gleam_uri__percent_encode(gleam_string_t value);
gleam_extern_result__string__nil_t gleam_uri__percent_decode(gleam_string_t value);
gleam_extern_tuple__int__string_t  gleam_uri__pop_codeunit(gleam_string_t s);

/* `parse_query(s) -> Result(List(#(String, String)), Nil)`.
 *
 * The list element type is a tuple of two strings. The codegen
 * emits `gleam_tuple2_string_string` and
 * `gleam_list_gleam_tuple2_string_string` in the user TU; we
 * forward-declare matching shapes here and redeclare layouts
 * internally in `gleam_uri.c` (cross-TU layout compatibility per
 * C11 §6.2.7).
 *
 * The stable Result-extern ABI typedef matches what the codegen
 * would emit for `Result(List(#(String, String)), Nil)`. */
struct gleam_list_gleam_tuple2_string_string;
typedef struct {
    uint8_t                                            is_ok;
    struct gleam_list_gleam_tuple2_string_string      *ok_value;
    gleam_nil_t                                        err_value;
} gleam_extern_result__gleam_list_gleam_tuple2_string_string__nil_t;

gleam_extern_result__gleam_list_gleam_tuple2_string_string__nil_t
    gleam_uri__parse_query(gleam_string_t s);

#endif
