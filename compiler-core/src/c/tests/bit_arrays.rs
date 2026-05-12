//! Snapshot coverage for `<<…>>` bit-array literal lowering.
//!
//! v1 folds constant-byte segments (default int, sized int with a
//! multiple-of-8 size, utf8 strings) into a single `gleam_bitarray_new`
//! call. Non-constant segments fall back to `gleam_unreachable`.

use crate::assert_c;

#[test]
fn bit_array_empty() {
    assert_c!(
        "pub fn empty() -> BitArray {
  <<>>
}
"
    );
}

#[test]
fn bit_array_default_int_bytes() {
    assert_c!(
        "pub fn header() -> BitArray {
  <<1, 2, 3>>
}
"
    );
}

#[test]
fn bit_array_sized_int_big_endian() {
    assert_c!(
        "pub fn magic() -> BitArray {
  <<0xABCD:size(16), 0x42:size(8)>>
}
"
    );
}

#[test]
fn bit_array_sized_int_little_endian() {
    assert_c!(
        "pub fn magic() -> BitArray {
  <<0x1234:size(16)-little>>
}
"
    );
}

#[test]
fn bit_array_utf8_string_segment() {
    assert_c!(
        "pub fn greeting() -> BitArray {
  <<\"hi\":utf8>>
}
"
    );
}

#[test]
fn bit_array_string_default() {
    // A string-typed segment without a `:utf8` option still emits
    // raw UTF-8 bytes (Gleam infers the default for strings).
    assert_c!(
        "pub fn greeting() -> BitArray {
  <<\"hello\">>
}
"
    );
}

#[test]
fn bit_array_mixed_int_and_string() {
    assert_c!(
        "pub fn mixed() -> BitArray {
  <<0xFF, \"ab\":utf8, 0:size(16)>>
}
"
    );
}

#[test]
fn bit_array_pattern_empty() {
    assert_c!(
        "pub fn is_empty(b: BitArray) -> Bool {
  case b {
    <<>> -> True
    _ -> False
  }
}
"
    );
}

#[test]
fn bit_array_pattern_constant_byte_prefix() {
    assert_c!(
        "pub fn is_magic(b: BitArray) -> Bool {
  case b {
    <<0xFF, 0x42>> -> True
    _ -> False
  }
}
"
    );
}

#[test]
fn bit_array_pattern_with_rest() {
    assert_c!(
        "pub fn drop_tag(b: BitArray) -> BitArray {
  case b {
    <<0xAA, rest:bits>> -> rest
    _ -> <<>>
  }
}
"
    );
}

#[test]
fn bit_array_pattern_bind_int_segment() {
    assert_c!(
        "pub fn header_len(b: BitArray) -> Int {
  case b {
    <<len, _rest:bits>> -> len
    _ -> 0
  }
}
"
    );
}

#[test]
fn bit_array_pattern_bind_sized_int_segment() {
    assert_c!(
        "pub fn first_u16(b: BitArray) -> Int {
  case b {
    <<n:size(16), _rest:bits>> -> n
    _ -> 0
  }
}
"
    );
}

#[test]
fn bit_array_pattern_utf8_string_prefix() {
    assert_c!(
        "pub fn is_greeting(b: BitArray) -> Bool {
  case b {
    <<\"hi\":utf8, _rest:bits>> -> True
    _ -> False
  }
}
"
    );
}

#[test]
fn bit_array_pattern_bind_signed_int_segment() {
    assert_c!(
        "pub fn signed_byte(b: BitArray) -> Int {
  case b {
    <<n:signed-size(8), _rest:bits>> -> n
    _ -> 0
  }
}
"
    );
}

#[test]
fn bit_array_pattern_bind_signed_int_le() {
    assert_c!(
        "pub fn signed_i16_le(b: BitArray) -> Int {
  case b {
    <<n:signed-size(16)-little, _rest:bits>> -> n
    _ -> 0
  }
}
"
    );
}

#[test]
fn bit_array_pattern_bind_f64_segment() {
    assert_c!(
        "pub fn first_double(b: BitArray) -> Float {
  case b {
    <<x:float-size(64), _rest:bits>> -> x
    _ -> 0.0
  }
}
"
    );
}

#[test]
fn bit_array_pattern_bind_float_after_variable_prefix() {
    // The float lives behind a variable-byte prefix, so the
    // read's *offset* is only known at runtime. The codegen
    // should route through `gleam_bitarray_read_float_bits_be`.
    assert_c!(
        "pub fn double_after_prefix(prefix_size: Int, b: BitArray) -> Float {
  case b {
    <<_prefix:size(prefix_size)-bits, x:float-size(64), _rest:bits>> -> x
    _ -> 0.0
  }
}
"
    );
}

