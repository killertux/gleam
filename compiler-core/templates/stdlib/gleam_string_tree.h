/* C externals for `gleam/string_tree`.
 *
 * `StringTree` is declared `pub type StringTree` (no constructors)
 * upstream. On the C target it gets the same in-memory representation
 * as `gleam_string_t` via the §5.4 opaque-type ABI:
 *
 *   @external(c, "gleam_string_tree.h", "gleam_string_t")
 *   pub type StringTree
 *
 * Every operation that returns a "tree" really just returns a string;
 * the Erlang/JS targets defer concatenation, we eagerly materialise it
 * here. Strings are immutable and GC-allocated so the cost is the
 * per-operation alloc + memcpy; that's acceptable for v1.
 */
#ifndef GLEAM_STDLIB_STRING_TREE_H
#define GLEAM_STDLIB_STRING_TREE_H

#include "prelude.h"

gleam_string_t gleam_string_tree__append_tree(gleam_string_t a, gleam_string_t b);
gleam_string_t gleam_string_tree__from_string(gleam_string_t s);
gleam_string_t gleam_string_tree__to_string(gleam_string_t t);
gleam_int_t    gleam_string_tree__byte_size(gleam_string_t t);
gleam_string_t gleam_string_tree__lowercase(gleam_string_t t);
gleam_string_t gleam_string_tree__uppercase(gleam_string_t t);
gleam_string_t gleam_string_tree__replace(gleam_string_t in_, gleam_string_t each, gleam_string_t with);

#endif
