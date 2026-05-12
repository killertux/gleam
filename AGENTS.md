# AGENTS.md — Gleam C Target

This document is the architectural reference for the **C compilation
target** added to the Gleam compiler. It complements `CONTRIBUTING.md`
(which covers the project at large) and is intended for both human
contributors and AI coding agents picking up work on the C backend.

If you're looking at this for the first time: scope, layout, and the
**Pending TODOs** table near the bottom are the three sections to read
before touching any code.

`CLAUDE.md` is a symbolic link to this file.

---

## 1. Scope

Gleam already compiles to two targets:

- **Erlang** — BEAM bytecode via the OTP toolchain (`compiler-core/src/erlang.rs`).
- **JavaScript** — ESM `.mjs` modules with a runtime prelude
  (`compiler-core/src/javascript.rs`).

The C target adds a third: **native binaries** built by shelling out to
`cc`, with no VM dependency. Architecturally the C backend is the closer
sibling of the JavaScript backend — both targets are imperative, lack
native pattern matching / ADTs / tail calls, and ship a hand-written
runtime/prelude alongside generated code.

### 1.1 Design decisions (locked)

| Concern         | Choice                                       | Rationale                                                                                                                   |
| --------------- | -------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------- |
| Memory          | **Boehm-Demers-Weiser GC** (`libgc`)         | Drop-in replacement for `malloc`. Conservative collector handles the C stack/heap automatically. Matches Gleam's GC semantics. |
| Generics        | **Monomorphisation**                         | One specialised C function per `(function, concrete_type_args)` pair. Faster runtime; idiomatic C; some binary bloat.       |
| Build output    | **Invoke `cc` → native binary**              | Configurable via `GLEAM_CC`. `-lgc` for the runtime. Library packages emit `.c`/`.h` only.                                  |
| `Int`           | **`int64_t`, overflow undefined**            | Pragmatic. Documented limit. (Full bignum is rejected scope.)                                                               |
| `Float`         | **`double`**                                 | Native IEEE-754.                                                                                                            |
| `String`        | **UTF-8, length-prefixed (`gleam_string_t`)** | No null terminators required. Equality and concat are runtime functions.                                                    |
| `Bool`          | **C `bool`** (via `<stdbool.h>`)             | One-byte storage; type alias `gleam_bool_t`.                                                                                |
| `Nil`           | **Zero-byte tag struct** (`gleam_nil_t`)     | Mostly elided; stays for type uniformity.                                                                                   |
| Lists           | Linked cons cells (per monomorphic instance) | Mirrors the natural Gleam shape. Future `O(1)` patterns possible, deferred.                                                  |
| Tuples          | Per-arity, per-instantiation `struct`        | Monomorphised.                                                                                                              |
| Custom types    | Tagged `enum` + `union` (per monomorphic instance) | One C type per `(GleamType, type_args)` instantiation.                                                                  |
| Closures        | `{ fn_ptr, env_ptr }` struct (`gleam_closure_t`) | Per-arity thunks forward env + args. Boxing across monomorphisation boundaries.                                          |
| Pattern match   | Decision tree → nested `if/else` on tags     | Mirror of `javascript::decision`.                                                                                           |
| Tail calls      | Trampoline (`while(1) { … continue; }`)     | Self-recursive only in v1; mirror of `javascript::expression`.                                                              |
| FFI             | `@external(c, "header.h", "fn_name")`        | `#include` the header in the module's `.c`. Native `.c`/`.h` sidecar files copied into build dir (mirror of Erlang `.erl`). |
| Modules         | Each Gleam module → `.c` + `.h`              | Symbol prefix: `gleam/list` → `gleam__list`. C identifier mangling per `c::mangle_ident`.                                   |
| Source maps     | **Not in v1**                                | Erlang doesn't ship them either.                                                                                            |
| Windows / MSVC  | **Not in v1**                                | Targets Unix + clang/gcc.                                                                                                   |

---

## 2. Code layout

### 2.1 Files added or modified for the C target

```
compiler-core/
├── src/
│   ├── build.rs                    Target::C variant + TargetCodegenConfiguration::C
│   ├── paths.rs                    build/{mode}/c/{pkg} path arm
│   ├── parse.rs                    Attributes::has_external_for / set_external_for stubs
│   ├── analyse.rs                  target_function_implementation Target::C arm
│   ├── format.rs                   @target(c) attribute formatting
│   ├── warning.rs                  Deprecated-shorthand C arm
│   ├── error.rs                    Runtime / unsupported-target / public-fn error arms
│   ├── type_/expression.rs         FunctionDefinition / Implementations target arms
│   ├── build/
│   │   ├── package_compiler.rs     perform_c_codegen + cc invocation + entrypoint shim
│   │   └── project_compiler.rs     Target::C → TargetCodegenConfiguration::C
│   ├── c.rs                        ★ C codegen entry point
│   ├── c/
│   │   ├── tests.rs                ★ Test harness, helper unit tests, assert_c! macro
│   │   └── tests/
│   │       ├── bindings.rs         let, blocks (4 tests)
│   │       ├── bools.rs            !, &&, ||, True/False (5 tests)
│   │       ├── functions.rs        Defs, params, header visibility (8 tests)
│   │       ├── module_select.rs    Module fns as values, higher-order, constructor-as-fn (4 tests)
│   │       ├── numbers.rs          Int/Float arith, comparisons, guards (10 tests)
│   │       ├── record_update.rs    ..base, field: value updates (3 tests)
│   │       ├── case.rs             Pattern matching: ints, floats, strings, string-prefix, bools, tuples, lists, variants, bindings, guards (incl. FieldAccess single + multi-variant, ModuleSelect-constant, multi-arg Record / List / BitArray / StringConcat constants) (20 tests)
│   │       ├── constants.rs        Top-level `pub const` getters (Int, String, Tuple) referenced from function bodies (3 tests)
│   │       ├── cross_module.rs     Cross-module typedef references + #include emission, RecordAccess + pattern destructure on sibling modules, cross-package access via ModuleInterface (5 tests)
│   │       ├── assertions.rs       assert statement: bool check, custom message (3 tests)
│   │       ├── bit_arrays.rs       `<<...>>` literals + patterns: empty, default int, sized int (BE/LE), utf8 strings, mixed, variable-segment fallback, empty/byte-prefix/rest/sized-int/utf8-prefix patterns, signed-int + f32/f64 slice bindings, ReadSizeIsNotNegative on outside-variable size, variable-size Int + `:bits` slice bindings (21 tests)
│   │       ├── closures.rs         Fn literals: capture, indirect call, returning closures (5 tests)
│   │       ├── destructure.rs      let / let assert patterns: tuple, single-variant, nested (4 tests)
│   │       ├── use_statement.rs    `use` sugar lowered through `Statement::Use.call` (1 test)
│   │       ├── equality.rs         Structural equality: tuple, nested tuple, single + multi-variant records, list, list-of-tuples, != (7 tests)
│   │       ├── echo.rs             `echo` lowering: int, message, in-let, tuple/list/custom-type inspectors, nested composites (7 tests)
│   │       ├── externals.rs        @external(c, ...) header includes + forwarding wrappers (3 tests)
│   │       ├── recursion.rs        Self / mutual (2 tests)
│   │       ├── strings.rs          Literals, concat, eq, escapes, unicode (7 tests)
│   │       └── snapshots/          146 accepted snapshot files
│   ├── monomorphisation.rs         ★ Monomorphisation pass (substitution, mangling, worklist)
│   └── lib.rs                      pub mod c; pub mod monomorphisation;
└── templates/
    ├── prelude.h                   ★ Runtime ABI declarations
    └── prelude.c                   ★ Runtime implementations (libgc-backed)

compiler-cli/
└── src/
    ├── lib.rs                      --target c clap value (via strum derives on Target enum)
    ├── build_lock.rs               gleam-{mode}-c.lock
    ├── compile_package.rs          Target::C → TargetCodegenConfiguration::C
    ├── publish.rs                  generated_c_files — .c/.h + prelude in tarball src/
    └── run.rs                      Target::C error stub (binary launch is TODO)

test-package-compiler/src/lib.rs    Target::C dispatch arm
compiler-wasm/src/lib.rs            Target::C dispatch arm
test-output/src/tests/echo.rs       Target::C arm in echo test macros
```

