//! §5.4 — verify that externs taking and returning `List(T)` with a
//! concrete element type work through the standard codegen path.
//!
//! No new infrastructure is needed: `List(T)` already lowers to the
//! per-element-type linked cons cell (`gleam_list_<T> *`), and the
//! standard extern wrapper just passes/returns that pointer. The
//! stdlib `.c` declares the matching struct locally; the stdlib `.h`
//! forward-declares it for the user's translation unit.

use crate::assert_c;

#[test]
fn external_taking_list_of_concrete() {
    assert_c!(
        r#"
@external(c, "gleam_bit_array.h", "gleam_bit_array__concat")
pub fn concat(xs: List(BitArray)) -> BitArray
"#
    );
}

#[test]
fn external_returning_list_of_concrete() {
    assert_c!(
        r#"
@external(c, "gleam_string_tree.h", "gleam_string_tree__split")
pub fn split(s: String, on: String) -> List(String)
"#
    );
}
