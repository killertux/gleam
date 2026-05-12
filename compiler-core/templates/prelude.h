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

#include <math.h>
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
bool           gleam_string_starts_with(gleam_string_t s, gleam_string_t prefix);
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

/* Unicode codepoint. Carries the codepoint value in its native
 * range (0 - 0x10FFFF). The `UtfCodepoint` Gleam type is opaque to
 * user code; the C representation matches the storage used by the
 * `:utf*_codepoint` bit-array segment helpers. */
typedef uint32_t gleam_utf_codepoint_t;

typedef struct {
    size_t   bit_size;     /* total size in bits */
    size_t   bit_offset;   /* offset into rawBuffer where the data starts */
    size_t   byte_size;    /* size of rawBuffer in bytes */
    uint8_t *raw_buffer;   /* GC-allocated; possibly shared between slices */
} gleam_bitarray_t;

gleam_bitarray_t gleam_bitarray_new(const uint8_t *bytes, size_t len);
gleam_bitarray_t gleam_bitarray_concat(gleam_bitarray_t a, gleam_bitarray_t b);

/* Single-segment constructors used by the codegen when a `<<...>>`
 * literal contains a variable-valued segment. Each returns a freshly
 * GC-allocated, byte-aligned `gleam_bitarray_t` carrying the
 * requested representation; downstream segments are concatenated via
 * `gleam_bitarray_concat`. `byte_size` is the number of low-order
 * bytes of `value` to emit (commonly 1, 2, 4, or 8). */
gleam_bitarray_t gleam_bitarray_from_int_be(gleam_int_t value, size_t byte_size);
gleam_bitarray_t gleam_bitarray_from_int_le(gleam_int_t value, size_t byte_size);
/* Picks BE or LE at host runtime via `__BYTE_ORDER__`. Used by
 * `:native`-tagged int segments — endianness can't be folded at
 * compile time because the host's order is unknown at codegen. */
gleam_bitarray_t gleam_bitarray_from_int_native(gleam_int_t value, size_t byte_size);
/* Bit-keyed variants used when the segment's `:size` is a runtime
 * expression. Each asserts that `bit_size` is a multiple of 8 and
 * forwards to the byte-keyed helper above; sub-byte alignment traps
 * via `gleam_unreachable`. */
gleam_bitarray_t gleam_bitarray_from_int_be_bits(gleam_int_t value, size_t bit_size);
gleam_bitarray_t gleam_bitarray_from_int_le_bits(gleam_int_t value, size_t bit_size);
gleam_bitarray_t gleam_bitarray_from_int_native_bits(gleam_int_t value, size_t bit_size);
/* Float-segment constructors. `byte_size` must be 4 (single precision)
 * or 8 (double precision); other sizes trap via `gleam_unreachable`.
 * The double argument is narrowed to `float` for 4-byte writes. */
gleam_bitarray_t gleam_bitarray_from_float_be(gleam_float_t value, size_t byte_size);
gleam_bitarray_t gleam_bitarray_from_float_le(gleam_float_t value, size_t byte_size);
gleam_bitarray_t gleam_bitarray_from_float_native(gleam_float_t value, size_t byte_size);
/* Bit-keyed variants used when `:size` is itself a runtime
 * expression. Each asserts `bit_size` is 32 or 64 at runtime and
 * delegates to the byte-keyed helper above. */
gleam_bitarray_t gleam_bitarray_from_float_be_bits(gleam_float_t value, size_t bit_size);
gleam_bitarray_t gleam_bitarray_from_float_le_bits(gleam_float_t value, size_t bit_size);
gleam_bitarray_t gleam_bitarray_from_float_native_bits(gleam_float_t value, size_t bit_size);

gleam_bitarray_t gleam_bitarray_from_string(gleam_string_t s);
/* UTF-16 / UTF-32 string segment encoders. Each walks the source's
 * UTF-8 bytes, decodes one codepoint at a time, and re-encodes it
 * in the requested wide form. UTF-16 emits a surrogate pair for any
 * codepoint above the BMP. Native variants pick BE/LE at host
 * compile time via `__BYTE_ORDER__`. The input is assumed to be
 * well-formed UTF-8 (Gleam strings always are). */
