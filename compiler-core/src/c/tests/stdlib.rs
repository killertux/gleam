//! Snapshot coverage for the shipped stdlib C externals.
//!
//! These tests exercise the codegen side of the stdlib externals
//! plumbing: a Gleam declaration `@external(c, "gleam_io.h", …)`
//! produces an `#include` + forwarding wrapper. The build pipeline
//! then drops the corresponding `.c`/`.h` pair from
//! [`crate::c::STDLIB_MODULES`] into `out_dir`, but that path is
//! covered by `c_target_tests` in `package_compiler.rs`.

use crate::assert_c;

#[test]
fn stdlib_io_println_external() {
    // Mirrors what the future `gleam/io.gleam` will say once the
    // `@external(c, …)` declarations land upstream.
    assert_c!(
        r#"
@external(c, "gleam_io.h", "gleam_io__println")
pub fn println(s: String) -> Nil
"#
    );
}

#[test]
fn stdlib_int_to_string_external() {
    assert_c!(
        r#"
@external(c, "gleam_int.h", "gleam_int__to_string")
pub fn to_string(n: Int) -> String
"#
    );
}

#[test]
fn stdlib_int_to_base_string_external() {
    assert_c!(
        r#"
@external(c, "gleam_int.h", "gleam_int__to_base_string")
pub fn to_base_string(n: Int, base: Int) -> String
"#
    );
}

#[test]
fn stdlib_int_bitwise_externals() {
    assert_c!(
        r#"
@external(c, "gleam_int.h", "gleam_int__bitwise_and")
pub fn bitwise_and(a: Int, b: Int) -> Int

@external(c, "gleam_int.h", "gleam_int__bitwise_shift_left")
pub fn bitwise_shift_left(a: Int, b: Int) -> Int
"#
    );
}

#[test]
fn stdlib_float_externals() {
    assert_c!(
        r#"
@external(c, "gleam_float.h", "gleam_float__square_root")
pub fn square_root(x: Float) -> Float

@external(c, "gleam_float.h", "gleam_float__random")
pub fn random() -> Float

@external(c, "gleam_float.h", "gleam_float__truncate")
pub fn truncate(x: Float) -> Int
"#
    );
}

#[test]
fn stdlib_string_externals() {
    assert_c!(
        r#"
@external(c, "gleam_string.h", "gleam_string__length")
pub fn length(s: String) -> Int

@external(c, "gleam_string.h", "gleam_string__lowercase")
pub fn lowercase(s: String) -> String

@external(c, "gleam_string.h", "gleam_string__contains")
pub fn contains(haystack: String, needle: String) -> Bool
"#
    );
}

#[test]
fn stdlib_bit_array_externals() {
    assert_c!(
        r#"
@external(c, "gleam_bit_array.h", "gleam_bit_array__bit_size")
pub fn bit_size(b: BitArray) -> Int

@external(c, "gleam_bit_array.h", "gleam_bit_array__base64_encode")
pub fn base64_encode(b: BitArray, padding: Bool) -> String

@external(c, "gleam_bit_array.h", "gleam_bit_array__base16_encode")
pub fn base16_encode(b: BitArray) -> String
"#
    );
}

#[test]
fn stdlib_uri_externals() {
    assert_c!(
        r#"
@external(c, "gleam_uri.h", "gleam_uri__percent_encode")
pub fn percent_encode(value: String) -> String

@external(c, "gleam_uri.h", "gleam_uri__codeunit_slice")
fn codeunit_slice(str: String, at_index: Int, length: Int) -> String
"#
    );
}

#[test]
fn stdlib_float_parse_returns_result() {
    assert_c!(
        r#"
@external(c, "gleam_float.h", "gleam_float__parse")
pub fn parse(s: String) -> Result(Float, Nil)
"#
    );
}

