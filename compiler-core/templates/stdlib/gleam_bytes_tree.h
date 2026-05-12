/* C externals for `gleam/bytes_tree`.
 *
 * Like `gleam/string_tree`, the public type is opaque upstream. On
 * the C target it maps to `gleam_bitarray_t` via the §5.4 opaque-
 * type ABI:
 *
 *   @external(c, "gleam_bytes_tree.h", "gleam_bitarray_t")
 *   pub type BytesTree
 */
#ifndef GLEAM_STDLIB_BYTES_TREE_H
#define GLEAM_STDLIB_BYTES_TREE_H

#include "prelude.h"

gleam_bitarray_t gleam_bytes_tree__from_string(gleam_string_t s);
gleam_bitarray_t gleam_bytes_tree__from_bit_array(gleam_bitarray_t b);
gleam_bitarray_t gleam_bytes_tree__append(gleam_bitarray_t a, gleam_bitarray_t b);
gleam_bitarray_t gleam_bytes_tree__to_bit_array(gleam_bitarray_t t);
gleam_int_t      gleam_bytes_tree__byte_size(gleam_bitarray_t t);

#endif
