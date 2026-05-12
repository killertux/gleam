//! Snapshot coverage for non-generic custom types: tagged-enum +
//! union emission, per-variant `static inline` constructors, nullary
//! constructors as runtime calls, and `RecordAccess` /
//! `PositionalAccess` on single-constructor types.
//!
//! Generic / parametric custom types (`Result(a, b)` and friends) are
//! deferred until monomorphisation drives codegen — see AGENTS.md
//! §5.6.

use crate::assert_c;

#[test]
fn single_constructor_with_labelled_fields() {
    // The struct, tag enum, constructor inline function, and the
    // call site in `make` should all line up.
    assert_c!(
        "pub type Cat {
  Cat(name: String, age: Int)
}

pub fn make() -> Cat { Cat(name: \"kitty\", age: 3) }
"
    );
}

#[test]
fn single_constructor_with_positional_fields() {
    assert_c!(
        "pub type Pair {
  Pair(Int, Int)
}

pub fn build() -> Pair { Pair(1, 2) }
"
    );
}

#[test]
fn record_access_on_single_constructor() {
    // Field access falls back to variant 0 when there is exactly
    // one constructor — no inferred variant required.
    assert_c!(
        "pub type Cat {
  Cat(name: String, age: Int)
}

pub fn name(c: Cat) -> String { c.name }

pub fn age(c: Cat) -> Int { c.age }
"
    );
}

#[test]
fn enum_with_only_nullary_variants() {
    // No payloads anywhere → no `as_` union, just the tag.
    assert_c!(
        "pub type Color {
  Red
  Green
  Blue
}

pub fn ruby() -> Color { Red }

pub fn emerald() -> Color { Green }
"
    );
}

#[test]
fn mixed_payload_variants() {
    assert_c!(
        "pub type Shape {
  Circle(Float)
  Square(side: Float)
  Nothing
}

pub fn unit_circle() -> Shape { Circle(1.0) }

pub fn unit_square() -> Shape { Square(side: 1.0) }

pub fn nothing() -> Shape { Nothing }
"
    );
}

#[test]
fn record_access_on_multi_variant_shared_label() {
    // Both variants carry a labelled `name` field of the same type,
    // so `.name` is allowed on the parent type without static
    // variant inference. The codegen should dispatch on `tag` at
    // runtime, evaluating the receiver exactly once.
    assert_c!(
        "pub type Animal {
  Cat(name: String, lives: Int)
  Dog(name: String, friendly: Bool)
}

pub fn name_of(a: Animal) -> String { a.name }
"
    );
}

#[test]
fn variant_with_string_payload() {
    // Strings are `gleam_string_t` (a struct), so the variant's
    // payload struct must hold the literal by value and the
    // `_eq` dispatch must route to `gleam_string_eq`.
    assert_c!(
        "pub type Tagged {
  Tagged(String)
  Untagged
}

pub fn label(s: String) -> Tagged { Tagged(s) }
"
    );
}

#[test]
fn self_recursive_custom_type() {
    // A variant payload that holds the parent type by value is boxed
    // through a GC-allocated pointer to break the otherwise infinite
    // struct size. Reads (pattern destructure / field access) on a
    // self-recursive field are not yet wired through — see AGENTS.md
    // §5.3.
    assert_c!(
        "pub type IntTree {
  Leaf(Int)
  Node(IntTree, IntTree)
}

pub fn singleton(n: Int) -> IntTree { Leaf(n) }

pub fn join(left: IntTree, right: IntTree) -> IntTree { Node(left, right) }
"
    );
}

#[test]
fn self_recursive_pattern_match() {
    // Pattern-matching on a self-recursive variant binds `left` /
    // `right` to the boxed parent values. The decision-tree
    // destructure must deref through the pointer at the binding
    // site so downstream `sum_tree` calls see plain `IntTree`s.
    assert_c!(
        "pub type IntTree {
  Leaf(Int)
  Node(IntTree, IntTree)
}

pub fn sum_tree(t: IntTree) -> Int {
  case t {
    Leaf(n) -> n
    Node(left, right) -> sum_tree(left) + sum_tree(right)
  }
}
"
    );
}

#[test]
fn variant_with_list_payload() {
    // The variant `_eq` needs to call `gleam_list_int_eq`, which is
    // defined later in the header. Headers now forward-declare every
    // `_eq` helper before any body, so the cross-reference resolves.
    assert_c!(
        "pub type Bag {
  Bag(List(Int))
  Empty
}

pub fn collect(xs: List(Int)) -> Bag { Bag(xs) }
"
    );
}

#[test]
fn generic_type_single_instantiation() {
    // Single-param parametric type, one instantiation: emit the
    // specialised typedef + constructor under the per-instantiation
    // mangled name.
    assert_c!(
        "pub type Box(a) {
  Box(a)
}

pub fn wrap_int(n: Int) -> Box(Int) { Box(n) }
"
    );
}

#[test]
fn generic_type_multiple_instantiations() {
    // Two instantiations of the same generic type emit two
    // distinct specialised typedefs / constructors / `_eq`s.
    assert_c!(
        "pub type Box(a) {
  Box(a)
}

pub fn wrap_int(n: Int) -> Box(Int) { Box(n) }

pub fn wrap_string(s: String) -> Box(String) { Box(s) }
"
    );
}

#[test]
fn generic_type_pattern_match() {
    // Pattern destructure should bind through the per-instantiation
    // registry: `Box(n)` matches `Box(Int)`, binding `n: Int`.
    assert_c!(
        "pub type Box(a) {
  Box(a)
}

pub fn unbox(b: Box(Int)) -> Int {
  let Box(n) = b
  n
}
"
    );
}

#[test]
fn generic_type_record_access() {
    // `.value` field access on the same instantiation routes
    // through the substituted variant info.
    assert_c!(
        "pub type Box(a) {
  Box(value: a)
}

pub fn read(b: Box(Int)) -> Int { b.value }
"
    );
}

#[test]
fn generic_type_two_params() {
    // Two-parameter generic. The instantiation suffix lists both
    // args in source order so `Pair(Int, String)` and
    // `Pair(String, Int)` get distinct C symbols.
    assert_c!(
        "pub type Pair(a, b) {
  Pair(a, b)
}

pub fn make() -> Pair(Int, String) { Pair(1, \"hi\") }
"
    );
}

#[test]
fn many_nullary_one_with_payload() {
    // Three nullary tags + one with a payload. Verifies the union
    // still appears (because at least one variant has a payload)
    // and the nullary constructors don't bother filling it in.
    assert_c!(
        "pub type Event {
  Click(Int)
  Move
  Quit
  Resize
}

pub fn at(x: Int) -> Event { Click(x) }

pub fn done() -> Event { Quit }
"
    );
}

#[test]
fn custom_type_in_tuple_and_list() {
    // Cross-aggregate exercise: `Cat` appears as a tuple field and a
    // list element, so the typedef must precede both the tuple
    // struct definition and the list cons helper.
    assert_c!(
        "pub type Cat {
  Cat(name: String)
}

pub fn pair_them() -> #(Cat, Cat) { #(Cat(\"a\"), Cat(\"b\")) }

pub fn herd() -> List(Cat) { [Cat(\"a\"), Cat(\"b\"), Cat(\"c\")] }
"
    );
}