★ = new files added by the C target.

### 2.2 Key entry points

- **`crate::c::module(module, line_numbers, root) -> CompiledModule`** — top-level codegen function. Takes a `TypedModule`, returns `(c_source, h_source)`.
- **`crate::c::PRELUDE_H` / `PRELUDE_C`** — the runtime as `&'static str` (embedded via `include_str!`).
- **`PackageCompiler::perform_c_codegen`** — pipeline integration. Writes module sources, the prelude, the entrypoint shim, and shells out to `cc`.
- **`crate::monomorphisation::*`** — the monomorphisation pass. Currently scaffolded with production-ready substitution and mangling; full traversal is a TODO.

---

## 3. Architecture walkthrough

A `gleam build --target c` invocation flows through:

```
  Source .gleam files
        │
        ▼
  parse.rs   ──▶ analyse.rs (type-check with target = Target::C)
        │
        ▼
  TypedModule
        │
        ▼  (planned: monomorphisation pass — see §3.4)
        │
        ▼
  c::module(module)   ──▶ ModuleEmitter   ──▶ BodyEmitter
        │                       │                    │
        │                       │                    ▼
        │                       │             render_expression
        │                       ▼                    │
        │                  emit_function       (TypedExpr → C)
        │                       │
        ▼                       ▼
  CompiledModule { c_source, h_source }
        │
        ▼
  PackageCompiler::perform_c_codegen
        │  · writes <module>.c / .h
        │  · writes prelude.c / prelude.h
        │  · finds `pub fn main`
        │  · writes _gleam_entrypoint.c
        │
        ▼
  CommandExecutor::exec(Command { program: "cc", … })
        │
        ▼
  Native binary at  build/{mode}/c/{pkg}/{pkg}
```

### 3.1 Module emitter (`c::ModuleEmitter`)

Holds two output buffers — `declarations` (for `.h`) and `definitions`
(for `.c`) — and the symbol prefix derived from the module name. For
each `TypedFunction`:

- Computes the mangled symbol: `<module>__<ident>` (e.g. `gleam__list__map`).
- Writes a forward declaration into `declarations` if the function is `pub`.
- Spawns a `BodyEmitter` to render the body.
- Emits `<signature> { <body> }` into `definitions`.

Header structure: `#ifndef`/`#define` guard derived from `GLEAM_GEN_<MOD>_H`, `#include "prelude.h"`, then declarations.

### 3.2 Body emitter (`c::BodyEmitter`)

Statement-oriented walker. Tracks indent level and emits 4-space-indented C. The `TailForm` enum decides how the **last** statement is rendered:

- `TailForm::Return` — wrap final expression in `return …;`. Used at top-level of a function body.
- `TailForm::ValueOnly` — emit final expression as a bare statement so it becomes the value of an enclosing GCC statement-expression `({ … })`. Used for blocks-as-expressions.
- `TailForm::Discard` — every value `(void)`-cast to silence `-Wunused-value`.

> **Historical note**: this enum replaced an earlier `bool in_tail_position` parameter that produced `return` inside statement-expressions, returning from the wrong scope. See git log around the Step 6 commit.

### 3.3 Expression lowering (`c::BodyEmitter::render_expression`)

Direct match on `TypedExpr`. Each variant returns a `String` containing a C expression. The current implementation status is in **§5 Pending TODOs**.

### 3.4 Monomorphisation (`crate::monomorphisation`)

Why it exists: the C backend wants concrete types in C signatures (`int64_t`, not `void*`). The pass walks reachable functions from `pub fn main`, threading a `{ generic_id → concrete_type }` substitution map through call sites.

**Production-ready (unit-tested, ready to use):**

- `substitute_type(type_, subs) -> Arc<Type>` — apply subs through a `Type` tree, walking `Var(Link)` chains.
- `extract_substitutions(schema, concrete, &mut subs) -> Result<(), ExtractError>` — parallel walk of declared schema vs concrete type at a use site. Detects `Conflict` (same id mapped twice) and `StructuralMismatch`.
- `MonoFunctionId::mangled_name()` / `MonoTypeId::mangled_name()` — stable, C-safe names. Distinguishes instantiations.

**Scaffolded (not yet driving real codegen):**

- `Monomorphiser` worklist driver (BFS).
- `walk_expr` traversal of every `TypedExpr` variant with child expressions, including `Pipeline`, `BitArray`, and `RecordUpdate`. `ModuleSelect` outside a call position (higher-order reference) is intentionally a no-op — see the higher-order-generics TODO.
- `monomorphise_module` convenience entry for tests.

**The big blocker:** cross-package function lookup. Today `PackageCompiler::perform_c_codegen` sees one package's modules at a time. Monomorphisation needs typed bodies of dependency functions (think `gleam/list.map`). Resolving this likely means either changing the metadata format or arranging whole-program access at codegen time. See §5.

