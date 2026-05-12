//! Snapshot coverage for `..base, field: value` record updates.
//!
//! The type checker desugars these into a constructor call where
//! overridden fields carry the new values and the rest read from the
//! base via `RecordAccess`. The C lowering is thin: optionally bind
//! the base to a `_record` temp via a statement-expression, then
//! emit a normal constructor call.

use crate::assert_c;

#[test]
fn record_update_var_base() {
    // Base is already a `Var`, so no temp binding is needed.
    assert_c!(
        "pub type Person {
  Person(name: String, age: Int)
}

pub fn rename(p: Person, n: String) -> Person {
  Person(..p, name: n)
}
"
    );
}

#[test]
fn record_update_expression_base() {
    // Base is a function call — the type checker inserts a
    // `record_assignment` so the same value isn't evaluated twice.
    assert_c!(
        "pub type Box {
  Box(value: Int, tag: String)
}

pub fn make_default() -> Box {
  Box(value: 0, tag: \"x\")
}

pub fn relabel(label: String) -> Box {
  Box(..make_default(), tag: label)
}
"
    );
}

#[test]
fn record_update_multiple_fields() {
    assert_c!(
        "pub type Point {
  Point(x: Int, y: Int, z: Int)
}

pub fn translate(p: Point) -> Point {
  Point(..p, x: p.x + 1, y: p.y + 1)
}
"
    );
}