gleam_bitarray_t gleam_bitarray_from_string_utf16_be(gleam_string_t s);
gleam_bitarray_t gleam_bitarray_from_string_utf16_le(gleam_string_t s);
gleam_bitarray_t gleam_bitarray_from_string_utf16_native(gleam_string_t s);
gleam_bitarray_t gleam_bitarray_from_string_utf32_be(gleam_string_t s);
gleam_bitarray_t gleam_bitarray_from_string_utf32_le(gleam_string_t s);
gleam_bitarray_t gleam_bitarray_from_string_utf32_native(gleam_string_t s);

/* Single-codepoint segment encoders. UTF-8 emits 1-4 bytes; UTF-16
 * emits 2 (BMP) or 4 (surrogate pair) bytes; UTF-32 always emits 4
 * bytes. The argument is a `gleam_utf_codepoint_t`, which Gleam
 * obtains through `string.utf_codepoint` (an external) — guaranteed
 * to hold a valid codepoint. */
gleam_bitarray_t gleam_bitarray_from_utf8_codepoint(gleam_utf_codepoint_t cp);
gleam_bitarray_t gleam_bitarray_from_utf16_codepoint_be(gleam_utf_codepoint_t cp);
gleam_bitarray_t gleam_bitarray_from_utf16_codepoint_le(gleam_utf_codepoint_t cp);
gleam_bitarray_t gleam_bitarray_from_utf16_codepoint_native(gleam_utf_codepoint_t cp);
gleam_bitarray_t gleam_bitarray_from_utf32_codepoint_be(gleam_utf_codepoint_t cp);
gleam_bitarray_t gleam_bitarray_from_utf32_codepoint_le(gleam_utf_codepoint_t cp);
gleam_bitarray_t gleam_bitarray_from_utf32_codepoint_native(gleam_utf_codepoint_t cp);

/* Variable-width codepoint reads used by `<<cp:utf8_codepoint, ..rest>>`
 * style patterns. The size returned (`*consumed_bits`) lets the decision
 * tree advance the read cursor for the next segment.
 *
 * On a malformed sequence the helpers return U+FFFD and consume the
 * minimum unit (1 byte / 2 bytes / 4 bytes); pattern-match code paths
 * are expected to additionally check codepoint validity if needed.
 *
 * All assume byte-aligned bit_offset (callers can `gleam_unreachable`
 * otherwise — the codegen does the same for variable-width float reads).
 */
gleam_utf_codepoint_t gleam_bitarray_read_utf8_codepoint(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits);
gleam_utf_codepoint_t gleam_bitarray_read_utf16_codepoint_be(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits);
gleam_utf_codepoint_t gleam_bitarray_read_utf16_codepoint_le(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits);
gleam_utf_codepoint_t gleam_bitarray_read_utf16_codepoint_native(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits);
gleam_utf_codepoint_t gleam_bitarray_read_utf32_codepoint_be(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits);
gleam_utf_codepoint_t gleam_bitarray_read_utf32_codepoint_le(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits);
gleam_utf_codepoint_t gleam_bitarray_read_utf32_codepoint_native(
    gleam_bitarray_t b, size_t bit_offset, size_t *consumed_bits);
gleam_bitarray_t gleam_bitarray_slice(gleam_bitarray_t b, size_t bit_offset,
                                      size_t bit_size);
bool             gleam_bitarray_eq(gleam_bitarray_t a, gleam_bitarray_t b);

/* Pattern-match helpers — used by the decision tree for `<<...>>` patterns.
 * All assume byte-aligned offsets and sizes (the codegen falls back to
 * `gleam_unreachable` for sub-byte alignment in v1). */

/* Returns the byte at `byte_offset` from the start of the bit array's
 * logical data window. Caller must ensure the access is in bounds. */
uint8_t          gleam_bitarray_byte_at(gleam_bitarray_t b, size_t byte_offset);

/* Returns `true` iff the `len` bytes starting at `byte_offset` match
 * `expected` exactly. */
