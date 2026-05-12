//! Snapshot coverage for the `assert` statement.
//!
//! `assert <bool>` lowers to `if (!cond) gleam_panic(...);` with a
//! default message; `assert <bool> as <msg>` uses the user-supplied
//! string expression as the panic argument.

use crate::assert_c;

#[test]
fn assert_simple_condition() {
    assert_c!(
        "pub fn check(x: Int) -> Nil {
  assert x > 0
}
"
    );
}

#[test]
fn assert_with_message() {
    assert_c!(
        "pub fn check(x: Int) -> Nil {
  assert x > 0 as \"x must be positive\"
}
"
    );
}

#[test]
fn assert_in_sequence() {
    assert_c!(
        "pub fn run(x: Int, y: Int) -> Int {
  assert x > 0
  assert y > 0
  x + y
}
"
    );
}
