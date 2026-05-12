//! Snapshot coverage for destructuring `let` patterns.
//!
//! `let #(a, b) = pair` and `let Wibble(x) = w` reuse the
//! exhaustiveness `CompiledCase` to walk a single-path decision tree
//! and emit one C `let` per bound name. `let assert` adds a runtime
//! check that panics on mismatch.

use crate::assert_c;

#[test]
fn let_tuple_destructure() {
    assert_c!(
        "pub fn first(pair: #(Int, Int)) -> Int {
  let #(a, _) = pair
  a
}
"
    );
}

#[test]
fn let_single_variant_destructure() {
    assert_c!(
        "pub type Box {
  Box(value: Int)
}

pub fn unbox(b: Box) -> Int {
  let Box(v) = b
  v
}
"
    );
}

#[test]
fn let_nested_tuple() {
    assert_c!(
        "pub fn deep(t: #(Int, #(Int, Int))) -> Int {
  let #(a, #(b, _)) = t
  a + b
}
"
    );
}

#[test]
fn let_assert_multi_variant() {
    assert_c!(
        "pub type Maybe {
  Some(Int)
  None
}

pub fn unwrap(m: Maybe) -> Int {
  let assert Some(x) = m
  x
}
"
    );
}
