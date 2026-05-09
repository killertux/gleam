//! Snapshot coverage for boolean operations: `&&` / `||` short-circuit,
//! `!` negation, and the prelude constants `True` / `False`.

use crate::assert_c;

#[test]
fn function_returning_bool_with_negation() {
    assert_c!(
        "pub fn flip(x: Bool) -> Bool {
  !x
}
"
    );
}

#[test]
fn boolean_and_short_circuits() {
    assert_c!(
        "pub fn both(a: Bool, b: Bool) -> Bool { a && b }
"
    );
}

#[test]
fn boolean_or_short_circuits() {
    assert_c!(
        "pub fn either(a: Bool, b: Bool) -> Bool { a || b }
"
    );
}

#[test]
fn boolean_constants_true_false() {
    // `True` and `False` come from the prelude — at the C level they
    // map to `(gleam_bool_t)true` / `(gleam_bool_t)false`.
    assert_c!(
        "pub fn always_true() -> Bool { True }

pub fn always_false() -> Bool { False }
"
    );
}

#[test]
fn boolean_combination() {
    // Gleam doesn't permit bare parenthesised grouping; use a block
    // expression to force the precedence.
    assert_c!(
        "pub fn complex(a: Bool, b: Bool, c: Bool) -> Bool {
  a && { b || !c }
}
"
    );
}
