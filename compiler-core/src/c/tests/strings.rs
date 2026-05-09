//! Snapshot coverage for string literals, concatenation, equality.
//! UTF-8 escaping correctness is also unit-tested in `super`.

use crate::assert_c;

#[test]
fn function_returning_string_literal() {
    assert_c!(
        "pub fn greeting() -> String {
  \"hello\"
}
"
    );
}

#[test]
fn string_concatenation() {
    // The `<>` operator lowers to `gleam_string_concat` from the prelude.
    assert_c!(
        "pub fn full_name(first: String, last: String) -> String {
  first <> \" \" <> last
}
"
    );
}

#[test]
fn string_equality() {
    // `==` on String must use the prelude's `gleam_string_eq`, not C's `==`.
    assert_c!(
        "pub fn matches(a: String, b: String) -> Bool { a == b }
"
    );
}

#[test]
fn string_inequality() {
    assert_c!(
        "pub fn differ(a: String, b: String) -> Bool { a != b }
"
    );
}

#[test]
fn string_with_escape_sequences() {
    assert_c!(
        "pub fn raw() -> String {
  \"line1\\nline2\\ttab\"
}
"
    );
}

#[test]
fn string_with_quote_and_backslash() {
    assert_c!(
        "pub fn weird() -> String {
  \"she said \\\"hi\\\"\"
}
"
    );
}

#[test]
fn string_with_unicode() {
    // Non-ASCII bytes must round-trip via hex-byte escapes in the C
    // string literal.
    assert_c!(
        "pub fn greeting() -> String {
  \"héllo\"
}
"
    );
}
