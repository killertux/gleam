//! Snapshot coverage for recursion. Self-recursion compiles via direct
//! self-calls today; tail-call optimisation (trampoline-via-loop) is a
//! follow-up — see the c.rs module docs for status.

use crate::assert_c;

#[test]
fn self_recursive_factorial() {
    // The codegen should emit a direct self-call. Once TCO lands the
    // body shape will change — that's exactly what the snapshot is
    // here to catch.
    assert_c!(
        "pub fn factorial(n: Int) -> Int {
  case n {
    0 -> 1
    _ -> n * factorial(n - 1)
  }
}
"
    );
}

#[test]
fn mutual_recursion_two_functions() {
    assert_c!(
        "pub fn is_even(n: Int) -> Bool {
  case n {
    0 -> True
    _ -> is_odd(n - 1)
  }
}

pub fn is_odd(n: Int) -> Bool {
  case n {
    0 -> False
    _ -> is_even(n - 1)
  }
}
"
    );
}