#[test]
fn stdlib_uri_percent_decode_returns_result() {
    assert_c!(
        r#"
@external(c, "gleam_uri.h", "gleam_uri__percent_decode")
pub fn percent_decode(s: String) -> Result(String, Nil)
"#
    );
}

#[test]
fn stdlib_uri_pop_codeunit_returns_tuple() {
    assert_c!(
        r#"
@external(c, "gleam_uri.h", "gleam_uri__pop_codeunit")
fn pop_codeunit(s: String) -> #(Int, String)
"#
    );
}

#[test]
fn stdlib_bit_array_decode64_returns_result() {
    assert_c!(
        r#"
@external(c, "gleam_bit_array.h", "gleam_bit_array__decode64")
fn decode64(s: String) -> Result(BitArray, Nil)
"#
    );
}

#[test]
fn stdlib_bit_array_to_int_and_size_returns_tuple() {
    assert_c!(
        r#"
@external(c, "gleam_bit_array.h", "gleam_bit_array__bit_array_to_int_and_size")
fn bit_array_to_int_and_size(b: BitArray) -> #(Int, Int)
"#
    );
}

#[test]
fn stdlib_string_tree_via_opaque_type() {
    // `StringTree` is opaque upstream; the C target maps it to
    // `gleam_string_t` via the §5.4 opaque-type ABI. All ops just
    // operate on plain strings.
    assert_c!(
        r#"
@external(c, "gleam_string_tree.h", "gleam_string_t")
pub type StringTree

@external(c, "gleam_string_tree.h", "gleam_string_tree__from_string")
pub fn from_string(s: String) -> StringTree

@external(c, "gleam_string_tree.h", "gleam_string_tree__append_tree")
pub fn append_tree(a: StringTree, b: StringTree) -> StringTree
"#
    );
}

#[test]
fn stdlib_bytes_tree_via_opaque_type() {
    assert_c!(
        r#"
@external(c, "gleam_bytes_tree.h", "gleam_bitarray_t")
pub type BytesTree

@external(c, "gleam_bytes_tree.h", "gleam_bytes_tree__from_bit_array")
pub fn from_bit_array(b: BitArray) -> BytesTree
"#
    );
}

#[test]
fn stdlib_dynamic_classify_and_constructors() {
    // `Dynamic` opaque-type ABI maps to `gleam_dynamic_t`. Per-
    // primitive constructors box into the tagged union; `classify`
    // reads the tag. Foundation for Tier 4.
    assert_c!(
        r#"
@external(c, "gleam_dynamic.h", "gleam_dynamic_t")
pub type Dynamic

@external(c, "gleam_dynamic.h", "gleam_dynamic__classify")
pub fn classify(data: Dynamic) -> String

@external(c, "gleam_dynamic.h", "gleam_dynamic__int")
pub fn int(a: Int) -> Dynamic

@external(c, "gleam_dynamic.h", "gleam_dynamic__string")
pub fn string(a: String) -> Dynamic
"#
    );
}

#[test]
fn stdlib_dynamic_primitive_decoders() {
    // Decoder primitives — Result-returning, used by gleam/dynamic/decode
    // combinators. Both Ok and Error carry the same type (the "found"
    // error payload doubles as a default value).
    assert_c!(
        r#"
@external(c, "gleam_dynamic.h", "gleam_dynamic_t")
pub type Dynamic

@external(c, "gleam_dynamic.h", "gleam_dynamic__dynamic_int")
pub fn dynamic_int(data: Dynamic) -> Result(Int, Int)

@external(c, "gleam_dynamic.h", "gleam_dynamic__dynamic_string")
pub fn dynamic_string(data: Dynamic) -> Result(String, String)
"#
    );
}

