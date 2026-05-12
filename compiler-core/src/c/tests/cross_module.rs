//! Snapshot coverage for cross-module type references. The C
//! backend now resolves `Type::Named` whose module is different
//! from the current one to that module's mangled typedef and emits
//! an `#include "<safe_module>.h"` so the typedef is visible at
//! compile time.

use crate::{assert_c_with_deps, assert_c_with_external_deps};

#[test]
fn cross_module_named_type_in_signature() {
    let deps = vec![(
        "pet",
        "pet",
        "pub type Cat {
  Cat(name: String)
}
",
    )];
    assert_c_with_deps!(
        deps,
        "import pet

pub fn rename(c: pet.Cat, new_name: String) -> pet.Cat {
  case c {
    pet.Cat(_) -> pet.Cat(new_name)
  }
}
"
    );
}

#[test]
fn cross_module_record_access() {
    // RecordAccess on a value whose type is defined in another
    // in-package module: the foreign-type registry seeded by
    // `module_with_siblings` lets the field accessor resolve.
    let deps = vec![(
        "pet",
        "pet",
        "pub type Cat {
  Cat(name: String, age: Int)
}
",
    )];
    assert_c_with_deps!(
        deps,
        "import pet

pub fn age(c: pet.Cat) -> Int {
  c.age
}
"
    );
}

#[test]
fn cross_module_pattern_destructure() {
    // Pattern matching on a cross-module variant emits the same
    // shape as same-module variants (tag check + field bindings).
    let deps = vec![(
        "pet",
        "pet",
        "pub type Cat {
  Cat(name: String, age: Int)
}
",
    )];
    assert_c_with_deps!(
        deps,
        "import pet

pub fn name_of(c: pet.Cat) -> String {
  case c {
    pet.Cat(n, _) -> n
  }
}
"
    );
}

#[test]
fn cross_package_record_access_via_interface() {
    // Exercise the cross-*package* code path: the dep's typedef
    // information reaches codegen through its `ModuleInterface`,
    // not through a sibling typed AST.
    let deps = vec![(
        "other_pkg",
        "thirdparty/animal",
        "pub type Animal {
  Dog(name: String, age: Int)
  Cat(name: String, age: Int)
}
",
    )];
    assert_c_with_external_deps!(
        deps,
        "import thirdparty/animal

pub fn name_of(a: animal.Animal) -> String {
  a.name
}
"
    );
}

#[test]
fn cross_module_named_type_inside_tuple() {
    let deps = vec![(
        "pet",
        "pet",
        "pub type Cat {
  Cat(name: String)
}
",
    )];
    assert_c_with_deps!(
        deps,
        "import pet

pub fn pair(c: pet.Cat) -> #(pet.Cat, Int) {
  #(c, 0)
}
"
    );
}

#[test]
fn cross_package_generic_function_specialised_in_root() {
    // A dependency package defines a generic identity function; the
    // root package calls it at concrete types. The C codegen runs
    // the mono pass over the *combined* function table (dep + root)
    // and emits one specialised C function per discovered
    // instantiation in the root module's output. Without the
    // cross-package typed AST being threaded through, these calls
    // would fall back to the unspecialised name and fail to link.
    let deps = vec![(
        "utils",
        "utils",
        "pub fn id(x: a) -> a { x }
",
    )];
    crate::assert_c_with_cross_package_deps!(
        deps,
        "import utils

pub fn use_int() -> Int { utils.id(42) }

pub fn use_string() -> String { utils.id(\"hi\") }
"
    );
}
