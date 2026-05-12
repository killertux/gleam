//! Codegen for the prelude `Result(T, E)` type.
//!
//! Mirrors the user-types per-instantiation emission: each distinct
//! `(T, E)` pair yields its own typedef, `Ok` / `Error` constructors,
//! and `_eq`. See AGENTS.md §5.4.

use crate::assert_c;

#[test]
fn result_int_nil_ok() {
    assert_c!(
        r#"
pub fn make_ok() -> Result(Int, Nil) {
  Ok(42)
}
"#
    );
}

#[test]
fn result_int_nil_error() {
    assert_c!(
        r#"
pub fn make_error() -> Result(Int, Nil) {
  Error(Nil)
}
"#
    );
}

#[test]
fn external_returning_result() {
    // §5.4 Result-returning extern glue. The codegen emits a stable
    // `gleam_extern_result__int__nil_t` struct, declares the extern
    // returning it, and wraps the call into per-instantiation
    // `gleam__Ok__int_nil` / `gleam__Error__int_nil` constructors.
    assert_c!(
        r#"
@external(c, "gleam_int.h", "gleam_int__parse")
pub fn parse(s: String) -> Result(Int, Nil)
"#
    );
}

#[test]
fn external_returning_result_dedup() {
    // Two externals returning Result(Int, Nil) must share a single
    // `gleam_extern_result__int__nil_t` typedef in the same TU.
    assert_c!(
        r#"
@external(c, "gleam_int.h", "gleam_int__parse")
pub fn parse(s: String) -> Result(Int, Nil)

@external(c, "gleam_int.h", "gleam_int__parse_base")
pub fn parse_base(s: String, base: Int) -> Result(Int, Nil)
"#
    );
}

#[test]
fn result_distinct_instantiations() {
    assert_c!(
        r#"
pub fn one() -> Result(Int, Nil) { Ok(1) }
pub fn two() -> Result(String, Nil) { Ok("two") }
"#
    );
}
