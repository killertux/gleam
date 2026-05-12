//! Snapshot coverage for bare references to module-level functions
//! and constructors as values.
//!
//! When a function or multi-arity constructor escapes its call
//! position (`let f = my_fn`, `apply(my_fn, 1)`, etc.) the codegen
//! boxes it into a `gleam_closure_t` whose `.fn` points at a per-
//! callee shim with the `(void *env, args...)` shape closures need.
//! Nullary constructors stay direct (they're values, not functions).

use crate::assert_c;

#[test]
fn function_used_as_value() {
    assert_c!(
        "pub fn inc(n: Int) -> Int { n + 1 }

pub fn use_inc() -> fn(Int) -> Int {
  inc
}
"
    );
}

#[test]
fn function_passed_to_higher_order() {
    assert_c!(
        "pub fn apply(f: fn(Int) -> Int, x: Int) -> Int { f(x) }

pub fn add_one(n: Int) -> Int { n + 1 }

pub fn run() -> Int {
  apply(add_one, 10)
}
"
    );
}

#[test]
fn multi_arity_constructor_as_value() {
    assert_c!(
        "pub type Pair {
  Pair(Int, Int)
}

pub fn factory() -> fn(Int, Int) -> Pair {
  Pair
}
"
    );
}

#[test]
fn nullary_constructor_stays_direct() {
    // `Empty` is a value, not a function — should call the
    // constructor inline, not box it.
    assert_c!(
        "pub type Maybe {
  Some(Int)
  Empty
}

pub fn nothing() -> Maybe { Empty }
"
    );
}
