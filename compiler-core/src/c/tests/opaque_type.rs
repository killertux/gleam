//! §5.4 opaque-type C representation.
//!
//! A type declared with `@external(c, "header.h", "c_typedef")` and
//! no Gleam-side constructors maps to the user-supplied C typedef.
//! Codegen emits no struct for it; `render_type` rewrites every
//! reference to the declared C name; the header is `#include`'d
//! automatically.

use crate::assert_c;

#[test]
fn opaque_type_render_as_external_typedef() {
    // `StringTree` is rendered as `gleam_string_t` everywhere — in
    // function signatures, in tuple field types, etc. The type itself
    // emits no struct.
    assert_c!(
        r#"
@external(c, "gleam_string_tree.h", "gleam_string_t")
pub type StringTree

pub fn passthrough(t: StringTree) -> StringTree {
  t
}
"#
    );
}

#[test]
fn opaque_type_used_in_extern() {
    // Extern declared to take and return the opaque type. The
    // wrapper has the user-typedef'd signature so the stdlib's
    // handwritten C function lines up with the codegen ABI.
    assert_c!(
        r#"
@external(c, "gleam_string_tree.h", "gleam_string_t")
pub type StringTree

@external(c, "gleam_string_tree.h", "gleam_string_tree__lowercase")
pub fn lowercase(t: StringTree) -> StringTree
"#
    );
}