bool             gleam_bitarray_bytes_match(gleam_bitarray_t b, size_t byte_offset,
                                            const uint8_t *expected, size_t len);

/* Returns the `byte_len`-byte slice starting at `byte_offset` as a new
 * bit array (shares the underlying buffer). */
gleam_bitarray_t gleam_bitarray_take(gleam_bitarray_t b, size_t byte_offset,
                                     size_t byte_len);

/* Returns the suffix from `byte_offset` to the end as a new bit array
 * (shares the underlying buffer). */
gleam_bitarray_t gleam_bitarray_rest(gleam_bitarray_t b, size_t byte_offset);

/* Reads a `byte_len`-byte unsigned big-endian integer at `byte_offset`.
 * `byte_len` must be 1..=8. */
gleam_int_t      gleam_bitarray_read_uint_be(gleam_bitarray_t b, size_t byte_offset,
                                             size_t byte_len);

/* Same as above, but little-endian. */
gleam_int_t      gleam_bitarray_read_uint_le(gleam_bitarray_t b, size_t byte_offset,
                                             size_t byte_len);

/* Signed-integer reads. Same constraints as `_uint_` but the result is
 * sign-extended from `byte_len * 8` bits. */
gleam_int_t      gleam_bitarray_read_int_be(gleam_bitarray_t b, size_t byte_offset,
                                            size_t byte_len);
gleam_int_t      gleam_bitarray_read_int_le(gleam_bitarray_t b, size_t byte_offset,
                                            size_t byte_len);

/* Bit-offset / bit-size wrappers around the byte readers, used by
 * patterns with a variable segment size. Each requires both offset
 * and size to be byte-multiples at runtime; otherwise it panics via
 * `gleam_unreachable` (sub-byte alignment is a TODO). */
gleam_int_t      gleam_bitarray_read_uint_bits_be(gleam_bitarray_t b, size_t bit_offset,
                                                  size_t bit_size);
gleam_int_t      gleam_bitarray_read_uint_bits_le(gleam_bitarray_t b, size_t bit_offset,
                                                  size_t bit_size);
gleam_int_t      gleam_bitarray_read_int_bits_be(gleam_bitarray_t b, size_t bit_offset,
                                                 size_t bit_size);
gleam_int_t      gleam_bitarray_read_int_bits_le(gleam_bitarray_t b, size_t bit_offset,
                                                 size_t bit_size);

/* Bit-level slice helpers — store the offset / size directly in the
 * resulting `gleam_bitarray_t` window. Used for patterns where the
 * segment size depends on a variable (e.g. `<<payload:size(n)>>`). */
gleam_bitarray_t gleam_bitarray_take_bits(gleam_bitarray_t b, size_t bit_offset,
                                          size_t bit_size);
gleam_bitarray_t gleam_bitarray_rest_bits(gleam_bitarray_t b, size_t bit_offset);

/* IEEE-754 float reads. `byte_offset` must be byte-aligned with the
 * bit array's data window. */
gleam_float_t    gleam_bitarray_read_f32_be(gleam_bitarray_t b, size_t byte_offset);
gleam_float_t    gleam_bitarray_read_f32_le(gleam_bitarray_t b, size_t byte_offset);
gleam_float_t    gleam_bitarray_read_f64_be(gleam_bitarray_t b, size_t byte_offset);
gleam_float_t    gleam_bitarray_read_f64_le(gleam_bitarray_t b, size_t byte_offset);

/* Bit-keyed float reads. Used when either `:size` or the segment's
 * starting offset is only known at run time. Each asserts that the
 * `bit_offset` is byte-aligned and that `bit_size` is 32 or 64;
 * sub-byte alignment or any other size traps via `gleam_unreachable`. */
gleam_float_t    gleam_bitarray_read_float_bits_be(gleam_bitarray_t b,
                                                    size_t bit_offset,
                                                    size_t bit_size);
gleam_float_t    gleam_bitarray_read_float_bits_le(gleam_bitarray_t b,
                                                    size_t bit_offset,
                                                    size_t bit_size);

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
