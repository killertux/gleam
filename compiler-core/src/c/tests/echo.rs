//! Snapshot coverage for the `echo` builtin.
//!
//! `echo <expr>` binds the value to a temp, prints it to stderr via
//! `gleam_io_print_error` (using the matching `_to_string` prelude
//! helper), and yields the original value. `echo <expr> as <msg>`
//! prepends the message string.

use crate::assert_c;

#[test]
fn echo_int() {
    assert_c!(
        "pub fn run() -> Int {
  echo 42
}
"
    );
}

#[test]
fn echo_string_with_message() {
    assert_c!(
        "pub fn run() -> String {
  echo \"hello\" as \"greeting\"
}
"
    );
}

#[test]
fn echo_in_let_binding() {
    assert_c!(
        "pub fn run() -> Int {
  let x = echo 10
  x + 1
}
"
    );
}

#[test]
fn echo_tuple_inspector() {
    // Composite types get a per-instantiation `inspect_<tag>`
    // helper registered on first reference. The echo call site
    // dispatches to it; the function body chains
    // `gleam_string_concat` calls over each element.
    assert_c!(
        "pub fn run() -> #(Int, Int) {
  echo #(1, 2)
}
"
    );
}

#[test]
fn echo_list_inspector() {
    assert_c!(
        "pub fn run() -> List(Int) {
  echo [1, 2, 3]
}
"
    );
}

#[test]
fn echo_custom_type_inspector() {
    assert_c!(
        "pub type Shape {
  Circle(Float)
  Square(side: Float)
  Nothing
}

pub fn run(s: Shape) -> Shape {
  echo s
}
"
    );
}

#[test]
fn echo_nested_tuple_with_list() {
    // Walks two levels of composite types, so the inspector
    // worklist must drain both the outer tuple and the inner list.
    assert_c!(
        "pub fn run() -> #(Int, List(Int)) {
  echo #(42, [1, 2])
}
"
    );
}
