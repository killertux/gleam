//! Snapshot coverage for integer and float arithmetic, comparisons, and
//! the divide-by-zero / modulo-by-zero guards required by Gleam semantics.

use crate::assert_c;

#[test]
fn integer_addition() {
    assert_c!(
        "pub fn add(a: Int, b: Int) -> Int { a + b }
"
    );
}

#[test]
fn integer_subtraction_multiplication() {
    // Gleam doesn't permit bare parenthesised grouping; use a block
    // expression to force the precedence.
    assert_c!(
        "pub fn arith(a: Int, b: Int) -> Int { { a - b } * a }
"
    );
}

#[test]
fn integer_division_guards_zero() {
    // `/` on Int returns 0 for division by zero in Gleam — the codegen
    // must emit a guard expression (`b == 0 ? 0 : a / b`).
    assert_c!(
        "pub fn safe_div(a: Int, b: Int) -> Int { a / b }
"
    );
}

#[test]
fn integer_remainder_guards_zero() {
    assert_c!(
        "pub fn safe_rem(a: Int, b: Int) -> Int { a % b }
"
    );
}

#[test]
fn integer_negation() {
    assert_c!(
        "pub fn negate(x: Int) -> Int { -x }
"
    );
}

#[test]
fn integer_comparisons() {
    assert_c!(
        "pub fn check(a: Int, b: Int) -> Bool { a < b }

pub fn check_eq(a: Int, b: Int) -> Bool { a >= b }
"
    );
}

#[test]
fn float_arithmetic() {
    assert_c!(
        "pub fn quadrant(x: Float, y: Float) -> Float {
  x *. y +. 1.0
}
"
    );
}

#[test]
fn float_division_guards_zero() {
    assert_c!(
        "pub fn safe_fdiv(a: Float, b: Float) -> Float { a /. b }
"
    );
}

#[test]
fn float_comparisons() {
    assert_c!(
        "pub fn lt(a: Float, b: Float) -> Bool { a <. b }
"
    );
}

#[test]
fn equality_on_int() {
    assert_c!(
        "pub fn eq(a: Int, b: Int) -> Bool { a == b }
"
    );
}
