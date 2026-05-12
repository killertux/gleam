//! Snapshot coverage for top-level `pub const` module constants.
//!
//! Each constant is emitted once as a `static const` (for trivially
//! representable types) or a `static` cached value (for compound
//! types built at first use). References from function bodies and
//! guards resolve to that single definition.

use crate::assert_c;

#[test]
fn module_constant_int() {
    assert_c!(
        "pub const x: Int = 42

pub fn read() -> Int {
  x
}
"
    );
}

#[test]
fn module_constant_string() {
    assert_c!(
        "pub const greeting: String = \"hello\"

pub fn say() -> String {
  greeting
}
"
    );
}

#[test]
fn module_constant_tuple() {
    assert_c!(
        "pub const pair: #(Int, Int) = #(1, 2)

pub fn read() -> #(Int, Int) {
  pair
}
"
    );
}
