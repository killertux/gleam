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
│   │       ├── numbers.rs          Int/Float arith, comparisons, guards (10 tests)
│   │       ├── recursion.rs        Self / mutual (2 tests; documents `case` TODO)
│   │       ├── strings.rs          Literals, concat, eq, escapes, unicode (7 tests)
│   │       └── snapshots/          34 accepted snapshot files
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
    ├── publish.rs                  Target::C => vec![] in tarball file collection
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
- `walk_expr` traversal of common `TypedExpr` variants. Less-common ones (Pipeline, ModuleSelect, BitArray, RecordUpdate) are TODOs.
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
- **Snapshot tests** (insta): 34 covering functions, numbers, strings, bools, bindings, recursion. Submodules under `c/tests/`.
- **Entrypoint tests**: in `package_compiler.rs::c_target_tests`. Verify the shim shape and module-name mangling agreement.
- **Monomorphisation tests**: 13 covering substitution, extraction, conflict detection, mangling round-trips.

Total: **3880 lib tests pass** (53 of which target the C backend).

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
| `List`                 | `c.rs:384`                     | Per-instantiation linked-cons emission. Needs monomorphisation.        |
| `Tuple`                | `c.rs:385`                     | Per-arity, per-instantiation struct.                                   |
| `TupleIndex`           | `c.rs:386`                     | `tuple._0`, `_1`, … field access.                                      |
| `Case`                 | `c.rs:387`                     | Decision-tree → nested `if/else`. Mirror of `javascript::decision`.    |
| `RecordAccess`         | `c.rs:388`                     | `record.field`. Needs custom-type structs.                             |
| `PositionalAccess`     | `c.rs:389`                     | `record._0`. For record updates.                                       |
| `ModuleSelect`         | `c.rs:392`                     | Currently treated as a call target; bare references untyped.           |
| `Fn` (closures)        | `c.rs:394`                     | `gleam_closure_t` construction + per-arity thunks.                     |
| `BitArray`             | `c.rs:395`                     | Segment-by-segment bit-array literal construction.                     |
| `RecordUpdate`         | `c.rs:396`                     | `..base, field: value` syntax.                                         |
| `Echo`                 | `c.rs:397`                     | Pretty-print runtime helper, mirroring `templates/echo.mjs`.           |

### 5.2 Codegen — statements

| Concern                | Where             | Notes                                                                            |
| ---------------------- | ----------------- | -------------------------------------------------------------------------------- |
| Destructuring patterns | `c.rs:279`        | `let Wibble(x, y) = z` — needs decision-tree integration.                        |
| `assert`               | `c.rs:304`        | Lower to a runtime check + `gleam_panic` on failure.                             |
| `use` survival         | `c.rs:299`        | The type checker desugars `use` away; this branch is a defensive comment only.   |
| Indirect calls         | `c.rs:451`        | `f(x)` where `f` is a function-typed variable — needs closure thunking.          |

### 5.3 Codegen — types

| Concern                              | Where        | Notes                                                                       |
| ------------------------------------ | ------------ | --------------------------------------------------------------------------- |
| User-defined / parametric type names | `c.rs:470`   | Currently emitted as `gleam_value_t`. Needs monomorphised struct names.     |
| Tuple types in `render_type`         | `c.rs:475`   | Currently emitted as `gleam_value_t`. Needs monomorphised struct names.     |
| Function-typed values                | `c.rs:rendertype Fn` | Currently `gleam_closure_t` — correct ABI but not closure-aware.    |

### 5.4 Codegen — keyword guard

The C-keyword check in `mangle_ident` is overzealous: it triggers `_g` suffix for any input matching a C keyword exactly, even when the surrounding mangling makes the symbol unambiguous (`my__mod__double` is a valid C identifier; only the bare `double` token is a keyword). Harmless safety, but worth refining if it shows up in stdlib porting.

### 5.5 Frontend / type system

| Concern                        | Where                                 | Notes                                                                  |
| ------------------------------ | ------------------------------------- | ---------------------------------------------------------------------- |
| `@external(c, …)` parsing      | `parse.rs:141, 152`                   | Parser doesn't recognise the `c` target keyword for externals yet.     |
| `external_c` on `Attributes`   | `parse.rs:141`                        | Field needs adding to mirror `external_erlang` / `external_javascript`. |
| `Implementations` C tracking   | `type_/expression.rs:170, 244, 331`   | `can_run_on_c`, `uses_c_externals`, `has_c_external` fields needed.    |
| `target_function_implementation` | `analyse.rs:1764`                   | Returns `&NONE` for `Target::C`; should return `external_c` once it exists. |

### 5.6 Monomorphisation pass

| Concern                                  | Where                       | Notes                                                                       |
| ---------------------------------------- | --------------------------- | --------------------------------------------------------------------------- |
| Cross-package function-table loading    | `monomorphisation.rs:892`   | Need typed bodies of dependency packages at codegen time.                  |
| `derive_type_args_for_callee`            | `monomorphisation.rs:892`   | Currently returns `vec![]` (correct only for monomorphic callees).         |
| Body traversal — remaining variants     | `monomorphisation.rs:856`   | `Pipeline`, `ModuleSelect`, `BitArray`, `RecordUpdate` not yet walked.     |
| Higher-order generic references         | `monomorphisation.rs:765`   | `let f = id` style passing of generic functions.                           |
| Custom-type instantiation discovery     | (not yet implemented)       | The pass currently only tracks function instantiations.                    |

### 5.7 Build orchestration

| Concern                          | Where                                         | Notes                                                                            |
| -------------------------------- | --------------------------------------------- | -------------------------------------------------------------------------------- |
| `gleam run --target c`           | `compiler-cli/src/run.rs:156`                 | Currently errors. Should `exec` the produced binary.                             |
| Tarball includes generated C    | `compiler-cli/src/publish.rs:527`             | `Target::C => vec![]` placeholder.                                               |
| FFI sidecar copying              | `package_compiler.rs::perform_c_codegen`     | `.c` / `.h` next to a Gleam module need copying like Erlang `.erl`.             |
| `cc-not-found` graceful error    | `package_compiler.rs::invoke_c_compiler`     | Currently a generic `ShellCommand`. Should hint at `apt install build-essential` etc. |
| Windows / MSVC                   | (deferred per plan)                           | Not in v1.                                                                       |

### 5.8 Tests / CI

| Concern                                 | Where                                  | Notes                                                                         |
| --------------------------------------- | -------------------------------------- | ----------------------------------------------------------------------------- |
| `cc-integration` E2E test               | (not yet written)                     | `gleam build --target c` against a real `cc`, gated behind a cargo feature.   |
| Snapshot suites for unimplemented variants | `c/tests/{case,lists,custom_types,bit_arrays,externals}.rs` | Add as the codegen lands. The recursion suite already documents the `case` gap. |
| Type-checker tests with `Target::C`    | `compiler-core/src/type_/tests/`      | The existing target-specific tests don't cover C.                             |

### 5.9 Standard library

| Concern                  | Notes                                                                                        |
| ------------------------ | -------------------------------------------------------------------------------------------- |
| `gleam_stdlib` C port    | Massive task; nearly every stdlib fn is `@external(erlang, …)` / `@external(javascript, …)`. The C target needs a parallel set. |
| Minimum viable subset    | `io.println`, `int.to_string`, `result` constructors. Enough for hello-world demos. Tracked separately from this file. |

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
