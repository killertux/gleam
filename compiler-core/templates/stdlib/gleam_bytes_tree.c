/* C externals for `gleam/bytes_tree`. See `gleam_bytes_tree.h`. */
#include "gleam_bytes_tree.h"

gleam_bitarray_t gleam_bytes_tree__from_string(gleam_string_t s) {
    return gleam_bitarray_from_string(s);
}

gleam_bitarray_t gleam_bytes_tree__from_bit_array(gleam_bitarray_t b) { return b; }
gleam_bitarray_t gleam_bytes_tree__to_bit_array(gleam_bitarray_t t)   { return t; }

gleam_bitarray_t gleam_bytes_tree__append(gleam_bitarray_t a, gleam_bitarray_t b) {
    return gleam_bitarray_concat(a, b);
}

gleam_int_t gleam_bytes_tree__byte_size(gleam_bitarray_t t) {
    return (gleam_int_t)((t.bit_size + 7) / 8);
}