### 3.5 Runtime / prelude (`templates/prelude.h` + `prelude.c`)

The shipped runtime. ABI surface lives entirely in `prelude.h`:

| Type / function                | Purpose                                                      |
| ------------------------------ | ------------------------------------------------------------ |
| `gleam_int_t` / `gleam_float_t` | Primitive aliases for `int64_t` / `double`.                  |
| `gleam_string_t`               | `{ size_t len; const uint8_t *bytes; }` — UTF-8, immutable. |
| `gleam_bitarray_t`             | `bit_size`, `bit_offset`, `byte_size`, `raw_buffer`.         |
| `gleam_closure_t`              | `{ void *fn; void *env; }`. Per-arity thunks dispatch.       |
| `gleam_value_t`                | `void *` — opaque box at closure boundaries.                 |
| `GLEAM_STRING_LITERAL(s)`       | Zero-cost macro: borrows static literal storage.             |
| `gleam_alloc(bytes)`           | `GC_MALLOC` wrapper. Scanned for pointers.                   |
| `gleam_alloc_atomic(bytes)`    | `GC_MALLOC_ATOMIC` wrapper. Leaf data only.                  |
| `gleam_init()`                 | `GC_INIT()`. Called once at program start.                   |
| `gleam_panic(msg)` / `gleam_unreachable(site)` | Bail-out paths for panics / TODOs.        |
| `gleam_string_concat` / `_eq` / `_compare` | String helpers used by codegen.              |
| `gleam_int_to_string` / `_float_to_string` / `_bool_to_string` | Used by `echo` / interpolation. |
| `gleam_io_print` / `_println` / `_print_error` | Minimal I/O for hello world / `echo`. |

Bit-array helpers handle byte-aligned cases; sub-byte alignment is a `gleam_unreachable` until codegen needs it.

### 3.6 Build orchestration

`PackageCompiler::perform_c_codegen` (in `compiler-core/src/build/package_compiler.rs`):

