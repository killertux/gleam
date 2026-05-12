/* C externals for `gleam/string`.
 *
 * v1 caveats:
 *  - `length`, `pop_grapheme`, `to_graphemes`, `grapheme_slice` use
 *    codepoint boundaries, not UAX #29 grapheme clusters. Combining
 *    marks, ZWJ sequences, and many emoji count multiple "graphemes".
 *    Tracking — port a UAX #29 cluster-break table (see AGENTS.md §5.9).
 *  - `lowercase` / `uppercase` apply ASCII-only case mapping. Non-ASCII
 *    codepoints pass through unchanged. Same caveat applies.
 *  - `trim`/`trim_start`/`trim_end` strip ASCII whitespace only.
 *
 * `Result(...)`-returning externals (`pop_grapheme`) are deferred.
 */
#ifndef GLEAM_STDLIB_STRING_H
#define GLEAM_STDLIB_STRING_H

#include "prelude.h"
#include <stdint.h>

/* Stable extern ABI for `#(String, String)` — used by `pop_grapheme`. */
typedef struct {
    gleam_string_t _0;
    gleam_string_t _1;
} gleam_extern_tuple__string__string_t;

/* Stable extern ABI for `Result(#(String, String), Nil)`. */
typedef struct {
    uint8_t                              is_ok;
    gleam_extern_tuple__string__string_t ok_value;
    gleam_nil_t                          err_value;
} gleam_extern_result__tuple2_string_string__nil_t;

gleam_extern_result__tuple2_string_string__nil_t gleam_string__pop_grapheme(gleam_string_t s);

gleam_int_t    gleam_string__length(gleam_string_t s);
gleam_string_t gleam_string__lowercase(gleam_string_t s);
gleam_string_t gleam_string__uppercase(gleam_string_t s);
gleam_bool_t   gleam_string__less_than(gleam_string_t a, gleam_string_t b);
gleam_bool_t   gleam_string__contains(gleam_string_t haystack, gleam_string_t needle);
gleam_bool_t   gleam_string__starts_with(gleam_string_t s, gleam_string_t prefix);
gleam_bool_t   gleam_string__ends_with(gleam_string_t s, gleam_string_t suffix);
gleam_string_t gleam_string__crop(gleam_string_t s, gleam_string_t before);
gleam_string_t gleam_string__unsafe_byte_slice(gleam_string_t s, gleam_int_t index, gleam_int_t length);
gleam_string_t gleam_string__grapheme_slice(gleam_string_t s, gleam_int_t index, gleam_int_t length);
gleam_string_t gleam_string__trim(gleam_string_t s);
gleam_string_t gleam_string__trim_start(gleam_string_t s);
gleam_string_t gleam_string__trim_end(gleam_string_t s);

#endif
