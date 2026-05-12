//! Snapshot coverage for `case` / pattern-matching lowering.
//!
//! Lowering is via `BodyEmitter::lower_case` in `c.rs`, which produces
//! a GCC statement-expression containing nested `if`/`else` chains
//! over the decision tree.

use crate::assert_c;

#[test]
fn case_int_literals_with_catch_all() {
    assert_c!(
        "pub fn classify(n: Int) -> Int {
  case n {
    0 -> 0
    1 -> 1
    _ -> 2
  }
}
"
    );
}

#[test]
fn case_string_literal() {
    assert_c!(
        "pub fn greet(s: String) -> String {
  case s {
    \"hello\" -> \"hi\"
    _ -> \"unknown\"
  }
}
"
    );
}

#[test]
fn case_bool_variants() {
    assert_c!(
        "pub fn flip(b: Bool) -> Bool {
  case b {
    True -> False
    False -> True
  }
}
"
    );
}

#[test]
fn case_variable_binding() {
    assert_c!(
        "pub fn add_one(n: Int) -> Int {
  case n {
    x -> x + 1
  }
}
"
    );
}

#[test]
fn case_tuple_destructure() {
    assert_c!(
        "pub fn first(pair: #(Int, Int)) -> Int {
  case pair {
    #(a, _) -> a
  }
}
"
    );
}

#[test]
fn case_list_empty_and_cons() {
    assert_c!(
        "pub fn head_or_zero(items: List(Int)) -> Int {
  case items {
    [] -> 0
    [first, ..] -> first
  }
}
"
    );
}

#[test]
fn case_custom_type_variants() {
    assert_c!(
        "pub type Shape {
  Circle(Float)
  Square(side: Float)
}

pub fn area(shape: Shape) -> Float {
  case shape {
    Circle(r) -> r *. r
    Square(side: s) -> s *. s
  }
}
"
    );
}

#[test]
fn case_guard_on_int_binding() {
    // `n if n > 0` checks the pattern-bound name in the guard,
    // then runs the body only when the guard is true.
    assert_c!(
        "pub fn classify(n: Int) -> Int {
  case n {
    x if x > 0 -> 1
    _ -> 0
  }
}
"
    );
}

#[test]
fn case_guard_compound_boolean() {
    assert_c!(
        "pub fn between(n: Int) -> Bool {
  case n {
    x if x >= 0 && x <= 10 -> True
    _ -> False
  }
}
"
    );
}

#[test]
fn case_guard_with_negation() {
    assert_c!(
        "pub fn is_safe(b: Bool) -> Bool {
  case b {
    v if !v -> True
    _ -> False
  }
}
"
    );
}

#[test]
fn case_guard_field_access() {
    // FieldAccess inside a guard: `cat.age > 0` reads a record
    // field of the pattern-bound value.
    assert_c!(
        "pub type Cat {
  Cat(name: String, age: Int)
}

pub fn is_kitten(c: Cat) -> Bool {
  case c {
    cat if cat.age < 2 -> True
    _ -> False
  }
}
"
    );
}

#[test]
fn case_guard_module_select_constant() {
    // ModuleSelect on a module-level constant inlines the literal
    // value at the guard site.
    assert_c!(
        "pub const threshold: Int = 42

pub fn over(n: Int) -> Bool {
  case n {
    x if x > threshold -> True
    _ -> False
  }
}
"
    );
}

#[test]
fn case_guard_record_constant_multi_arg() {
    // `Constant::Record` in a guard with multiple constructor args
    // compiles to a call into the auto-generated `static inline`
    // factory function. Args themselves go back through the
    // constant renderer so nesting works.
    assert_c!(
        "pub type Cat {
  Cat(name: String, age: Int)
}

pub const default_cat: Cat = Cat(\"Mittens\", 0)

pub fn is_default(c: Cat) -> Bool {
  case c {
    cat if cat == default_cat -> True
    _ -> False
  }
}
"
    );
}

#[test]
fn case_guard_list_constant() {
    // `Constant::List` in a guard lowers to a chain of
    // `<list_struct>_cons` calls terminating at `(<list_struct>*)0`
    // for the empty tail.
    assert_c!(
        "pub const trio: List(Int) = [1, 2, 3]

pub fn is_trio(xs: List(Int)) -> Bool {
  case xs {
    list if list == trio -> True
    _ -> False
  }
}
"
    );
}

#[test]
fn case_guard_bit_array_constant() {
    // `Constant::BitArray` in a guard folds to the same
    // `gleam_bitarray_new((const uint8_t[]){…}, N)` shape as
    // expression-level bit-array literals.
    assert_c!(
        "pub const magic: BitArray = <<0xFF, \"ab\":utf8>>

pub fn is_magic(b: BitArray) -> Bool {
  case b {
    bs if bs == magic -> True
    _ -> False
  }
}
"
    );
}

#[test]
fn case_guard_string_concatenation_constant() {
    // A constant `<>` chain of string literals folds to a single
    // `GLEAM_STRING_LITERAL("...")` at codegen time.
    assert_c!(
        "pub const greeting: String = \"hello, \" <> \"world\"

pub fn is_greeting(s: String) -> Bool {
  case s {
    x if x == greeting -> True
    _ -> False
  }
}
"
    );
}

#[test]
fn case_guard_field_access_multi_variant() {
    // Guard FieldAccess on a multi-variant record dispatches on the
    // tag at runtime — the same ternary chain as `RecordAccess`.
    assert_c!(
        "pub type Animal {
  Dog(name: String, age: Int)
  Cat(name: String, age: Int)
}

pub fn adult(a: Animal) -> Bool {
  case a {
    pet if pet.age >= 1 -> True
    _ -> False
  }
}
"
    );
}

#[test]
fn case_nullary_only_variants() {
    assert_c!(
        "pub type Light {
  Red
  Green
  Yellow
}

pub fn next(light: Light) -> Light {
  case light {
    Red -> Green
    Green -> Yellow
    Yellow -> Red
  }
}
"
    );
}

#[test]
fn case_float_literal() {
    assert_c!(
        "pub fn classify(x: Float) -> Int {
  case x {
    0.0 -> 0
    1.5 -> 1
    _ -> 2
  }
}
"
    );
}

#[test]
fn case_string_prefix() {
    // `<>` patterns desugar to `RuntimeCheck::StringPrefix` —
    // emit a `gleam_string_starts_with` test plus a tail
    // accessor that views the rest of the byte buffer.
    assert_c!(
        "pub fn strip(s: String) -> String {
  case s {
    \"hello \" <> rest -> rest
    _ -> s
  }
}
"
    );
}
