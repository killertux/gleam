/* C externals for `gleam/io`. See `gleam_io.h`. */
#include "gleam_io.h"

#include <stdio.h>

gleam_nil_t gleam_io__print(gleam_string_t s) {
    gleam_io_print(s);
    return gleam_nil;
}

gleam_nil_t gleam_io__println(gleam_string_t s) {
    gleam_io_println(s);
    return gleam_nil;
}

gleam_nil_t gleam_io__print_error(gleam_string_t s) {
    gleam_io_print_error(s);
    return gleam_nil;
}

gleam_nil_t gleam_io__println_error(gleam_string_t s) {
    fwrite(s.bytes, 1, s.len, stderr);
    fputc('\n', stderr);
    return gleam_nil;
}
