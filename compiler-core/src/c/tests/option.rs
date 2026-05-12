//! Codegen for the `gleam/option` `Option(a)` type. Unlike `Result`,
//! `Option` isn't a prelude type — it ships in the `gleam/option`
//! module. It still benefits from the per-instantiation typedef +
//! constructor emission path that the codegen uses for any
//! user-defined parametric custom type.

use crate::assert_c_with_deps;

const OPTION_MODULE_SOURCE: &str = r#"
pub type Option(a) {
  Some(a)
  None
}
"#;

#[test]
fn option_some_int() {
    assert_c_with_deps!(
        vec![("gleam_stdlib", "gleam/option", OPTION_MODULE_SOURCE)],
        r#"
import gleam/option.{type Option, None, Some}

pub fn make() -> Option(Int) {
  Some(42)
}
"#
    );
}

#[test]
fn option_none() {
    assert_c_with_deps!(
        vec![("gleam_stdlib", "gleam/option", OPTION_MODULE_SOURCE)],
        r#"
import gleam/option.{type Option, None}

pub fn nothing() -> Option(Int) {
  None
}
"#
    );
}

#[test]
fn option_pattern_match() {
    assert_c_with_deps!(
        vec![("gleam_stdlib", "gleam/option", OPTION_MODULE_SOURCE)],
        r#"
import gleam/option.{type Option, None, Some}

pub fn unwrap_or_zero(o: Option(Int)) -> Int {
  case o {
    Some(n) -> n
    None -> 0
  }
}
"#
    );
}
