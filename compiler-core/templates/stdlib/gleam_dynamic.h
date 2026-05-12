/* C externals for `gleam/dynamic`.
 *
 * Runtime type tags for the C target — the foundation of `Dynamic`.
 * Gleam value boxes into a tagged union that carries enough info for
 * `classify` and decoder primitives. Each Gleam constructor on the
 * `Dynamic` side becomes a per-primitive boxing external.
 *
 * The Gleam-side declarations are expected to look like:
 *
 *   @external(c, "gleam_dynamic.h", "gleam_dynamic_t")
 *   pub type Dynamic
 *
 *   @external(c, "gleam_dynamic.h", "gleam_dynamic__int")
 *   pub fn int(a: Int) -> Dynamic
 *   ... etc
 */
#ifndef GLEAM_STDLIB_DYNAMIC_H
#define GLEAM_STDLIB_DYNAMIC_H

#include "prelude.h"
#include <stdint.h>

typedef enum {
    GLEAM_DYN_NIL = 0,
    GLEAM_DYN_BOOL,
    GLEAM_DYN_INT,
    GLEAM_DYN_FLOAT,
    GLEAM_DYN_STRING,
    GLEAM_DYN_BITARRAY,
    /* `List(Dynamic)` — `as_.pointer` is a `gleam_list_gleam_dynamic_t *`
     * but we keep it `void *` here to avoid a forward-decl dance with
     * the user-codegen-emitted list struct. */
    GLEAM_DYN_LIST,
    /* `array(List(Dynamic))` — same payload as `LIST` for v1; the
     * Erlang side uses tuples and JS a JS array, both materialisations
     * a Gleam-level user can introspect through decoders. */
    GLEAM_DYN_ARRAY,
    /* `properties(entries: List(#(Dynamic, Dynamic)))` materialises
     * its argument into a `gleam_dict_t` and stores that here. The
     * pointer is a `gleam_dict_t` (defined in `gleam_dict.h`) but
     * we keep it `void *` to avoid an include cycle. `classify`
     * returns "Dict" for this tag. */
    GLEAM_DYN_DICT,
    /* Catch-all for user types and other compound values that we can't
     * usefully classify further today. `pointer` is whatever the user's
     * codegen materialised the value as. */
    GLEAM_DYN_CUSTOM,
} gleam_dynamic_tag_t;

typedef struct gleam_dynamic_t {
    gleam_dynamic_tag_t tag;
    union {
        gleam_bool_t     bool_value;
        gleam_int_t      int_value;
        gleam_float_t    float_value;
        gleam_string_t   string_value;
        gleam_bitarray_t bitarray_value;
        void            *pointer;
    } as_;
} gleam_dynamic_t;

/* Stable extern ABI for the `Result(T, T)`-shaped decoder primitives.
 * The "found" Error payload is the same type as the "Ok" payload —
 * decoders use it to carry a sensible default value when the Dynamic
 * doesn't carry the expected type. */
typedef struct {
    uint8_t          is_ok;
    gleam_int_t      ok_value;
    gleam_int_t      err_value;
} gleam_extern_result__int__int_t;

typedef struct {
    uint8_t          is_ok;
    gleam_float_t    ok_value;
    gleam_float_t    err_value;
} gleam_extern_result__float__float_t;

typedef struct {
    uint8_t          is_ok;
    gleam_string_t   ok_value;
    gleam_string_t   err_value;
} gleam_extern_result__string__string_t;

typedef struct {
    uint8_t          is_ok;
    gleam_bitarray_t ok_value;
    gleam_bitarray_t err_value;
} gleam_extern_result__bitarray__bitarray_t;

gleam_string_t   gleam_dynamic__classify(gleam_dynamic_t d);

/* Primitive decoders. Lifted from the `gleam/dynamic/decode` module's
 * Erlang/JS implementations: they return `Ok(value)` when the
 * Dynamic carries the requested primitive and `Error(default)`
 * otherwise. The default is a zero of the requested type. */
gleam_extern_result__int__int_t           gleam_dynamic__dynamic_int(gleam_dynamic_t d);
gleam_extern_result__float__float_t       gleam_dynamic__dynamic_float(gleam_dynamic_t d);
gleam_extern_result__bitarray__bitarray_t gleam_dynamic__dynamic_bit_array(gleam_dynamic_t d);
gleam_extern_result__string__string_t     gleam_dynamic__dynamic_string(gleam_dynamic_t d);

/* Universal closure invokers — call a Gleam closure
 * (`gleam_closure_t`) with N `gleam_dynamic_t` arguments and return
 * a `gleam_dynamic_t`. The cross-FFI calling convention for higher-
 * order stdlib externs (e.g. `dict.fold` / `dict.map_values`): they
 * store keys/values as `gleam_dynamic_t`, so a single fixed-shape
 * thunk type works regardless of the user-facing K/V/Acc types.
 *
 * These live in `gleam_dynamic.h` (not `prelude.h`) because they
 * pass `gleam_dynamic_t` by value, which requires the full struct
 * definition. */
gleam_dynamic_t gleam_closure_invoke_dynamic_2(
    gleam_closure_t c, gleam_dynamic_t a0, gleam_dynamic_t a1);
gleam_dynamic_t gleam_closure_invoke_dynamic_3(
    gleam_closure_t c, gleam_dynamic_t a0, gleam_dynamic_t a1, gleam_dynamic_t a2);
gleam_dynamic_t  gleam_dynamic__bool(gleam_bool_t a);
gleam_dynamic_t  gleam_dynamic__int(gleam_int_t a);
gleam_dynamic_t  gleam_dynamic__float(gleam_float_t a);
gleam_dynamic_t  gleam_dynamic__string(gleam_string_t a);
gleam_dynamic_t  gleam_dynamic__bit_array(gleam_bitarray_t a);
gleam_dynamic_t  gleam_dynamic__nil(void);
/* `list` / `array`: argument is `List(Dynamic)` — codegen renders that
 * as `gleam_list_gleam_dynamic_t *` (a pointer to the user-codegen
 * cons cell). The forward declaration here uses `void *` because the
 * stdlib `.c` doesn't know the user's list-typedef name in advance;
 * the stdlib forward-declares the struct itself (mirror of §5.4 List
 * extern ABI work). */
struct gleam_list_gleam_dynamic_t;
gleam_dynamic_t  gleam_dynamic__list(struct gleam_list_gleam_dynamic_t *a);
gleam_dynamic_t  gleam_dynamic__array(struct gleam_list_gleam_dynamic_t *a);

/* `properties(List(#(Dynamic, Dynamic))) -> Dynamic` — builds an
 * internal `gleam_dict_t` from the entries and returns it tagged
 * `GLEAM_DYN_DICT`. The list element type is a tuple of two
 * `gleam_dynamic_t`, materialised by the codegen as
 * `gleam_tuple2_gleam_dynamic_t_gleam_dynamic_t`. The stdlib defines
 * a layout-compatible struct internally; same cross-TU compatibility
 * argument as the §5.4 List extern ABI work. */
struct gleam_list_gleam_tuple2_gleam_dynamic_t_gleam_dynamic_t;
gleam_dynamic_t gleam_dynamic__properties(
    struct gleam_list_gleam_tuple2_gleam_dynamic_t_gleam_dynamic_t *entries);

#endif
