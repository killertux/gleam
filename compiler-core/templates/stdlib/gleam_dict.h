/* C externals for `gleam/dict`.
 *
 * Built on top of `gleam_dynamic_t` (Tier 4) — keys and values are
 * universally tagged, so a single C type works for any user
 * instantiation of `Dict(k, v)`.
 *
 *   @external(c, "gleam_dict.h", "gleam_dict_t")
 *   pub type Dict(k, v)
 *
 * The Gleam-side `dict.gleam` on the C target needs to box keys and
 * values via `dynamic.int` / `dynamic.string` / etc. before calling
 * these externs. See AGENTS.md §5.9 — auto-boxing at the Dict FFI
 * boundary is a follow-up codegen task; today the wrapping is done
 * in patched Gleam wrappers shipped alongside this header.
 *
 * Implementation: chained hash table. Hash = FNV-1a of the tagged
 * value's contents. Load factor up to 0.75; double-and-rehash when
 * exceeded. All allocations go through `gleam_alloc` so the table
 * is GC-tracked.
 */
#ifndef GLEAM_STDLIB_DICT_H
#define GLEAM_STDLIB_DICT_H

#include "prelude.h"
#include "gleam_dynamic.h"
#include <stdint.h>

/* Opaque to user code. The struct definition lives in the .c. We
 * typedef the *pointer* type so callers see `gleam_dict_t` as a
 * single C "value" type — matches the Gleam-side `Dict(k, v)`
 * being passed by value. The actual table is GC-allocated and
 * the dict is effectively reference-typed. */
typedef struct gleam_dict_s *gleam_dict_t;

/* Stable extern ABI for `Result(Dynamic, Nil)`. The Gleam-side
 * `dict.get(d, k) -> Result(v, Nil)` is monomorphised in user code
 * to `Result(<V>, Nil)` and the patched Gleam wrapper unboxes the
 * `Dynamic` to the requested V before reconstructing the result. */
typedef struct {
    uint8_t         is_ok;
    gleam_dynamic_t ok_value;
    gleam_nil_t     err_value;
} gleam_extern_result__gleam_dynamic_t__nil_t;

gleam_dict_t gleam_dict__new(void);
gleam_int_t     gleam_dict__size(gleam_dict_t d);
gleam_bool_t    gleam_dict__has_key(gleam_dict_t d, gleam_dynamic_t key);
gleam_dict_t gleam_dict__insert(gleam_dict_t d, gleam_dynamic_t key, gleam_dynamic_t value);
gleam_dict_t gleam_dict__delete(gleam_dict_t d, gleam_dynamic_t key);
gleam_extern_result__gleam_dynamic_t__nil_t gleam_dict__get(gleam_dict_t d, gleam_dynamic_t key);

/* Higher-order ops. The callback type is fixed to
 * `fn(Dynamic, Dynamic, Dynamic) -> Dynamic` (fold) and
 * `fn(Dynamic, Dynamic) -> Dynamic` (map_values). User code wraps
 * its concrete-typed callback at the patched-stdlib boundary;
 * see AGENTS.md §5.4 (auto-boxing). The callback is passed as a
 * `gleam_closure_t` and invoked via the universal `gleam_closure_invoke_dynamic_*`
 * helpers (defined in `gleam_dynamic.h`). */
gleam_dynamic_t gleam_dict__fold(
    gleam_dict_t d, gleam_dynamic_t initial, gleam_closure_t step);
gleam_dict_t    gleam_dict__map_values(
    gleam_dict_t d, gleam_closure_t mapper);

#endif
