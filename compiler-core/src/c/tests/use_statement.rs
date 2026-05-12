//! Snapshot coverage for the `use` sugar.
//!
//! Gleam's `use` desugars into a continuation-passing function call
//! by the type checker, but it keeps the `Statement::Use` wrapper in
//! the typed AST. The C backend now recurses into `use_.call` and
//! emits the wrapped expression just like a plain `Expression`
//! statement (mirroring the JS/Erlang backends).

use crate::assert_c;

#[test]
fn use_statement_lowers_to_call() {
    // `use x <- with_x` desugars to `with_x(fn(x) { x + 1 })`; the
    // codegen now follows `Statement::Use.call` and emits the
    // desugared call as the function body's tail expression.
    assert_c!(
        "fn with_x(callback: fn(Int) -> Int) -> Int {
  callback(42)
}

pub fn run() -> Int {
  use x <- with_x
  x + 1
}
"
    );
}