1. `mkdir(self.out)`.
2. Write `prelude.h` and `prelude.c` (independent of any module — once per package).
3. For each module: call `c::module()`, write `<safe_name>.c` and `.h` (where `safe_name` is `module.name.replace('/', "__")`).
4. Detect `pub fn main()` by scanning module functions for a public, zero-arg `main`.
5. If `self.write_entrypoint` is true and a `main` was found:
   - Render `_gleam_entrypoint.c` (a C `int main(int argc, char** argv)` calling `gleam_init()` and the user's main).
   - Invoke `cc` via `CommandExecutor::exec`.
6. Library packages (`write_entrypoint == false`) skip steps 4–5.

`cc` invocation flags:

```
cc -std=c11 -O2 -I{out_dir} \
   [-I{GLEAM_LIBGC_PREFIX}/include -L{GLEAM_LIBGC_PREFIX}/lib] \
   prelude.c <module>.c… _gleam_entrypoint.c \
   -o {package_name}{.exe?} -lgc
```

- `GLEAM_CC` env var overrides the compiler binary (default `cc`).
- `GLEAM_LIBGC_PREFIX` adds extra include/lib search paths (Homebrew `bdw-gc` typical case).
- Non-zero exit → `Error::ShellCommand { reason: Unknown }`.

---

## 4. Tests

- **Unit tests** (helpers): mangling, string escaping, prelude-constant lookup. In `c/tests.rs`.
- **Snapshot tests** (insta): 57 covering functions, numbers, strings, bools, bindings, recursion, bit-array literals + patterns (incl. signed-int / float slice bindings), guard variants, cross-module types. Submodules under `c/tests/`.
- **Entrypoint tests**: in `package_compiler.rs::c_target_tests`. Verify the shim shape and module-name mangling agreement.
- **Monomorphisation tests**: 13 covering substitution, extraction, conflict detection, mangling round-trips.

Total: **4079 lib tests pass** (213 of which target the C backend — 202 codegen + 6 type-checker target-implementations covering `@external(c, …)` propagation and target enforcement, plus 5 added monomorphisation tests for higher-order references, custom-type instantiation discovery, and the new in-table type-args derivation), plus 12 `ShellProgramNotFound` snapshots covering the `cc`/`gcc`/`clang` toolchain hints.

### 4.1 Running

```bash
cargo test --lib -p gleam-core -- c::                 # C codegen
cargo test --lib -p gleam-core -- monomorphisation    # Mono pass
cargo test --lib -p gleam-core -- c_target_tests      # Entrypoint shim
cargo test --lib -p gleam-core                        # Everything
```

Snapshot review/update: `cargo insta review` (or rename `.snap.new` → `.snap` after manual inspection).

### 4.2 End-to-end verification (manual, not CI)

The generated C has been verified to compile and run:

```bash
# Quick smoke test (uses a stub gc.h since the build host lacks libgc)
mkdir -p /tmp/gleam_c_e2e && cd /tmp/gleam_c_e2e
cp <repo>/compiler-core/templates/prelude.{h,c} .
# … emit module .c/.h + entrypoint manually or via build
cc -std=c11 -O2 -I. prelude.c module.c _gleam_entrypoint.c -o myprog
./myprog
```

A scripted end-to-end CI test (Step 6 follow-up) is **pending** — see §5.

---

## 5. Pending TODOs

Grouped by domain. **Each is its own follow-up; none are blockers for the v1 plumbing being merged.**

### 5.1 Codegen — `TypedExpr` variants not yet lowered

These all currently fall through to `unimplemented_expr()`, emitting a typed `(T){0}` placeholder + comment so output stays parseable.

| Variant                | Where                          | Notes                                                                  |
| ---------------------- | ------------------------------ | ---------------------------------------------------------------------- |
| `Case` (advanced)      | `c.rs:lower_case`              | Decision-tree lowering covers Int/Float/String/StringPrefix/Bool/Variant/Tuple/List/discard/bindings + `Decision::Guard` (binops, `!`, vars, primitive constants, `FieldAccess` on same-module single- *and* multi-variant records — multi-variant uses a tag-dispatch ternary, mirroring `RecordAccess` — `ModuleSelect` inlining the resolved literal, `Tuple` / nullary `Record` / multi-arg `Record` / `List` / `BitArray` / `StringConcatenation` constants — multi-arg records compile to a call into the auto-generated `static inline` factory; lists compile to a chain of `<list_struct>_cons` calls terminating at `((<list_struct>*)0)` for `[]`; bit-array constants reuse `try_fold_constant_bit_array_segment` to fold to `gleam_bitarray_new`; string-concat constants whose leaves are all string literals fold to a single `GLEAM_STRING_LITERAL`, otherwise emit runtime `gleam_string_concat`) + `RuntimeCheck::BitArray` for byte-aligned patterns (constant size, constant-bytes match, catch-all-is-bytes, `SegmentIsFiniteFloat` via `isfinite`, `ReadSizeIsNotNegative` (`(expr) >= 0`); byte-aligned slice bindings for unsigned & signed int up to 8 bytes, f32/f64 floats BE/LE, `:bits`/`:bytes` rest; variable-bit `Size` / `CatchAllIsBytes` tests through `render_offset_expr`). Variable-size bindings now compile too: Int reads delegate to `gleam_bitarray_read_*_bits_*` helpers (runtime-asserted byte alignment), `:bits`/`:bytes` slices use `gleam_bitarray_take_bits` / `gleam_bitarray_rest_bits`. Float segments now also support variable size *or* offset through two new bit-keyed runtime helpers `gleam_bitarray_read_float_bits_{be,le}` (and the matching `SegmentIsFiniteFloat` test path); they assert byte-aligned offset and a 32/64-bit size at runtime. Sub-byte alignment (BE only) is now supported end-to-end: integer reads/writes route through bit-by-bit MSB-first helpers (`gleam_bitarray__bit_at` / `_set_bit`), `gleam_bitarray_concat` and `_eq` and `_byte_at` and `_bytes_match` all handle sub-byte slices, and signed sub-byte reads sign-extend correctly. LE sub-byte still asserts byte alignment (sub-byte LE has no portable byte-order semantics). Still TODO: utf-codepoint segment bindings (blocked on a model gap — the shared `ReadAction` type doesn't carry the utf8/16/32 encoding by the time the codegen sees it, and all three default to `ReadSize::ConstantBits(64)` for variable bindings, so the C codegen can't pick the right runtime helper. Fixing this likely needs a new `ReadType::UtfCodepoint(Utf8 | Utf16 | Utf32)` carrying the encoding through `exhaustiveness.rs`). |
| `BitArray` (non-constant) | `c.rs:lower_bit_array` + `render_variable_bit_array_segment` | Fast path still constant-folds every-segment-constant literals into a single `gleam_bitarray_new`. Mixed/variable literals coalesce constant runs and chain `gleam_bitarray_concat` calls: variable int segments lower to `gleam_bitarray_from_int_{be,le,native}` (byte-aligned constant size + endianness; `:native` selects host order at runtime via `__BYTE_ORDER__`) or `gleam_bitarray_from_int_{be,le,native}_bits` when the size is itself a runtime expression (the `_bits` helpers assert byte alignment at runtime), float segments to `gleam_bitarray_from_float_{be,le,native}` (16, 32, or 64-bit; default 64; the 16-bit path encodes IEEE-754 binary16 with conservative subnormal flush-to-zero, overflow → ±inf, underflow → ±0) or `gleam_bitarray_from_float_{be,le,native}_bits` when the size is itself a runtime expression (asserts a 32/64-bit size at runtime), variable utf8 strings to `gleam_bitarray_from_string`, `:utf16`/`:utf32` string segments to `gleam_bitarray_from_string_utf{16,32}_{be,le,native}` (walks the UTF-8 source, decodes each codepoint, re-emits as wide code units; UTF-16 surrogate pairs for supplementary codepoints), `:utf8_codepoint` / `:utf16_codepoint` / `:utf32_codepoint` single-codepoint segments to `gleam_bitarray_from_utf{8,16,32}_codepoint*` (the operand has Gleam type `UtfCodepoint`, represented in C as `gleam_utf_codepoint_t` (`uint32_t`); UTF-8 emits 1-4 bytes, UTF-16 a surrogate pair for ≥U+10000, UTF-32 always 4 bytes), and bit-array (`:bits`/`:bytes`) segments pass through verbatim. `:signed` is accepted in `render_variable_bit_array_segment` (two's complement byte pattern matches unsigned) but unreachable today because the Gleam type checker rejects it in *expression* segments. Sub-byte constant sizes (e.g. `<<n:3>>`) now route through the bit-keyed helper as a runtime call — the helper writes MSB-first to a freshly allocated buffer with `bit_size = N`, `byte_size = ceil(N/8)`. LE / native variants still require byte alignment (no portable sub-byte byte-order semantics). |

### 5.2 Codegen — statements

_(No outstanding items. `Statement::Use` now recurses into `use_.call` (mirroring JS / Erlang); the previous defensive comment branch is gone. The free-variable and aggregate walkers also descend into `use_.call` and the assertion's value / message expressions.)_

### 5.3 Codegen — types

| Concern                              | Where        | Notes                                                                       |
| ------------------------------------ | ------------ | --------------------------------------------------------------------------- |
| Parametric (generic) custom types    | `c.rs:emit_generic_instantiations` + `register_types_into_registry` | At registration time, generic types stash a `GenericTypeTemplate` (typed parameters + raw variants). The aggregate pre-pass discovers each distinct `(module, name, type_args)` instantiation reached through the module's signatures and bodies, and `emit_generic_instantiations` (run before any function body is emitted) substitutes the args into each variant's field types, registers the result under the per-instantiation mangled name in `custom_types`, and emits one specialised typedef + constructors + `_eq`. The instantiation suffix follows `short_type_tag`, so `Box(Int)` and `Box(String)` produce distinct C symbols. `cc`-verified end-to-end. |
| Generic custom-type field access     | `c.rs:render_field_access` + `bind_check_fields` + `render_value_eq` | Every `Type::Named` site now threads its `arguments` into `user_type_struct_name`, so the per-instantiation registry entry resolves at lookup time. Record-access, decision-tree destructure, structural equality, and the echo inspector all dispatch on the per-instantiation typedef. `constructor_args_suffix` derives the instantiation suffix at the call site from the constructor's `Fn(_) -> NamedType` so `Box(42)` lowers to `my__mod__Box__int(42)`. Cross-package generics still need the cross-package function-table loading TODO before their typed ASTs are available. |
| Self-recursive custom types          | `c.rs:emit_custom_type` + `render_field_access` + `bind_check_fields` + inspectors | Variant payloads that hold the parent type are GC-boxed (`<type>*`) to break the infinite-size struct. Construction copies via `gleam_alloc` + assign; reads (pattern destructure, `.field`, guard FieldAccess, `echo` inspector) deref the boxed pointer. Tested by `c::tests::custom_types::{self_recursive_custom_type, self_recursive_pattern_match}` and `cc`-verified end-to-end. |
| Aggregate-containing-user-type ordering | `c.rs:render_aggregate_typedefs` | Both directions work: user types emit first (so an aggregate `_eq` can call a user `_eq`), and every `_eq` is forward-declared before any body so a user `_eq` can call an aggregate `_eq` (and vice versa). Tested by `c::tests::custom_types::variant_with_list_payload`. |

### 5.4 Externals ABI — typed-value construction at the C boundary

**All gaps in this section are now closed.** The original §5.4 surfaced
during the Tier 1 / Tier 2 stdlib port; each item is now implemented and
covered by tests. Kept as architectural reference for how the C target
crosses the FFI boundary.

| Concern                                  | Symptom                                                                                                                                      | Notes                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| ---------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `Result(T, E)`-returning externals — DONE | `int.parse`, `int.parse_base` ported; same pattern enables `float.parse`, `bit_array.slice`, `bit_array.decode64`, `bit_array.base16_decode`, `uri.parse_query`, `uri.percent_decode`, `string.pop_grapheme`. | **Implemented as approach (a) — stable C-ABI glue wrapper.** First a codegen prerequisite was needed: `Result(T, E)` is now a first-class prelude generic with per-instantiation typedef + `gleam__Ok__T_E` / `gleam__Error__T_E` constructors + `_eq`, mirroring user types (`register_prelude_generic_types` at `c.rs:756`, `render_type` Result arm at ~`c.rs:4674`, `constructor_args_suffix` Result arm at ~`c.rs:4716`). Then for every `@external(c, …)` whose return type is `Result(T, E)` (`c.rs:~1521`): the codegen synthesises a `gleam_extern_result__T__E_t` POD typedef in the calling module's `.c` (deduped via `extern_result_glue` set so multiple decls reusing the same instantiation share one typedef), redeclares the extern as returning that POD, and emits a wrapper that calls the extern and packs into the user-monomorphised Result. Snapshot tests `c::tests::result::external_returning_result*`; end-to-end verified by running the produced C against a real `cc`. While doing this, fixed a pre-existing bug in `emit_generic_instantiation_body`: ctor name used `self.module_name` instead of the type's `module`, which masked all cross-module generic-type instantiations (e.g. `Box(Int)` from a sibling). Symbol is `static inline` so duplicate emissions across TUs are harmless. |
| Tuple-returning externals — DONE         | Now ports cleanly. `c.rs:~1620` detects `Type::Tuple { elements }` return on `@external(c, …)` and emits a stable POD `gleam_extern_tuple__T1__T2_t` (same layout as user-monomorphised tuple struct) + wrapper that copies field-by-field into the user tuple. Dedup via `extern_tuple_glue`. Tests: `c::tests::tuple_extern::*`. |
| `List(T)` arguments/returns on externals — DONE | No codegen change needed for the concrete-element-type cases (`List(BitArray)`, `List(String)`, etc.) that the stdlib actually uses. The existing codegen already emits `gleam_list_<T> *` in signatures. The stdlib `.h` forward-declares the struct (`struct gleam_list_<T>;`); the user's TU has the full definition from its own header; the stdlib `.c` carries its own layout-compatible definition for walking the list. Verified end-to-end across TUs with a real `cc`. Test: `c::tests::list_extern::*`. (Generic `List(a)` externs would still need the per-instantiation iterator-pair approach, but no stdlib function needs that — generic list ops have Gleam-body fallbacks.) |
| Opaque type ABI — DONE                   | `@external(c, "header.h", "c_typedef")` on a `pub type Foo` (no constructors) now reroutes every reference to the user-supplied C typedef. Per-codegen-invocation thread-local registry (`EXTERNAL_C_TYPE_REGISTRY` + `ExternalCTypeGuard`) populated from the module + siblings + cross-package modules. `render_type` consults the registry before falling through to user-struct mangling; the header is auto-added to `external_c_includes`. `emit_custom_type` skips struct emission for opaque types that declare a C representation. Tests: `c::tests::opaque_type::*`. Unlocks `string_tree`, `bytes_tree`, `Dict`, `TransientDict` for Tier 3 work. |
| `UtfCodepoint` segment encoding — DONE   | `ReadType::UtfCodepoint(UtfCodepointEncoding)` (in `exhaustiveness.rs`) now carries `Utf8 \| Utf16 \| Utf32`, picked at construction time from the segment's `:utf8/16/32_codepoint` option. The C codegen routes each encoding to its matching runtime helper (`gleam_bitarray_read_utf<8/16/32>_codepoint[_be/le]`), implemented in `prelude.c`. Tests: `c::tests::bit_arrays::bit_array_utf{8,16,32}_codepoint_pattern_binding*`. Known limitation: the size-test still treats utf-codepoint as fixed-width (64 bits) because the exhaustiveness model represents the read as `ReadSize::ConstantBits(64)`. The helper itself reports correct `consumed_bits`, but the decision tree doesn't yet feed that back into the offset cursor. Out of scope for this gap; tracked as a separate exhaustiveness-model concern. |

**Auto-boxing at the Dynamic FFI boundary (investigated, not landed).**
The goal was letting users write `dict.insert(d, "k", 42)` directly
without manually calling `dynamic.string` / `dynamic.int`. Two
constraints make this harder than the "follow-up codegen task"
framing suggested:

1. **Gleam's type checker blocks before codegen runs.** No implicit
   conversions — `dict.insert(d, "k", 42)` where the formal is
   `Dynamic` fails type unification (`Int != Dynamic`). A codegen-
   level auto-box hook is unreachable through normal Gleam source.
   Verified by prototyping and removing.
2. **The realistic alternative is per-type-dispatched generic
   externs.** A patched `dict.gleam` would wrap concrete types via
   a generic `fn to_dynamic(a: a) -> Dynamic`, but for the C target
   each instantiation needs a *different* underlying C function
   (`gleam_dynamic__int` vs `gleam_dynamic__string` etc.). That
   requires a new extern-emission mode: when codegen sees
   `@external(c, …)` on a generic function whose signature varies
   across instantiations, emit one wrapper per instantiation with
   the C extern name suffixed by `short_type_tag`. The stdlib `.h`
   provides matching `static inline` aliases. Tractable but adds a
   meaningful new codegen path; deferred.

Until either lands, the documented user pattern is the existing per-
type constructors (`dict.insert(d, dynamic.string("k"), dynamic.int(42))`).

Summary of what landed:

1. **`Result(T, E)` is a first-class prelude generic in C codegen.** Per-instantiation typedef + `gleam__Ok__T_E` / `gleam__Error__T_E` constructors + `_eq`, mirroring user types. `register_prelude_generic_types`, `render_type` Result arm, `constructor_args_suffix` Result arm.
2. **Result-returning extern glue.** Stable `gleam_extern_result__T__E_t` POD typedef + wrapper that packs into the user-monomorphised Result. Per-instantiation dedup via `extern_result_glue`.
3. **Tuple-returning extern glue.** Same pattern: stable `gleam_extern_tuple__…_t` typedef + wrapper that copies into the user tuple struct. Dedup via `extern_tuple_glue`.
4. **Opaque-type C representation.** `@external(c, "header.h", "c_typedef")` on a `pub type Foo` reroutes references to the user-supplied typedef via a thread-local registry (`EXTERNAL_C_TYPE_REGISTRY` + `ExternalCTypeGuard`).
5. **List(T) on extern signatures.** Verified to work via the existing concrete-element-type codegen path + a forward-declaration convention for stdlib headers.
6. **UtfCodepoint segment binding.** Encoding now threaded through `ReadType::UtfCodepoint(UtfCodepointEncoding)`; runtime read helpers added to `prelude.c`.

Bonus fix discovered during (1): `emit_generic_instantiation_body` used the calling module's name for constructor mangling instead of the type's module — masked all cross-module generic-type instantiations (e.g. `Box(Int)` from a sibling module). `static inline` makes multi-TU emission safe.

### 5.5 Frontend / type system

_(No outstanding items. `@external(c, …)` parses, `external_c` is plumbed through `Attributes`, `Function`, and `CustomType`, `Implementations` tracks `can_run_on_c` / `uses_c_externals`, `FunctionDefinition` tracks `has_c_external`, and `target_function_implementation` returns the C external. C codegen lowers `@external(c, "header.h", "fn")` to a `#include` plus a thin forwarding wrapper.)_

### 5.6 Monomorphisation pass

| Concern                                  | Where                       | Notes                                                                       |
| ---------------------------------------- | --------------------------- | --------------------------------------------------------------------------- |
| Generic-function specialisation         | `c.rs:emit_generic_fn_instantiations` + `discover_generic_fn_instantiations` + `module_fn_instantiation_suffix` + `BodyEmitter::current_subs` | Generic functions defined in the current module are no longer emitted with `gleam_value_t`-typed signatures. The mono pass runs from every monomorphic public function, the discovered `(module, name, type_args)` instantiations are emitted as specialised C functions with substituted arg + return types (the body's `current_subs` propagates the same substitution into tuple-struct names, etc.), and every direct call site routes through the per-instantiation mangled name. Tested by `c::tests::functions::{generic_function_passthrough, generic_function_calling_generic_function, generic_function_two_params}` and `cc`-verified end-to-end. |
| Cross-package function-table loading    | `c.rs::module_with_full_context` + `package_compiler.rs::{compile_with_cross_package_modules, perform_codegen, perform_c_codegen}` + `project_compiler.rs::{compile_root_package_with_deps, compile_gleam_package_with_deps}` + `module_loader.rs::load` | The C-codegen layer accepts dependency-package typed modules via `module_with_full_context`'s `cross_package: &[&TypedModule]` parameter. `register_cross_package_generic_functions` stashes their generic templates; `discover_generic_fn_instantiations` extends the worklist's `FunctionTable` with them; `emit_generic_fn_instantiations` emits one specialised C function per discovered instantiation **in the calling module's output**. The build pipeline is wired end-to-end: `ProjectCompiler::compile` threads `compiled_dependency_modules` through `compile_root_package_with_deps` → `compile_gleam_package_with_deps` → `PackageCompiler::compile_with_cross_package_modules` → `perform_codegen` → `perform_c_codegen` → `c::module_with_full_context`. The original `compile` / `compile_root_package` / `compile_gleam_package` entries are preserved as backwards-compatible wrappers that pass `&[]`. For incremental builds, `ModuleLoader::load` invalidates the `.cache_meta` shortcut whenever `target == Target::C && codegen.is_required()`, forcing a recompile so dep & root typed bodies are live for cross-module / cross-package specialisation. Erlang / JS incremental paths are unchanged. Tested by `c::tests::cross_module::cross_package_generic_function_specialised_in_root` (a generic `id` in dep `utils` is specialised as `utils__id__int` and `utils__id__string` inside the root module's C, `cc`-verified end-to-end) plus `build::module_loader::tests::{cache_present_with_codegen_invalidated_for_c_target, cache_present_without_codegen_when_not_required_for_c_target}`. Follow-up perf TODO: a `.cache_typed_ast` sidecar (typed function bodies serialised alongside `.cache_meta`) would let C incremental builds reuse cached deps. That requires adding `serde::{Serialize, Deserialize}` across the typed AST surface (~20 generic types in `ast.rs` / `ast/typed.rs`), extending `metadata::RemapIds` to walk typed bodies, and bumping a cache-version sentinel; no ecosystem-level break since Hex tarballs ship source. |
| `derive_type_args_for_callee`            | `monomorphisation.rs:derive_type_args_for_callee` | Reads the callee's schema from the function table, runs `extract_substitutions` against the call-site concrete `Fn(_) -> _`, then orders the resulting concrete types by the schema's generic-id order. Returns `None` for unknown callees (cross-package gap above) or structurally incompatible (schema, concrete) pairs. Tested by `derive_type_args_returns_none_for_unknown_callee`; precision for generic callees is implicitly covered through the `Monomorphiser::run` worklist using this path. |
| Body traversal — remaining variants     | `monomorphisation.rs:walk_expr`   | `Pipeline`, `BitArray`, `RecordUpdate` now recurse into their child expressions (pipeline steps + finally; segment values + `Size` option values; record-update receiver + constructor + arguments). `ModuleSelect` outside a call position is left to the higher-order-generics TODO — its `Call` use is already handled via `direct_callee`. |
| Higher-order generic references         | `monomorphisation.rs:walk_expr` | `Var` whose `ValueConstructorVariant` is `ModuleFn` (e.g. `let f = my_fn`) and bare `ModuleSelect` outside a call position now enqueue an instantiation under the resolved module + label, mirroring the `Call` arm. Tested by `walk_expr_visits_{higher_order_var,module_select_value}_reference`. Still bounded by `derive_type_args_for_callee` returning `vec![]` — see the cross-package lookup row above for the underlying gap. |
| Custom-type instantiation discovery     | `monomorphisation.rs:collect_named_types` + `collect_types_in_{statement,expr}` | Each instantiation harvests every user-defined `Type::Named` reached through the substituted function signature and body expression types, recording mangled `MonoTypeId` names in `MonomorphisedProgram.types`. Prelude types are walked through but not recorded. Tested by `collect_named_types_{records_user_types_and_skips_prelude,distinguishes_instantiations}`. Codegen still needs to consume this set when generic-type emission is wired in. |

### 5.7 Build orchestration

| Concern                          | Where                                         | Notes                                                                            |
| -------------------------------- | --------------------------------------------- | -------------------------------------------------------------------------------- |
| Windows / MSVC                   | (deferred per plan)                           | Not in v1.                                                                       |

### 5.8 Tests / CI

| Concern                                 | Where                                  | Notes                                                                         |
| --------------------------------------- | -------------------------------------- | ----------------------------------------------------------------------------- |
| `cc-integration` E2E matrix             | `compiler-cli/tests/cc_integration.rs` | Cargo-feature-gated (`--features cc-integration`). Writes a one-module Gleam project to a tempdir, drives `PackageCompiler` against the real filesystem with `Target::C` + `write_entrypoint = true`, then runs the produced native binary and asserts its output. Skipped by default since it requires `cc` + `libgc` on the test host. **Now covers the full stdlib stack**: `hello_world` (`echo`), `tier1_io_println`, `tier1_int_to_string_roundtrip` (`to_base_string`), `tier1_float_sqrt` (`square_root` + `to_string`), `tier1_string_ops` (`lowercase` + `contains`), `tier2_bit_array_base16_roundtrip` (`from_string` + `base16_encode`), `tier2_uri_percent_encode`, `tier3_dict_roundtrip` (opaque-type Dict + Dynamic + Result extern glue end-to-end), `tier4_dynamic_decoder` (boxing + decoder + Result glue). Each uses inline `@external(c, …)` declarations so the test doesn't depend on a vendored gleam_stdlib. |
| Snapshot suites for unimplemented variants | `c/tests/{case,lists,custom_types,bit_arrays,externals}.rs` | Add as the codegen lands. The recursion suite already documents the `case` gap. |

### 5.9 Standard library

Bootstrap plumbing is in place (commit "C stdlib externals plumbing"):
- `compiler-core/templates/stdlib/` ships per-module `.h`/`.c` pairs alongside
  the prelude. Current entries: `gleam_io.{h,c}` (4 fns) and
  `gleam_int.{h,c}` (`to_string`).
- `c::STDLIB_MODULES: &[(&str, &str, &str)]` table embeds each pair via
  `include_str!` and is the registration point for new modules.
- `CompiledModule` now carries `external_c_includes` so the build pipeline
  can union per-module `@external(c, …)` headers and gate stdlib `.c` linkage.
- `PackageCompiler::perform_c_codegen` scans that union; for every header
  that matches a `STDLIB_MODULES` entry it drops the `.c`/`.h` pair into
  `out_dir` and adds the `.c` to the `cc` command line. Unknown headers
  are ignored (treated as user sidecars).
- Snapshot suite: `c::tests::stdlib::*` (3 tests) covering the codegen side
  + a structural check that the table is well-formed.

| Concern                  | Notes                                                                                        |
| ------------------------ | -------------------------------------------------------------------------------------------- |
| Upstream `gleam_stdlib` `@external(c, …)` declarations | Out of this repo's scope. Until upstream adds them, callers can declare externals inline (snapshot tests do exactly that). A patched/forked stdlib is the long-term plan. |
| Remaining stdlib gaps    | All previously documented gaps are now ported (`uri.parse_query`, `dynamic.properties`). The codegen's existing Result extern glue handles list-typed ok values cleanly — the rendered `ok_value` type carries the asterisk for list pointers and the stable ABI typedef name uses `short_type_tag` which produces `gleam_list_…` (no asterisk), matching what the stdlib `.h` forward-declares. `string_tree.from_strings`/`concat`/`split` and `bit_array.concat` use `List(_)` arguments with Gleam-body fallbacks that pick up on the C target. The remaining `gleam/dynamic/decode` combinators (`bare_index`, `decode_list`) need per-type-dispatched generic externs — same blocker as auto-boxing. |
| Tier 0 (pure Gleam) — VERIFIED | `bool`, `function`, `order`, `pair`, `option` compile cleanly through C codegen with no `TODO(target-c):` placeholders (`c::tests::stdlib_tier0::*`, 5 tests; sources vendored under `c/tests/fixtures/stdlib/`). `gleam/result` imports `gleam/list` (1 external) and `gleam/set` wraps `gleam/dict` — both deferred until Tier 1 / Tier 3 land. |
| Tier 1 ports — COMPLETE  | `gleam/io` (4 fns), `gleam/int` (10 fns: `to_string`, `to_base_string`, `to_float`, `bitwise_{and,or,exclusive_or,not,shift_left,shift_right}`, `parse`, `parse_base`), `gleam/float` (11 fns: `to_string`, `ceiling`/`floor`/`js_round`/`truncate`/`power`/`square_root`/`log`/`exponential`/`random`, `parse`), `gleam/string` (14 fns: `length`, `lowercase`/`uppercase` (ASCII-only), `less_than`, `contains`, `starts_with`/`ends_with`, `crop`, `unsafe_byte_slice`, `grapheme_slice` (codepoint approx.), `trim`/`trim_start`/`trim_end`, `pop_grapheme`). `gleam/list.reverse` has a Gleam-body fallback. Snapshot tests under `c::tests::stdlib::stdlib_{int,float,string}_*`. Build pipeline auto-appends `-lm` when `gleam_float.h` is linked. **Remaining caveats**: ASCII-only `lowercase`/`uppercase`/`trim`; codepoint (not UAX #29 cluster) approximations for `length`/`grapheme_slice`/`pop_grapheme`; `io.debug` deferred to Tier 4 (needs runtime type tags). |
| Tier 2 ports — COMPLETE  | `gleam/bit_array` (10 fns: `from_string`, `bit_size`, `byte_size`, `pad_to_bytes`, `base64_encode`, `base16_encode`, `slice`, `decode64`, `base16_decode`, `bit_array_to_int_and_size`; `concat`, `to_string`, `starts_with` use Gleam-body fallbacks), `gleam/uri` (4 fns: `codeunit_slice`, `percent_encode`, `percent_decode`, `pop_codeunit`; `parse_query` still deferred — its return type is `Result(List(#(String, String)), Nil)`, a Result-of-list-of-tuples requiring a tuple-in-list emission that the Tier-2 surface doesn't otherwise need), `gleam/string_tree` (7 fns: `append_tree`, `from_string`, `to_string`, `byte_size`, `lowercase`, `uppercase`, `replace`; opaque type → `gleam_string_t`), `gleam/bytes_tree` (5 fns: `from_string`, `from_bit_array`, `append`, `to_bit_array`, `byte_size`; opaque type → `gleam_bitarray_t`). Snapshot tests: `c::tests::stdlib::stdlib_{bit_array,uri,string_tree,bytes_tree}_*`. |
| Tier 3 — `gleam/dict` — RUNTIME SHIPPED | Built on top of Tier 4's `gleam_dynamic_t`: `gleam_dict_t` is a chained hash table with FNV-1a hashing over the tagged dynamic value's contents, functional (copy-on-write) inserts/deletes, load-factor 0.75 with rehash. Opaque-type ABI maps `Dict(k, v)` → `gleam_dict_t` (typedef is itself a pointer, so dicts pass by reference). Shipped externs (8): `new`, `size`, `has_key`, `insert`, `delete`, `get`, `fold`, `map_values`. Snapshot tests: `c::tests::stdlib::stdlib_dict_{via_dynamic_storage,fold_with_closure}`. End-to-end `cc` verified including 50+ insert rehash + fold-summing + map_values doubling. **Cross-FFI closure ABI** (used by `fold`/`map_values`): a `gleam_closure_t` is passed by value; the stdlib invokes it through universal helpers `gleam_closure_invoke_dynamic_{2,3}` in `gleam_dynamic.{h,c}`, which cast the closure's `fn` pointer to `gleam_dynamic_t (*)(void*, ...)` and call it. The Gleam-side `fold`/`map_values` declarations fix the callback signature to `fn(Dynamic, …) -> Dynamic`; a patched `dict.gleam` wraps the user's concrete-typed callback at the boundary (same UX limitation as the auto-boxing discussion). **Codegen fixes made along the way**: (a) externs declared with generic type parameters (e.g. `pub fn new() -> Dict(k, v)`) used to be skipped — now they emit a single wrapper when `external_c` is set, since opaque-type erasure means there's exactly one C signature; (b) `short_type_tag` now consults `EXTERNAL_C_TYPE_REGISTRY`, so the Result/tuple stable-ABI mangling (e.g. `gleam_extern_result__gleam_dynamic_t__nil_t`) lines up with the stdlib `.h` declarations. |
| `gleam/option` (in gleam_stdlib) | Works through normal user-type registration — Option(a) is in the `gleam/option` module, not the prelude, so the generic-type registration picks it up like any other parametric custom type. Tests: `c::tests::option::*`. Fixed a pre-existing bug along the way: nullary-constructor call sites (e.g. `None`) used to emit `gleam__option__None()` without the per-instantiation suffix, so `None: Option(Int)` mismatched the `gleam__option__None__int()` factory the codegen emits. Now applies `constructor_args_suffix` for prelude-or-user nullary constructors. |
| Tier 4 — `gleam/dynamic` + decode — SHIPPED | Runtime type tags landed via a separate `gleam_dynamic_t` (not extending `gleam_value_t`, which stays an opaque `void *` for closure boundaries — adding tags there would have touched every boxing site and was unnecessary for the `Dynamic` API). `gleam_dynamic_t` is a tagged union over `Nil`/`Bool`/`Int`/`Float`/`String`/`BitArray`/`List`/`Array`/`Custom`. Shipped (13 externs): `classify`, 8 boxing constructors (`bool`/`int`/`float`/`string`/`bit_array`/`nil`/`list`/`array`), and 4 primitive decoders (`dynamic_int`/`_float`/`_string`/`_bit_array`) each returning `Result(T, T)` via the §5.4 extern-glue. `Dynamic` opaque type maps to `gleam_dynamic_t` via the §5.4 opaque-type ABI. Snapshot tests: `c::tests::stdlib::stdlib_dynamic_*`. End-to-end `cc` verified for both classify-on-boxed-value and decoder-success/failure paths. **Out of scope** (pure-Gleam combinators in `gleam/dynamic/decode` — `run`, `then`, `success`, `decode_error`, `at`, `field`, etc. — picked up via Gleam-body fallbacks once a patched stdlib is in scope). **Remaining gap**: `bare_index(Dynamic, anything)` and `decode_list` externals (used by `field`/`at`/the `list` decoder) need either generic-extern monomorphisation handling or to ride on Tier 3 Dict-style universal storage; both feed into the same Dict semantic-blocker conversation. `properties(entries: List(#(Dynamic, Dynamic)))` deferred until Dict ports. |
| `cc-integration` CI matrix | Gated behind feature flag; extend per ported module. |

Detailed plan with module-by-module inventory: `~/.claude/plans/this-project-is-the-hashed-reef.md`.

---

## 6. How to extend

### 6.1 Adding a `TypedExpr` lowering

1. Find the variant in `c::BodyEmitter::render_expression`.
2. Replace the `unimplemented_expr(...)` line with a real lowering returning a `String`.
3. If the lowering depends on monomorphisation, consult §3.4 — you may need to thread substitutions through the body emitter first.
4. Add a snapshot test in the relevant `c/tests/<feature>.rs` submodule.
5. Run `cargo test --lib -p gleam-core -- c::tests::` and accept the snapshot once you've eyeballed it.
6. **Verify end-to-end**: extract the snapshot, build it with `cc -std=c11 -O2`, run the binary. Don't trust a snapshot alone.

### 6.2 Adding a runtime helper

1. Declare it in `templates/prelude.h` (extern C-friendly).
2. Implement in `templates/prelude.c`.
3. Compile-check the prelude with the project's stub `gc.h` if libgc isn't installed locally.
4. Reference from codegen using its bare C name.

### 6.3 Touching the `Target` enum

`Target::C` is already in `compiler-core/src/build.rs:62`. New behaviours per target need an arm in **every** match site (the enum is non-exhaustive only in its derives, not at use sites). `cargo check --all-targets` will tell you what's missing.

---

## 7. Pointers to source-of-truth

- Plan / design doc: `~/.claude/plans/this-project-is-the-hashed-reef.md`.
- Erlang backend (architectural reference for what a backend looks like): `compiler-core/src/erlang.rs`.
- JavaScript backend (closer behavioural analogue — pattern matching, TCO, runtime prelude): `compiler-core/src/javascript.rs` and `compiler-core/templates/prelude.mjs`.
- Test framework: `compiler-core/src/javascript/tests.rs` (the `assert_js!` macro the C tests mirror).