#[test]
fn bit_array_pattern_bind_float_with_variable_size() {
    // The `:size` value is itself a runtime variable. The
    // codegen routes through `gleam_bitarray_read_float_bits_be`
    // which asserts {32,64} at runtime.
    assert_c!(
        "pub fn read_float(sz: Int, b: BitArray) -> Float {
  case b {
    <<x:float-size(sz), _rest:bits>> -> x
    _ -> 0.0
  }
}
"
    );
}

#[test]
fn bit_array_pattern_bind_f32_little_endian() {
    assert_c!(
        "pub fn first_float_le(b: BitArray) -> Float {
  case b {
    <<x:float-size(32)-little, _rest:bits>> -> x
    _ -> 0.0
  }
}
"
    );
}

#[test]
fn bit_array_pattern_outside_variable_size_emits_non_negative_check() {
    // Using a function argument as the segment size triggers the
    // `ReadSizeIsNotNegative` runtime check (since an outside
    // variable could be negative). The check now lowers to
    // `(len) >= 0` instead of falling back to the runtime trap.
    assert_c!(
        "pub fn first(len: Int, b: BitArray) -> Int {
  case b {
    <<_payload:size(len), _:bits>> -> len
    _ -> 0
  }
}
"
    );
}

#[test]
fn bit_array_pattern_variable_size_int_binding() {
    // Variable-sized Int segment using an outside variable as the
    // size. Lowers to `gleam_bitarray_read_uint_bits_be` so the bit
    // count can be supplied at runtime; byte alignment is asserted
    // inside the helper.
    assert_c!(
        "pub fn read(len: Int, b: BitArray) -> Int {
  case b {
    <<n:size(len), _:bits>> -> n
    _ -> 0
  }
}
"
    );
}

#[test]
fn bit_array_pattern_variable_size_bits_binding() {
    // Variable-sized `:bits` slice → `gleam_bitarray_take_bits`.
    assert_c!(
        "pub fn take(len: Int, b: BitArray) -> BitArray {
  case b {
    <<chunk:size(len)-bits, _:bits>> -> chunk
    _ -> <<>>
  }
}
"
    );
}

#[test]
fn bit_array_variable_int_segment() {
    // Default-size (8 bit, big-endian) variable int segment lowers
    // to a `gleam_bitarray_from_int_be` call.
    assert_c!(
        "pub fn wrap(n: Int) -> BitArray {
  <<n>>
}
"
    );
}

#[test]
fn bit_array_variable_int_segment_with_size_and_endianness() {
    assert_c!(
        "pub fn pack(n: Int) -> BitArray {
  <<n:size(16)-little>>
}
"
    );
}

#[test]
fn bit_array_variable_string_segment() {
    assert_c!(
        "pub fn wrap(s: String) -> BitArray {
  <<s:utf8>>
}
"
    );
}

#[test]
fn bit_array_mixed_constant_and_variable_segments() {
    // Leading + trailing constant bytes coalesce around the
    // variable segment; the codegen chains `gleam_bitarray_concat`.
    assert_c!(
        "pub fn frame(n: Int) -> BitArray {
  <<0x42, n, 0x00>>
}
"
    );
}

#[test]
fn bit_array_native_endian_int_segment() {
    // Native endianness depends on the host: the runtime helper
    // picks BE or LE via `__BYTE_ORDER__`. The codegen always
    // routes through `gleam_bitarray_from_int_native`.
    assert_c!(
        "pub fn wrap(n: Int) -> BitArray {
  <<n:size(32)-native>>
}
"
    );
}

#[test]
fn bit_array_variable_size_float_segment() {
    // The float size is a runtime variable. The codegen routes
    // through `gleam_bitarray_from_float_be_bits`, which asserts
    // `bit_size ∈ {32, 64}` at runtime.
    assert_c!(
        "pub fn pack(x: Float, sz: Int) -> BitArray {
  <<x:float-size(sz)>>
}
"
    );
}

#[test]
fn bit_array_half_precision_float_segment() {
    // 16-bit half-precision float; the runtime helper encodes the
    // sign / exponent / mantissa as IEEE-754 binary16.
    assert_c!(
        "pub fn half(x: Float) -> BitArray {
  <<x:float-size(16)>>
}
"
    );
}

#[test]
fn bit_array_utf8_codepoint_segment() {
    // A single Unicode codepoint encoded as 1-4 UTF-8 bytes by the
    // runtime helper. `UtfCodepoint` is the opaque Gleam type whose
    // C representation is `gleam_utf_codepoint_t` (`uint32_t`).
    assert_c!(
        "fn codepoint() -> UtfCodepoint { todo }

pub fn one() -> BitArray {
  let cp = codepoint()
  <<cp:utf8_codepoint>>
}
"
    );
}

