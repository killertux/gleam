/*
 * Gleam C runtime prelude.
 *
 * This header declares the runtime ABI that generated C code targets. It is
 * shipped with every compiled Gleam C project alongside `prelude.c`.
 *
 * Memory model: the Boehm-Demers-Weiser conservative GC (`libgc`). All
 * allocations go through `gleam_alloc` / `gleam_alloc_atomic`, which wrap
 * `GC_malloc` / `GC_malloc_atomic`. The user's `main` is generated to call
 * `GC_INIT()` before any Gleam code runs.
 *
 * Generics: monomorphized. Each instantiation of a generic Gleam function or
 * type produces a distinct C function/struct. The runtime types declared here
 * are the *non-generic* primitives (Int, Float, String, Bool, BitArray, etc.).
 *
 * Strings: immutable, UTF-8, length-prefixed (no null terminator required).
 *
 * Lists, tuples, and custom types are emitted per-instantiation by the
 * compiler — they are not declared here.
 */

#ifndef GLEAM_PRELUDE_H
#define GLEAM_PRELUDE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ---------------------------------------------------------------------------
 * Primitives
 * ------------------------------------------------------------------------ */

typedef int64_t gleam_int_t;
typedef double gleam_float_t;

/* Gleam's `Nil` — a unit type. Represented as a zero-byte tag for type
 * uniformity across the codegen; in practice the compiler often elides it. */
typedef struct {
    uint8_t _unused;
} gleam_nil_t;

extern const gleam_nil_t gleam_nil;

/* Gleam's `Bool` is lowered to C's `bool`. Provided as a typedef for clarity
 * in generated source. */
typedef bool gleam_bool_t;

/* Gleam's `Order` from the prelude (Lt | Eq | Gt). */
typedef enum {
    GLEAM_ORDER_LT = 0,
    GLEAM_ORDER_EQ = 1,
    GLEAM_ORDER_GT = 2,
} gleam_order_t;

/* ---------------------------------------------------------------------------
 * Strings (UTF-8, immutable, length-prefixed)
 * ------------------------------------------------------------------------ */

typedef struct {
    size_t len;            /* number of bytes, not codepoints */
    const uint8_t *bytes;  /* not null-terminated; do not assume */
} gleam_string_t;

/* Construct a `gleam_string_t` from a C string literal. Borrows the literal's
 * static storage; no allocation. */
#define GLEAM_STRING_LITERAL(s) ((gleam_string_t){ .len = sizeof(s) - 1, \
                                                   .bytes = (const uint8_t *)(s) })

gleam_string_t gleam_string_concat(gleam_string_t a, gleam_string_t b);
bool           gleam_string_eq(gleam_string_t a, gleam_string_t b);
gleam_int_t    gleam_string_compare(gleam_string_t a, gleam_string_t b);
gleam_int_t    gleam_string_byte_size(gleam_string_t s);

/* Convert primitives to strings (matches the Gleam stdlib helpers used at the
 * codegen boundary, e.g. for `echo` and string interpolation). */
gleam_string_t gleam_int_to_string(gleam_int_t n);
gleam_string_t gleam_float_to_string(gleam_float_t f);
gleam_string_t gleam_bool_to_string(gleam_bool_t b);

/* ---------------------------------------------------------------------------
 * Bit arrays
 * ------------------------------------------------------------------------ */

typedef struct {
    size_t   bit_size;     /* total size in bits */
    size_t   bit_offset;   /* offset into rawBuffer where the data starts */
    size_t   byte_size;    /* size of rawBuffer in bytes */
    uint8_t *raw_buffer;   /* GC-allocated; possibly shared between slices */
} gleam_bitarray_t;

gleam_bitarray_t gleam_bitarray_new(const uint8_t *bytes, size_t len);
gleam_bitarray_t gleam_bitarray_concat(gleam_bitarray_t a, gleam_bitarray_t b);
gleam_bitarray_t gleam_bitarray_slice(gleam_bitarray_t b, size_t bit_offset,
                                      size_t bit_size);
bool             gleam_bitarray_eq(gleam_bitarray_t a, gleam_bitarray_t b);

/* ---------------------------------------------------------------------------
 * Closures
 *
 * Generated `fn(a, b) -> c` values are represented as a closure struct with a
 * type-erased function pointer plus a captured environment pointer. Calls are
 * indirected through the function pointer; the compiler emits a thunk per
 * arity that forwards the env and forwards the (already-monomorphized) args.
 *
 * Note: at the *boundary* where closures cross monomorphization edges, args
 * and returns are boxed through `gleam_value_t` (declared below). Interior
 * monomorphic code uses specialised types directly.
 * ------------------------------------------------------------------------ */

typedef void *gleam_value_t; /* opaque boxed value at closure boundaries */

typedef struct {
    void *fn;          /* function pointer; cast to the right thunk shape */
    void *env;         /* captured environment, GC-allocated; nullable */
} gleam_closure_t;

/* ---------------------------------------------------------------------------
 * Allocator
 * ------------------------------------------------------------------------ */

/* Allocate `bytes` zeroed, GC-tracked. Pointers inside the allocation will be
 * scanned. Use this for structs that may contain pointers to other GC values
 * (which is most of them). */
void *gleam_alloc(size_t bytes);

/* Allocate `bytes` zeroed, GC-tracked but NOT scanned for pointers. Use for
 * leaf data like string bodies or bit-array byte buffers. */
void *gleam_alloc_atomic(size_t bytes);

/* Initialise the GC. Generated `main` calls this exactly once before running
 * any Gleam code. */
void gleam_init(void);

/* ---------------------------------------------------------------------------
 * Panics & runtime errors
 * ------------------------------------------------------------------------ */

/* Print `msg` to stderr and abort. Used for `panic`, `todo`, and exhaustive
 * pattern-match failures. */
__attribute__((noreturn))
void gleam_panic(gleam_string_t msg);

__attribute__((noreturn))
void gleam_unreachable(const char *site);

/* ---------------------------------------------------------------------------
 * I/O (minimum needed for hello world)
 *
 * Real I/O lives in `@external(c, ...)` declarations in `gleam_stdlib`'s C
 * port. These two are exposed here so the compiler's generated entrypoint
 * and `echo` builtin can produce output without depending on stdlib.
 * ------------------------------------------------------------------------ */

void gleam_io_print(gleam_string_t s);
void gleam_io_println(gleam_string_t s);
void gleam_io_print_error(gleam_string_t s);

#ifdef __cplusplus
}
#endif

#endif /* GLEAM_PRELUDE_H */
