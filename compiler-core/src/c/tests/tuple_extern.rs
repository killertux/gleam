//! §5.4 tuple-returning extern glue.
//!
//! For each `@external(c, …)` whose return type is a tuple, the
//! codegen emits a stable `gleam_extern_tuple__T1__T2_t` POD typedef
//! (same field layout as the user-monomorphised tuple struct),
//! redeclares the extern returning it, and wraps the call into a
//! field-by-field copy into the user struct.

use crate::assert_c;

#[test]
fn external_returning_tuple_int_string() {
    assert_c!(
        r#"
@external(c, "some.h", "split")
pub fn split(s: String) -> #(Int, String)
"#
    );
}

#[test]
fn external_returning_tuple_dedup() {
    assert_c!(
        r#"
@external(c, "some.h", "a")
pub fn a() -> #(Int, Int)

@external(c, "some.h", "b")
pub fn b() -> #(Int, Int)
"#
    );
}

#[test]
fn external_returning_tuple_three_elements() {
    assert_c!(
        r#"
@external(c, "some.h", "triple")
pub fn triple() -> #(Int, Float, String)
"#
    );
}