#[test]
fn bit_array_utf8_codepoint_pattern_binding() {
    // Pattern matching with a variable utf8_codepoint binding. The
    // C codegen used to drop the encoding by the time it reached
    // exhaustiveness — see AGENTS.md §5.4. Now it threads through
    // `UtfCodepointEncoding` and dispatches to the right runtime helper.
    assert_c!(
        r#"
pub fn first(b: BitArray) -> Int {
  case b {
    <<cp:utf8_codepoint, _:bits>> -> 1
    _ -> 0
  }
}
"#
    );
}

#[test]
fn bit_array_utf16_codepoint_pattern_binding() {
    assert_c!(
        r#"
pub fn first(b: BitArray) -> Int {
  case b {
    <<cp:utf16_codepoint, _:bits>> -> 1
    _ -> 0
  }
}
"#
    );
}

#[test]
fn bit_array_utf32_codepoint_pattern_binding_little() {
    assert_c!(
        r#"
pub fn first(b: BitArray) -> Int {
  case b {
    <<cp:utf32_codepoint-little, _:bits>> -> 1
    _ -> 0
  }
}
"#
    );
}

#[test]
fn bit_array_utf16_codepoint_segment_little_endian() {
    assert_c!(
        "fn codepoint() -> UtfCodepoint { todo }

pub fn one() -> BitArray {
  let cp = codepoint()
  <<cp:utf16_codepoint-little>>
}
"
    );
}

#[test]
fn bit_array_utf32_codepoint_segment() {
    assert_c!(
        "fn codepoint() -> UtfCodepoint { todo }

pub fn one() -> BitArray {
  let cp = codepoint()
  <<cp:utf32_codepoint>>
}
"
    );
}

#[test]
fn bit_array_utf16_string_segment() {
    // Default UTF-16 is big-endian. The helper walks the input's
    // UTF-8 bytes, decodes one codepoint at a time, and re-encodes
    // each as a UTF-16 code unit (surrogate pair for non-BMP).
    assert_c!(
        "pub fn wide(s: String) -> BitArray {
  <<s:utf16>>
}
"
    );
}

#[test]
fn bit_array_utf16_little_endian_string_segment() {
    assert_c!(
        "pub fn wide(s: String) -> BitArray {
  <<s:utf16-little>>
}
"
    );
}

#[test]
fn bit_array_utf32_string_segment() {
    assert_c!(
        "pub fn wide(s: String) -> BitArray {
  <<s:utf32>>
}
"
    );
}

#[test]
fn bit_array_utf32_native_endian_string_segment() {
    assert_c!(
        "pub fn wide(s: String) -> BitArray {
  <<s:utf32-native>>
}
"
    );
}

#[test]
fn bit_array_sub_byte_constant_size_literal() {
    // 3-bit literal segment. Constant-folding doesn't apply
    // (non-multiple-of-8 size), so it routes through
    // `gleam_bitarray_from_int_be_bits` which now supports
    // sub-byte sizes by writing MSB-first.
    assert_c!(
        "pub fn three_bits(n: Int) -> BitArray {
  <<n:3>>
}
"
    );
}

#[test]
fn bit_array_sub_byte_pattern_read() {
    // Read a 3-bit prefix from a bit array. The decision-tree
    // bit-array read goes through `gleam_bitarray_read_uint_bits_be`
    // which now handles sub-byte sizes.
    assert_c!(
        "pub fn first_three(b: BitArray) -> Int {
  case b {
    <<x:3, _:bits>> -> x
    _ -> 0
  }
}
"
    );
}

#[test]
fn bit_array_variable_size_int_segment() {
    // The size is a runtime variable; the codegen routes through
    // the `_bits` helper which asserts byte alignment at runtime.
    assert_c!(
        "pub fn pack(n: Int, sz: Int) -> BitArray {
  <<n:size(sz)>>
}
"
    );
}

#[test]
fn bit_array_variable_size_int_segment_little_endian() {
    assert_c!(
        "pub fn pack(n: Int, sz: Int) -> BitArray {
  <<n:size(sz)-little>>
}
"
    );
}

#[test]
fn bit_array_float_segment_default_size() {
    // Default float size is 64 bits, big-endian. Routes through
    // `gleam_bitarray_from_float_be(..., 8)`.
    assert_c!(
        "pub fn wrap(x: Float) -> BitArray {
  <<x:float>>
}
"
    );
}

#[test]
fn bit_array_float_segment_f32_little_endian() {
    assert_c!(
        "pub fn pack(x: Float) -> BitArray {
  <<x:float-size(32)-little>>
}
"
    );
}

#[test]
fn bit_array_float_segment_native_endian() {
    assert_c!(
        "pub fn pack(x: Float) -> BitArray {
  <<x:float-size(64)-native>>
}
"
    );
}

#[test]
fn bit_array_passthrough_bitarray_segment() {
    assert_c!(
        "pub fn wrap(payload: BitArray) -> BitArray {
  <<0xAA, payload:bits>>
}
"
    );
}