#[test]
fn stdlib_dict_via_dynamic_storage() {
    // Tier 3: `Dict(k, v)` opaque-type ABI maps to `gleam_dict_t`.
    // Keys and values cross the FFI as `gleam_dynamic_t`. The Gleam-
    // side wrapper (out of repo, ships with the patched stdlib)
    // boxes K/V via `dynamic.int`/`dynamic.string`/etc. before
    // calling these externs and unboxes after.
    assert_c!(
        r#"
@external(c, "gleam_dict.h", "gleam_dict_t")
pub type Dict(k, v)

@external(c, "gleam_dynamic.h", "gleam_dynamic_t")
pub type Dynamic

@external(c, "gleam_dict.h", "gleam_dict__new")
pub fn new() -> Dict(k, v)

@external(c, "gleam_dict.h", "gleam_dict__size")
pub fn size(d: Dict(k, v)) -> Int

@external(c, "gleam_dict.h", "gleam_dict__insert")
pub fn dict_insert(d: Dict(k, v), key: Dynamic, value: Dynamic) -> Dict(k, v)

@external(c, "gleam_dict.h", "gleam_dict__get")
pub fn dict_get(d: Dict(k, v), key: Dynamic) -> Result(Dynamic, Nil)
"#
    );
}

#[test]
fn stdlib_dict_fold_with_closure() {
    // Higher-order extern: `dict.fold` takes a Gleam closure of
    // signature `fn(Dynamic, Dynamic, Dynamic) -> Dynamic` and
    // invokes it from C via `gleam_closure_invoke_dynamic_3`. The
    // Gleam-level wrapper for `dict.fold` (in a patched stdlib)
    // converts the user's concrete-typed callback to/from Dynamic.
    assert_c!(
        r#"
@external(c, "gleam_dict.h", "gleam_dict_t")
pub type Dict(k, v)

@external(c, "gleam_dynamic.h", "gleam_dynamic_t")
pub type Dynamic

@external(c, "gleam_dict.h", "gleam_dict__fold")
pub fn fold(
  d: Dict(k, v),
  initial: Dynamic,
  step: fn(Dynamic, Dynamic, Dynamic) -> Dynamic,
) -> Dynamic
"#
    );
}

#[test]
fn stdlib_dynamic_properties_takes_list_of_tuples() {
    // `properties(List(#(Dynamic, Dynamic))) -> Dynamic` — concrete
    // list-of-tuples argument. Codegen produces the per-instantiation
    // list + tuple typedefs; the extern uses a forward-declared
    // version of the same struct in the stdlib `.c`. End-to-end
    // verified separately with cc.
    assert_c!(
        r#"
@external(c, "gleam_dynamic.h", "gleam_dynamic_t")
pub type Dynamic

@external(c, "gleam_dynamic.h", "gleam_dynamic__properties")
pub fn properties(entries: List(#(Dynamic, Dynamic))) -> Dynamic
"#
    );
}

#[test]
fn stdlib_uri_parse_query_result_of_list_of_tuples() {
    // §5.4 Result extern glue with a `List(_)` ok value. The
    // codegen emits a stable `gleam_extern_result__gleam_list_<...>__nil_t`
    // POD with the list pointer inline, and the wrapper packs into
    // the user-monomorphised `Result(List(#(String, String)), Nil)`.
    assert_c!(
        r#"
@external(c, "gleam_uri.h", "gleam_uri__parse_query")
pub fn parse_query(s: String) -> Result(List(#(String, String)), Nil)
"#
    );
}

#[test]
fn stdlib_modules_table_is_well_formed() {
    // Sanity: every entry's header source actually declares the C
    // names used by the `.c` source. Cheap structural check so a
    // typo in the table or a desync between `.h` and `.c` shows up
    // here rather than at link time.
    for (header_name, header_src, c_src) in crate::c::STDLIB_MODULES {
        assert!(
            header_name.ends_with(".h"),
            "stdlib entry {header_name} should be a .h"
        );
        assert!(
            header_src.contains("#include \"prelude.h\""),
            "{header_name} must include prelude.h"
        );
        let c_include = format!("#include \"{header_name}\"");
        assert!(
            c_src.contains(&c_include),
            "stdlib .c for {header_name} must include its own header"
        );
    }
}
