/* C externals for `gleam/io`.
 *
 * Each function here has the mangled name `gleam_io__<gleam_fn_name>`
 * (matching what `@external(c, "gleam_io.h", "gleam_io__<fn>")` on the
 * Gleam side points at). Bodies forward to the runtime primitives
 * declared in `prelude.h`.
 *
 * This file is shipped with the compiler and written into the package
 * out_dir on demand — see `PackageCompiler::perform_c_codegen`.
 */
#ifndef GLEAM_STDLIB_IO_H
#define GLEAM_STDLIB_IO_H

#include "prelude.h"

gleam_nil_t gleam_io__print(gleam_string_t s);
gleam_nil_t gleam_io__println(gleam_string_t s);
gleam_nil_t gleam_io__print_error(gleam_string_t s);
gleam_nil_t gleam_io__println_error(gleam_string_t s);

#endif
