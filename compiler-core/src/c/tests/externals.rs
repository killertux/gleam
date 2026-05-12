//! Snapshot coverage for `@external(c, "header.h", "fn")`.
//!
//! Each external becomes:
//! - an `#include "header.h"` at the top of the `.c`,
//! - a thin wrapper with the mangled Gleam signature that forwards
//!   into the user-supplied C function.

use crate::assert_c;

#[test]
fn external_c_function_with_args() {
    assert_c!(
        r#"
@external(c, "math.h", "sqrt")
pub fn sqrt(x: Float) -> Float
"#
    );
}

#[test]
fn external_c_function_no_args() {
    assert_c!(
        r#"
@external(c, "stdlib.h", "rand")
pub fn rand() -> Int
"#
    );
}

#[test]
fn external_c_alongside_other_target() {
    // Only the `c` external should affect C codegen; the erlang
    // external is invisible here.
    assert_c!(
        r#"
@external(erlang, "math", "sqrt")
@external(c, "math.h", "sqrt")
pub fn sqrt(x: Float) -> Float
"#
    );
}
