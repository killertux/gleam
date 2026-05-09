//! Snapshot coverage for `let` bindings and block expressions. Blocks
//! lower to GCC/clang statement-expressions today (a known portability
//! caveat — see the C codegen module docs).

use crate::assert_c;

#[test]
fn function_with_let_binding() {
    assert_c!(
        "pub fn double(x: Int) -> Int {
  let y = x + x
  y
}
"
    );
}

#[test]
fn multiple_let_bindings() {
    assert_c!(
        "pub fn pyth(a: Int, b: Int) -> Int {
  let aa = a * a
  let bb = b * b
  aa + bb
}
"
    );
}

#[test]
fn let_referring_to_earlier_binding() {
    assert_c!(
        "pub fn step(x: Int) -> Int {
  let a = x + 1
  let b = a + 1
  let c = b + 1
  c
}
"
    );
}

#[test]
fn block_expression_as_value() {
    // Block expressions are statement-expressions in C.
    assert_c!(
        "pub fn boxed(x: Int) -> Int {
  let inner = {
    let y = x + 1
    y * 2
  }
  inner
}
"
    );
}
