//! C code generation backend.
//!
//! This module is the entry point for compiling typed Gleam modules to C
//! source. It mirrors the layout of the [`crate::javascript`] backend, which
//! is the closest behavioural analogue: both targets are imperative, lack
//! native pattern matching, ADTs, and tail calls, and ship a hand-written
//! runtime/prelude alongside generated code.
//!
//! ## Status
//!
//! **Vertical slice.** What works end-to-end:
//!
//! - Module emission: a `.c` file with includes and function definitions, a
//!   `.h` file with declarations.
//! - Primitives: `Int` (`int64_t`), `Float` (`double`), `Bool` (`bool`),
//!   `String` (`gleam_string_t`), `Nil` (`gleam_nil_t`).
//! - Function definitions and direct calls to other local functions.
//! - `let` bindings (variables) and pure expression statements.
//! - Integer and float arithmetic via `BinOp`.
//! - Negation (`!` for bools, `-` for ints).
//!
//! What is **not yet** implemented (each will be its own follow-up):
//!
//! - Generics (needs the [`monomorphisation`] pass to drive instantiation).
//! - Custom types / variants (`enum` + tagged `union` per monomorphised type).
//! - Lists, tuples (per-instantiation struct generation).
//! - Pattern matching / `case` (mirror of `javascript::decision`).
//! - Tail-call optimisation (trampoline via `while(1) { … continue; }`).
//! - External functions (`@external(c, …)` parser support, plus call-site
//!   wiring).
//! - Bit arrays, string concatenation operator, pipelines, record updates.
//! - Closures (capturing the function-pointer + env representation).
//! - Module imports / cross-module calls (`#include` of other module headers).
//!
//! See `/Users/clemento/.claude/plans/this-project-is-the-hashed-reef.md`
//! for the full backend roadmap.

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;

use ecow::EcoString;

use num_bigint::BigInt;
use num_traits::ToPrimitive;

use crate::{
    ast::{
        Arg, BinOp, BitArrayOption, Statement, TypedArg, TypedClause, TypedCustomType,
        TypedExpr, TypedExprBitArraySegment, TypedFunction, TypedModule, TypedStatement,
    },
    exhaustiveness::{
        BitArrayMatchedValue, BitArrayTest, Body, BoundValue, CompiledCase, Decision,
        FallbackCheck, MatchTest, Offset, ReadAction, ReadSize, ReadType, RuntimeCheck,
        SizeOperator, SizeTest, Variable,
    },
    line_numbers::LineNumbers,
    monomorphisation::Substitutions,
    type_::{Type, TypeVar, ValueConstructorVariant},
};
use camino::Utf8Path;

/// The C runtime header, shipped alongside generated code.
pub const PRELUDE_H: &str = include_str!("../templates/prelude.h");

/// The C runtime implementation, shipped alongside generated code.
pub const PRELUDE_C: &str = include_str!("../templates/prelude.c");

/// Map from mangled custom-type C name (e.g. `my__mod__Cat_t`) to the
/// list of its variants (in declaration order).
///
/// Shared between [`ModuleEmitter`] and [`BodyEmitter`] so:
/// - RecordAccess lowering can resolve a variant's name for a given
///   `inferred_variant` index, and
/// - the echo inspector codegen can walk every variant's fields to
///   render a value's structure at runtime.
type CustomTypeRegistry = BTreeMap<String, Vec<VariantInfo>>;

/// Per-variant info kept in [`CustomTypeRegistry`]. The `fields` list
/// preserves declaration order so the inspector emits values in the
/// same order they were written in the source.
#[derive(Debug, Clone)]
struct VariantInfo {
    name: EcoString,
    fields: Vec<VariantField>,
}

#[derive(Debug, Clone)]
struct VariantField {
    /// `Some(_)` when the field has a label (`Wibble(name: String)`),
    /// `None` for purely positional fields.
    label: Option<EcoString>,
    type_: Arc<Type>,
}

/// Template stashed for each parametric user type. `typed_parameters`
/// holds the `Type::Var(Generic{id})` values for the type's declared
/// parameters (in source order); `variants` holds the original
/// constructors' fields, which may reference any of those generics.
/// To specialise the template for a given `[concrete_arg_0, ...]`,
/// pair `typed_parameters` with the args to build a substitution
/// map, then walk each field's `type_` through
/// [`substitute_generic_type`].
#[derive(Debug, Clone)]
struct GenericTypeTemplate {
    typed_parameters: Vec<Arc<Type>>,
    variants: Vec<VariantInfo>,
}

/// Generated C output for a single Gleam module: a `.c` and a `.h`.
#[derive(Debug, Clone, Default)]
pub struct CompiledModule {
    pub c_source: String,
    pub h_source: String,
    /// Headers named in `@external(c, "header.h", …)` attributes for
    /// this module. The build pipeline unions these across all modules
    /// to figure out which shipped stdlib `.c`/`.h` files to drop into
    /// `out_dir` and feed to `cc`. See [`STDLIB_MODULES`].
    pub external_c_includes: std::collections::BTreeSet<EcoString>,
}

/// Stdlib C externals shipped with the compiler.
///
/// Each entry is `(header_filename, header_source, c_source)`. When a
/// generated module's `external_c_includes` contains an entry's header
/// filename, the build pipeline writes both files to the package
/// `out_dir` and links the `.c` into the `cc` invocation.
///
/// Adding a new module means: drop a `gleam_<mod>.{h,c}` pair into
/// `compiler-core/templates/stdlib/` and append a row here.
pub const STDLIB_MODULES: &[(&str, &str, &str)] = &[
    (
        "gleam_io.h",
        include_str!("../templates/stdlib/gleam_io.h"),
        include_str!("../templates/stdlib/gleam_io.c"),
    ),
    (
        "gleam_int.h",
        include_str!("../templates/stdlib/gleam_int.h"),
        include_str!("../templates/stdlib/gleam_int.c"),
    ),
    (
        "gleam_float.h",
        include_str!("../templates/stdlib/gleam_float.h"),
        include_str!("../templates/stdlib/gleam_float.c"),
    ),
    (
        "gleam_string.h",
        include_str!("../templates/stdlib/gleam_string.h"),
        include_str!("../templates/stdlib/gleam_string.c"),
    ),
    (
        "gleam_bit_array.h",
        include_str!("../templates/stdlib/gleam_bit_array.h"),
        include_str!("../templates/stdlib/gleam_bit_array.c"),
    ),
    (
        "gleam_uri.h",
        include_str!("../templates/stdlib/gleam_uri.h"),
        include_str!("../templates/stdlib/gleam_uri.c"),
    ),
    (
        "gleam_string_tree.h",
        include_str!("../templates/stdlib/gleam_string_tree.h"),
        include_str!("../templates/stdlib/gleam_string_tree.c"),
    ),
    (
        "gleam_bytes_tree.h",
        include_str!("../templates/stdlib/gleam_bytes_tree.h"),
        include_str!("../templates/stdlib/gleam_bytes_tree.c"),
    ),
    (
        "gleam_dynamic.h",
        include_str!("../templates/stdlib/gleam_dynamic.h"),
        include_str!("../templates/stdlib/gleam_dynamic.c"),
    ),
    (
        "gleam_dict.h",
        include_str!("../templates/stdlib/gleam_dict.h"),
        include_str!("../templates/stdlib/gleam_dict.c"),
    ),
];

/// Headers whose `.c` source pulls in libm (`<math.h>`). When any
/// such header ends up linked, the build pipeline appends `-lm` to
/// the `cc` command line.
pub const STDLIB_HEADERS_NEEDING_LIBM: &[&str] = &["gleam_float.h"];

/// Compile a typed Gleam module to C.
///
/// Returns the `.c` and `.h` source as strings. The caller writes them to
/// disk and arranges for `cc` to be invoked over the collected source set
/// (see `crate::build::package_compiler::PackageCompiler::perform_c_codegen`).
///
/// Constructs valid C for the subset of Gleam listed in the module-level
/// docs. Falls back to emitting an opaque `gleam_value_t` for any
/// expression the codegen does not yet understand, with a comment marking
/// the unimplemented site — keeping the output structurally well-formed
/// even when incomplete.
pub fn module(
    module: &TypedModule,
    _line_numbers: &LineNumbers,
    _root: &Utf8Path,
) -> CompiledModule {
    module_with_context(module, &[], &im::HashMap::new(), _line_numbers, _root)
}

/// Backwards-compatible entry point: only sibling typed modules,
/// no cross-package interface registration.
pub fn module_with_siblings(
    module: &TypedModule,
    siblings: &[&TypedModule],
    _line_numbers: &LineNumbers,
    _root: &Utf8Path,
) -> CompiledModule {
    module_with_context(module, siblings, &im::HashMap::new(), _line_numbers, _root)
}

/// Full-context entry point: takes sibling typed modules (same
/// package) **and** the importable-modules table (cross-package
/// dependencies) so the C codegen can resolve typedefs and field
/// accessors for types defined anywhere in the program. Generic
/// types are still skipped pending monomorphisation.
pub fn module_with_context(
    module: &TypedModule,
    siblings: &[&TypedModule],
    foreign_interfaces: &im::HashMap<EcoString, crate::type_::ModuleInterface>,
    _line_numbers: &LineNumbers,
    _root: &Utf8Path,
) -> CompiledModule {
    module_with_full_context(
        module,
        siblings,
        &[],
        foreign_interfaces,
        _line_numbers,
        _root,
    )
}

/// Variant of [`module_with_context`] that additionally takes typed
/// modules from dependency packages — used by the monomorphisation
/// pass to resolve cross-package generic-function callees. When a
/// dependency was freshly compiled in the same process its typed
/// AST is still in memory and can be threaded here; if it was loaded
/// from cache (interface only) it won't appear in this slice and
/// cross-package generic calls fall back to the unspecialised name,
/// which is the documented gap.
pub fn module_with_full_context(
    module: &TypedModule,
    siblings: &[&TypedModule],
    cross_package: &[&TypedModule],
    foreign_interfaces: &im::HashMap<EcoString, crate::type_::ModuleInterface>,
    _line_numbers: &LineNumbers,
    _root: &Utf8Path,
) -> CompiledModule {
    let mut emitter = ModuleEmitter::new(&module.name);

    // Refresh the thread-local opaque-type registry for this codegen
    // invocation. Populated with `@external(c, "header.h", "typedef")`
    // declarations from the current module + every sibling + every
    // imported module's interface. See `lookup_external_c_type` and
    // AGENTS.md §5.4. Cleared at end of function (via the
    // [`ExternalCTypeGuard`] drop guard) so a panic or early return
    // doesn't leak state.
    let _registry_guard = ExternalCTypeGuard::install(
        module,
        siblings,
        cross_package,
        foreign_interfaces,
        &mut emitter,
    );

    // Cross-package types: register every imported module's
    // value-constructor table. The mangled-name key includes the
    // module so there's no collision with siblings or with the
    // current module's own definitions.
    for (name, interface) in foreign_interfaces {
        if name.as_str() == module.name.as_str() {
            continue;
        }
        emitter.register_from_interface(name, interface);
    }
    // Seed sibling types so the current module's entries take
    // precedence on any (unlikely) name collision after mangling.
    for sibling in siblings {
        emitter.register_foreign_custom_types(
            &sibling.name,
            &sibling.definitions.custom_types,
        );
    }
    // Custom types are emitted before functions so the typedefs are
    // in scope for any function signature or body that references
    // them. We seed the type registry first so RecordAccess lowering
    // can resolve variant names while emitting function bodies.
    emitter.register_custom_types(&module.definitions.custom_types);
    emitter.register_generic_functions(&module.definitions.functions);
    // Seed the prelude's parametric types (currently just `Result(a, b)`)
    // into `generic_types` so the aggregate prepass discovers each
    // concrete instantiation and `emit_generic_instantiations` emits
    // the typedef + `Ok`/`Error` constructors + `_eq` for it. See
    // AGENTS.md §5.4 — the first piece of the Result-returning extern
    // glue work.
    emitter.register_prelude_generic_types();

    // Register generic functions from cross-package typed modules
    // we have in memory. When a dependency was freshly compiled in
    // the same process its typed AST is available and we can
    // specialise its generic functions for our concrete call sites,
    // emitting the specialised C in *our* output. Cached dependency
    // modules don't reach here — their bodies live only behind the
    // interface boundary — and cross-package generic calls into
    // them fall through to the unspecialised name. Documented as a
    // remaining gap in AGENTS.md.
    for cross in cross_package {
        emitter.register_cross_package_generic_functions(
            &cross.name,
            &cross.definitions.functions,
        );
    }

    for definition in &module.definitions.functions {
        // Skip the aggregate pre-pass for generic functions: their
        // body types contain `Var(Generic)` which would otherwise
        // produce bogus `gleam_value_t`-keyed tuple/list aggregates.
        // Concrete instantiations are walked once specialised
        // bodies are emitted (each runs its own substituted walk
        // inside `emit_function_specialised`).
        if function_is_generic(definition) {
            continue;
        }
        emitter.collect_aggregate_types(definition);
    }
    for custom_type in &module.definitions.custom_types {
        emitter.collect_aggregate_types_from_custom_type(custom_type);
    }
    for constant in &module.definitions.constants {
        emitter.collect_aggregate_types_from_constant(constant);
    }

    // Walk the monomorphisation worklist to discover every generic-
    // function instantiation reachable from a public entry point.
    // Each instantiation produces its own specialised C function in
    // the emit pass below.
    emitter.discover_generic_fn_instantiations(module, cross_package);

    // Emit one specialised typedef + constructors + `_eq` per
    // parametric-type instantiation discovered by the aggregate
    // pre-pass. Run BEFORE function bodies are emitted so the
    // per-instantiation entries are already in `custom_types` when
    // record-access / pattern-destructure lookups happen mid-body.
    emitter.emit_generic_instantiations();

    for custom_type in &module.definitions.custom_types {
        emitter.emit_custom_type(custom_type);
    }

    for constant in &module.definitions.constants {
        emitter.emit_module_constant(constant);
    }

    for definition in &module.definitions.functions {
        emitter.emit_function(definition);
    }

    // Emit one specialised C function per discovered generic-fn
    // instantiation. Each version substitutes the call-site type
    // args into the signature and body so primitives stay un-boxed.
    emitter.emit_generic_fn_instantiations();

    // Process closures collected while emitting bodies. Thunk bodies
    // may register further closures; `emit_pending_closures` loops
    // until the queue stabilises.
    emitter.emit_pending_closures();

    // Echo inspectors are similarly worklist-driven: a tuple
    // inspector may need a list inspector for an element type, etc.
    emitter.emit_pending_inspectors();

    // Module-function shims wrap bare references to functions /
    // multi-arity constructors so they can flow through the closure
    // ABI. Bodies are mechanical (forward args, ignore env), so a
    // single drain is enough.
    emitter.emit_pending_module_fn_shims();

    emitter.finish()
}

// ---------------------------------------------------------------------------
// Module emitter
// ---------------------------------------------------------------------------

struct ModuleEmitter {
    module_name: EcoString,
    /// Mangled module prefix used for every emitted C symbol from this
    /// module.
    symbol_prefix: String,
    /// Custom-type typedefs / tag enums / inline constructors. Buffered
    /// separately from `declarations` because they must be placed
    /// before the aggregate (tuple / list) typedefs in the emitted
    /// header — those aggregates may hold custom types by value and
    /// therefore need the full struct definition in scope.
    custom_type_decls: String,
    /// Forward declarations of every `_eq` helper (user types, tuples,
    /// lists). Emitted between type definitions and `_eq` bodies so an
    /// `_eq` defined earlier in the header can call another `_eq`
    /// defined later — e.g. a variant-`_eq` calling the list `_eq` of
    /// its payload type.
    eq_decls: String,
    /// Definitions of `_eq` helpers. Emitted after every `eq_decls`
    /// line so calls between them resolve regardless of source order.
    eq_defs: String,
    declarations: String,
    definitions: String,
    /// All distinct tuple types reached through this module's function
    /// signatures and bodies, keyed by their stable mangled struct name
    /// (e.g. `gleam_tuple2_int_string`). A `BTreeMap` for deterministic
    /// emission order.
    tuple_types: BTreeMap<String, Vec<Arc<Type>>>,
    /// All distinct list element types, keyed by the list's mangled
    /// struct name (e.g. `gleam_list_int`).
    list_types: BTreeMap<String, Arc<Type>>,
    /// Custom types declared in this module (and any future imported
    /// ones). Threaded into [`BodyEmitter`] via `Arc`.
    custom_types: Arc<CustomTypeRegistry>,
    /// Parametric custom types known to this module — keyed by
    /// `(module, name)` rather than by mangled name (the mangled
    /// name is per-instantiation). Each entry carries the type's
    /// generic parameters (`Type::Var(Generic{id})`s, in declared
    /// order) and the raw variants whose field types may reference
    /// those generics. When we discover an instantiation we
    /// substitute the type args into the variant field types and
    /// register the resulting concrete shape into `custom_types`.
    generic_types:
        BTreeMap<(EcoString, EcoString), GenericTypeTemplate>,
    /// Distinct generic-type instantiations reached through this
    /// module's signatures and bodies. Keyed by the per-instantiation
    /// mangled name (`my__mod__Box_int_t` and friends). The triple is
    /// `(module, name, type_args)`. Used by `finish()` to emit one
    /// specialised typedef + constructors + `_eq` per entry.
    generic_instantiations:
        BTreeMap<String, (EcoString, EcoString, Vec<Arc<Type>>)>,
    /// Generic functions defined in the current module. Each entry
    /// stores a clone of the original `TypedFunction` so the
    /// specialised emit pass can re-render the body under a
    /// concrete `{generic_id → type}` substitution. Keyed by
    /// `(module, name)` so call sites can quickly check whether a
    /// callee is generic and route through the per-instantiation
    /// mangled name.
    generic_fns: BTreeMap<(EcoString, EcoString), TypedFunction>,
    /// Distinct generic-function instantiations reached through this
    /// module's call sites. Keyed by mangled name
    /// (`my__mod__id__int` and friends); each entry is the triple
    /// `(module, name, type_args)`. Populated by the monomorphisation
    /// pre-pass; consumed by `emit_generic_fn_instantiations`.
    generic_fn_instantiations:
        BTreeMap<String, (EcoString, EcoString, Vec<Arc<Type>>)>,
    /// Snapshot of `generic_fns.keys()` shared with every
    /// [`BodyEmitter`] so call-site lowering can decide whether to
    /// append a per-instantiation suffix to a callee's name. Set
    /// after [`register_generic_functions`] runs.
    generic_fn_names: Arc<std::collections::BTreeSet<(EcoString, EcoString)>>,
    /// Cloned schemas of every registered generic function, shared
    /// with body emitters so per-call-site suffix derivation can
    /// run without a back-reference to the module emitter.
    generic_fn_templates: Arc<BTreeMap<(EcoString, EcoString), TypedFunction>>,
    /// Headers named in `@external(c, "header.h", …)` attributes —
    /// each becomes an `#include` at the top of the emitted `.c`.
    external_c_includes: std::collections::BTreeSet<EcoString>,
    /// Stable C-ABI glue typedefs already emitted in this module for
    /// `Result(T, E)`-returning externals. Keyed by the per-(T, E)
    /// mangled name (e.g. `gleam_extern_result__int__nil_t`) so
    /// duplicates across multiple `@external(c, …)` decls referencing
    /// the same instantiation are deduped to a single typedef. See
    /// AGENTS.md §5.4.
    extern_result_glue: std::collections::BTreeSet<String>,
    /// Same deduplication, but for tuple-returning externals
    /// (`gleam_extern_tuple__T1__T2_t`). The stable ABI has the same
    /// field layout as the user-monomorphised tuple struct, so the
    /// wrapper is a trivial field-by-field copy.
    extern_tuple_glue: std::collections::BTreeSet<String>,
    /// Other Gleam modules whose generated headers we need to
    /// `#include` so cross-module type references resolve. Filled
    /// during the aggregate pre-pass.
    cross_module_imports: std::collections::BTreeSet<EcoString>,
    /// Closures (`fn(...) -> ...` literals) collected while emitting
    /// function bodies. Each closure becomes an env struct + thunk
    /// function emitted at the end of `finish()`. The collector is
    /// shared with every [`BodyEmitter`] via `Rc<RefCell<…>>` so
    /// nested or chained body emissions can register more closures.
    closures: Rc<RefCell<ClosureCollector>>,
    /// Per-type `echo` inspectors. Each gets a single `static
    /// gleam_string_t <module>__inspect_<tag>(<type> v)` function,
    /// emitted alongside the closure thunks at the bottom of the
    /// `.c`. Shared with body emitters so nested expressions can
    /// register dependents lazily.
    inspectors: Rc<RefCell<InspectorCollector>>,
    /// Per-module-function thunks generated when a `ModuleSelect`
    /// is used as a value rather than as a call target. The shim
    /// has the `void *env, A1, …` shape required by closure dispatch
    /// and forwards (without env) to the real function.
    module_fn_shims: Rc<RefCell<ModuleFnShimCollector>>,
}

impl ModuleEmitter {
    fn new(module_name: &EcoString) -> Self {
        Self {
            module_name: module_name.clone(),
            symbol_prefix: mangle_module_name(module_name),
            custom_type_decls: String::new(),
            eq_decls: String::new(),
            eq_defs: String::new(),
            declarations: String::new(),
            definitions: String::new(),
            tuple_types: BTreeMap::new(),
            list_types: BTreeMap::new(),
            custom_types: Arc::new(BTreeMap::new()),
            generic_types: BTreeMap::new(),
            generic_instantiations: BTreeMap::new(),
            generic_fns: BTreeMap::new(),
            generic_fn_instantiations: BTreeMap::new(),
            generic_fn_names: Arc::new(std::collections::BTreeSet::new()),
            generic_fn_templates: Arc::new(BTreeMap::new()),
            external_c_includes: std::collections::BTreeSet::new(),
            extern_result_glue: std::collections::BTreeSet::new(),
            extern_tuple_glue: std::collections::BTreeSet::new(),
            cross_module_imports: std::collections::BTreeSet::new(),
            closures: Rc::new(RefCell::new(ClosureCollector::default())),
            inspectors: Rc::new(RefCell::new(InspectorCollector::default())),
            module_fn_shims: Rc::new(RefCell::new(ModuleFnShimCollector::default())),
        }
    }

    fn finish(self) -> CompiledModule {
        let header_guard = self
            .symbol_prefix
            .to_uppercase()
            .replace(|c: char| !c.is_ascii_alphanumeric(), "_");
        let aggregate_typedefs = render_aggregate_typedefs(
            &self.tuple_types,
            &self.list_types,
            &self.module_name,
        );
        let mut cross_module_includes = String::new();
        for module in &self.cross_module_imports {
            let safe = module.replace("/", "__");
            let _ = writeln!(cross_module_includes, "#include \"{safe}.h\"");
        }
        if !cross_module_includes.is_empty() {
            cross_module_includes.push('\n');
        }
        // Forward declarations of every `_eq` helper come before any
        // `_eq` body, so a variant `_eq` can call a list/tuple `_eq` (or
        // vice versa) without the order of type emission imposing a
        // topological constraint. Bodies follow, grouped by source.
        let mut eq_decls = String::new();
        eq_decls.push_str(&self.eq_decls);
        eq_decls.push_str(&aggregate_typedefs.eq_decls);
        let eq_decls_section = if eq_decls.is_empty() {
            String::new()
        } else {
            format!("/* Structural-equality forward declarations. */\n{eq_decls}\n")
        };
        let mut eq_defs = String::new();
        eq_defs.push_str(&self.eq_defs);
        eq_defs.push_str(&aggregate_typedefs.eq_defs);
        let eq_defs_section = if eq_defs.is_empty() {
            String::new()
        } else {
            format!("/* Structural-equality definitions. */\n{eq_defs}\n")
        };
        let h_source = format!(
            "/* Generated by the Gleam C compiler. Do not edit. */\n\
             #ifndef GLEAM_GEN_{guard}_H\n\
             #define GLEAM_GEN_{guard}_H\n\
             \n\
             #include \"prelude.h\"\n\
             {cross_module_includes}\
             \n\
             {custom_type_decls}\
             {aggregate_typedefs}\
             {eq_decls_section}\
             {eq_defs_section}\
             {declarations}\
             #endif\n",
            guard = header_guard,
            custom_type_decls = self.custom_type_decls,
            aggregate_typedefs = aggregate_typedefs.types,
            declarations = self.declarations,
        );

        let closure_decls = self.closures.borrow().decls.clone();
        let closure_section = if closure_decls.is_empty() {
            String::new()
        } else {
            format!("/* Closure env structs and thunk forward declarations. */\n{closure_decls}\n")
        };
        let inspector_decls = self.inspectors.borrow().decls.clone();
        let inspector_section = if inspector_decls.is_empty() {
            String::new()
        } else {
            format!("/* Echo inspector forward declarations. */\n{inspector_decls}\n")
        };
        let shim_decls = self.module_fn_shims.borrow().decls.clone();
        let shim_section = if shim_decls.is_empty() {
            String::new()
        } else {
            format!("/* Module-function shim forward declarations. */\n{shim_decls}\n")
        };
        let mut external_includes = String::new();
        for header in &self.external_c_includes {
            let _ = writeln!(external_includes, "#include \"{header}\"");
        }
        if !external_includes.is_empty() {
            external_includes.push('\n');
        }
        let c_source = format!(
            "/* Generated by the Gleam C compiler. Do not edit. */\n\
             /* source module: {module} */\n\
             #include \"prelude.h\"\n\
             {cross_module_includes}\
             {external_includes}\
             \n\
             {closure_section}\
             {inspector_section}\
             {shim_section}\
             {definitions}",
            module = self.module_name,
            definitions = self.definitions,
        );

        CompiledModule {
            c_source,
            h_source,
            external_c_includes: self.external_c_includes,
        }
    }

    /// Run the monomorphisation worklist starting from every public
    /// function in the module (treated as a monomorphic root). The
    /// result is filtered down to generic-function instantiations
    /// (non-empty `type_args`) defined in *this* module — those are
    /// what we need to emit specialised C functions for. Cross-
    /// module / cross-package generic callees aren't surfaced here
    /// because they live in their owner module's discovery set; the
    /// remaining gap is documented in AGENTS.md as "cross-package
    /// function-table loading".
    fn discover_generic_fn_instantiations(
        &mut self,
        module: &TypedModule,
        cross_package: &[&TypedModule],
    ) {
        use crate::monomorphisation::{
            FunctionTable, Monomorphiser,
        };
        let mut table: FunctionTable<'_> = std::collections::HashMap::new();
        for function in &module.definitions.functions {
            if let Some((_, name)) = &function.name {
                let _ = table.insert(
                    (module.name.clone(), name.clone()),
                    function,
                );
            }
        }
        // Extend the table with cross-package functions whose typed
        // AST we have. This is what makes cross-package generic-fn
        // specialisation work: the mono pass can now follow into
        // dep modules and emit their generic functions specialised
        // for our concrete call-site types.
        for cross in cross_package {
            for function in &cross.definitions.functions {
                if let Some((_, name)) = &function.name {
                    let _ = table.insert(
                        (cross.name.clone(), name.clone()),
                        function,
                    );
                }
            }
        }
        let mut monomorphiser = Monomorphiser::new(&table);
        // Root from monomorphic module-level functions only.
        // Rooting from a generic function would leave its own
        // generics unresolved (instantiated with `Var(Generic)`
        // rather than a concrete type), polluting the discovered
        // set with bogus instantiations. Concrete instantiations
        // of generic functions get reached transitively from
        // monomorphic callers.
        for function in &module.definitions.functions {
            let Some((_, name)) = &function.name else {
                continue;
            };
            if function_is_generic(function) {
                continue;
            }
            let _ = monomorphiser.enqueue_root(
                module.name.clone(),
                name.clone(),
                Vec::new(),
            );
        }
        let program = monomorphiser.run();

        // Keep only generic-fn instantiations (non-empty type_args)
        // whose callee is in our `generic_fns` registry. The mono
        // pass also records monomorphic functions (empty type_args)
        // and cross-module callees we can't specialise here.
        for (_mangled, inst) in &program.functions {
            if inst.id.type_args.is_empty() {
                continue;
            }
            let key = (inst.id.module.clone(), inst.id.name.clone());
            if !self.generic_fns.contains_key(&key) {
                continue;
            }
            let inst_mangled = generic_fn_mangled_name(
                &inst.id.module,
                &inst.id.name,
                &inst.id.type_args,
            );
            let _ = self
                .generic_fn_instantiations
                .entry(inst_mangled)
                .or_insert_with(|| (
                    inst.id.module.clone(),
                    inst.id.name.clone(),
                    inst.id.type_args.clone(),
                ));
        }
    }

    /// Register generic functions defined in the current module so
    /// the discovery pass can route call sites to per-instantiation
    /// mangled names and the emission pass can substitute generic
    /// vars in the body. A function is "generic" iff its declared
    /// signature contains at least one `Var(Generic{id})`. The
    /// stashed `TypedFunction` is cloned to keep ownership simple
    /// — Gleam functions are small relative to the rest of the
    /// codegen, so the cost is negligible.
    fn register_generic_functions(&mut self, functions: &[TypedFunction]) {
        for function in functions {
            let Some((_, name)) = &function.name else {
                continue;
            };
            if !function_is_generic(function) {
                continue;
            }
            let _ = self
                .generic_fns
                .insert((self.module_name.clone(), name.clone()), function.clone());
        }
        self.refresh_generic_fn_snapshots();
    }

    /// Register generic functions defined in another package whose
    /// typed AST we happen to have in memory. The key uses the
    /// cross-package module name, so call-site lookups distinguish
    /// these from same-module definitions. Specialised emission
    /// produces the C function in *this* module's output — the
    /// dependency package was already compiled without knowing
    /// about our concrete instantiation, so it can't have emitted
    /// the specialisation itself.
    fn register_cross_package_generic_functions(
        &mut self,
        module_name: &EcoString,
        functions: &[TypedFunction],
    ) {
        for function in functions {
            let Some((_, name)) = &function.name else {
                continue;
            };
            if !function_is_generic(function) {
                continue;
            }
            let _ = self
                .generic_fns
                .insert((module_name.clone(), name.clone()), function.clone());
        }
        self.refresh_generic_fn_snapshots();
    }

    fn refresh_generic_fn_snapshots(&mut self) {
        self.generic_fn_names = Arc::new(self.generic_fns.keys().cloned().collect());
        self.generic_fn_templates = Arc::new(self.generic_fns.clone());
    }

    fn register_custom_types(&mut self, types: &[TypedCustomType]) {
        let module_name = self.module_name.clone();
        self.register_types_into_registry(&module_name, types);
    }

    /// Seed `generic_types` with the prelude's parametric types so the
    /// aggregate prepass can discover their instantiations. Today this
    /// is just `Result(a, b)` (the other parametric prelude type, `List`,
    /// uses a separate per-element-type emission path via
    /// [`list_struct_name`] and doesn't go through `generic_types`).
    ///
    /// `Option(a)` is *not* in the prelude — it's defined in
    /// `gleam/option` and reaches this module via normal sibling /
    /// foreign-type registration, which already handles parametric
    /// custom types from imported modules.
    ///
    /// The synthesised template uses local `Generic { id }` sentinels:
    /// substitution maps are template-local — IDs only need to match
    /// between `typed_parameters` and the variant field types within
    /// this single template, not with anything else in the program.
    fn register_prelude_generic_types(&mut self) {
        use std::cell::RefCell;
        // Mirror `gleam/Result`: variants `Ok(a)` and `Error(b)` where
        // `a` and `b` are the two type parameters in declaration order.
        let ok_id: u64 = 0xC_0000_0000_0001;
        let err_id: u64 = 0xC_0000_0000_0002;
        let make_var = |id: u64| -> Arc<Type> {
            Arc::new(Type::Var {
                type_: Arc::new(RefCell::new(TypeVar::Generic { id })),
            })
        };
        let ok_var = make_var(ok_id);
        let err_var = make_var(err_id);
        let template = GenericTypeTemplate {
            typed_parameters: vec![Arc::clone(&ok_var), Arc::clone(&err_var)],
            variants: vec![
                VariantInfo {
                    name: "Ok".into(),
                    fields: vec![VariantField {
                        label: None,
                        type_: ok_var,
                    }],
                },
                VariantInfo {
                    name: "Error".into(),
                    fields: vec![VariantField {
                        label: None,
                        type_: err_var,
                    }],
                },
            ],
        };
        let _ = self
            .generic_types
            .insert(("gleam".into(), "Result".into()), template);
    }

    /// Register custom types defined in another in-package module so
    /// our codegen can resolve cross-module variant names and field
    /// accessors. Generic types are skipped (monomorphisation TODO).
    fn register_foreign_custom_types(
        &mut self,
        module_name: &EcoString,
        types: &[TypedCustomType],
    ) {
        self.register_types_into_registry(module_name, types);
    }

    /// Register custom types from a `ModuleInterface` (used for
    /// cross-*package* dependencies whose typed AST isn't available
    /// at codegen time, only their interface). Generic types are
    /// skipped pending monomorphisation.
    fn register_from_interface(
        &mut self,
        module_name: &EcoString,
        interface: &crate::type_::ModuleInterface,
    ) {
        let mut registry: CustomTypeRegistry = (*self.custom_types).clone();
        for (type_name, constructors) in &interface.types_value_constructors {
            if !constructors.type_parameters_ids.is_empty() {
                continue;
            }
            let mangled = user_type_struct_name(module_name, type_name, &[]);
            let variants: Vec<VariantInfo> = constructors
                .variants
                .iter()
                .map(|variant| VariantInfo {
                    name: variant.name.clone(),
                    fields: variant
                        .parameters
                        .iter()
                        .map(|param| VariantField {
                            label: param.label.clone(),
                            type_: Arc::clone(&param.type_),
                        })
                        .collect(),
                })
                .collect();
            let _ = registry.insert(mangled, variants);
        }
        self.custom_types = Arc::new(registry);
    }

    fn register_types_into_registry(
        &mut self,
        module_name: &EcoString,
        types: &[TypedCustomType],
    ) {
        if types.is_empty() {
            return;
        }
        // Clone the existing registry out, append, and re-wrap. The
        // `Arc<CustomTypeRegistry>` is shared with `BodyEmitter`s, so
        // we always produce a fresh registry on update.
        let mut registry: CustomTypeRegistry = (*self.custom_types).clone();
        for custom_type in types {
            let variants: Vec<VariantInfo> = custom_type
                .constructors
                .iter()
                .map(|c| VariantInfo {
                    name: c.name.clone(),
                    fields: c
                        .arguments
                        .iter()
                        .map(|argument| VariantField {
                            label: argument.label.as_ref().map(|(_, name)| name.clone()),
                            type_: Arc::clone(&argument.type_),
                        })
                        .collect(),
                })
                .collect();
            if custom_type.parameters.is_empty() {
                let mangled = user_type_struct_name(module_name, &custom_type.name, &[]);
                let _ = registry.insert(mangled, variants);
            } else {
                // Stash the generic template; per-instantiation
                // entries get computed lazily in the aggregate
                // pre-pass as concrete instantiations are
                // discovered.
                let template = GenericTypeTemplate {
                    typed_parameters: custom_type.typed_parameters.clone(),
                    variants,
                };
                let _ = self.generic_types.insert(
                    (module_name.clone(), custom_type.name.clone()),
                    template,
                );
            }
        }
        self.custom_types = Arc::new(registry);
    }

    /// Emit per-instantiation specialised typedefs / constructors /
    /// `_eq` for every parametric type discovered during the aggregate
    /// pre-pass. Each entry produces the same shape `emit_custom_type`
    /// emits for a monomorphic type, but the type name, constructor
    /// names, and variant field types all carry the per-instantiation
    /// args suffix.
    fn emit_generic_instantiations(&mut self) {
        let instantiations: Vec<(String, (EcoString, EcoString, Vec<Arc<Type>>))> = self
            .generic_instantiations
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (mangled, (module, name, type_args)) in instantiations {
            let template =
                match self.generic_types.get(&(module.clone(), name.clone())) {
                    Some(t) => t.clone(),
                    None => continue,
                };
            let subs = generic_param_subs(&template.typed_parameters, &type_args);

            // Build the per-instantiation `VariantInfo`s with every
            // generic `Type::Var` substituted to its concrete arg.
            let substituted_variants: Vec<VariantInfo> = template
                .variants
                .iter()
                .map(|v| VariantInfo {
                    name: v.name.clone(),
                    fields: v
                        .fields
                        .iter()
                        .map(|f| VariantField {
                            label: f.label.clone(),
                            type_: substitute_generic_type(&f.type_, &subs),
                        })
                        .collect(),
                })
                .collect();

            // Register into `custom_types` so downstream lookups
            // (record access, decision-tree destructure, equality)
            // resolve under the per-instantiation mangled name.
            let mut registry: CustomTypeRegistry = (*self.custom_types).clone();
            let _ = registry.insert(mangled.clone(), substituted_variants.clone());
            self.custom_types = Arc::new(registry);

            self.emit_generic_instantiation_body(
                &module,
                &name,
                &type_args,
                &mangled,
                &substituted_variants,
            );
        }
    }

    /// Render the typedef + constructors + `_eq` for a single
    /// generic-type instantiation. Mirrors [`emit_custom_type`] but
    /// keys every emitted symbol off the per-instantiation `mangled`
    /// name and uses `variants` whose field types are already
    /// substituted with concrete args.
    fn emit_generic_instantiation_body(
        &mut self,
        module: &EcoString,
        type_label: &EcoString,
        type_args: &[Arc<Type>],
        type_name: &str,
        variants: &[VariantInfo],
    ) {
        let tag_enum = format!("{type_name}_tag");
        let parent_module = module.clone();
        let parent_name = type_label.clone();
        let is_self = |field_type: &Arc<Type>| -> bool {
            // Self-recursion through the *same* instantiation: the
            // payload's resolved Named type matches the parent
            // module + name. Different instantiations of the same
            // generic (e.g. `Box(Box(Int))`) are distinct C types,
            // so they fall through this check and stay by value.
            let resolved = resolve_type(field_type);
            match resolved.as_ref() {
                Type::Named { module, name, arguments, .. } => {
                    module.as_str() == parent_module.as_str()
                        && name.as_str() == parent_name.as_str()
                        && arguments.iter().zip(type_args.iter()).all(|(a, b)| {
                            short_type_tag(a) == short_type_tag(b)
                        })
                }
                _ => false,
            }
        };
        let suffix = instantiation_arg_suffix(type_args);

        let buffer = &mut self.custom_type_decls;
        let _ = writeln!(buffer, "typedef struct {type_name} {type_name};");
        let _ = writeln!(buffer, "typedef enum {tag_enum} {{");
        for variant in variants {
            let tag = variant_tag_name(type_name, &variant.name);
            let _ = writeln!(buffer, "    {tag},");
        }
        let _ = writeln!(buffer, "}} {tag_enum};");

        let any_payload = variants.iter().any(|v| !v.fields.is_empty());
        let _ = writeln!(buffer, "struct {type_name} {{");
        let _ = writeln!(buffer, "    {tag_enum} tag;");
        if any_payload {
            let _ = writeln!(buffer, "    union {{");
            for variant in variants {
                if variant.fields.is_empty() {
                    continue;
                }
                let variant_field = mangle_ident(&variant.name);
                let _ = writeln!(buffer, "        struct {{");
                for (index, field) in variant.fields.iter().enumerate() {
                    let type_c = render_type(&field.type_, &self.module_name);
                    let field_name = match &field.label {
                        Some(label) => mangle_ident(label),
                        None => format!("_{index}"),
                    };
                    let star = if is_self(&field.type_) { "*" } else { "" };
                    let _ = writeln!(
                        buffer,
                        "            {type_c}{star} {field_name};",
                    );
                }
                let _ = writeln!(buffer, "        }} {variant_field};");
            }
            let _ = writeln!(buffer, "    }} as_;");
        }
        let _ = writeln!(buffer, "}};");

        // Per-variant constructors. The mangled name encodes the
        // instantiation's type args so distinct instantiations get
        // distinct C functions.
        //
        // The constructor is prefixed by the *type's* module, not the
        // calling module's — that keeps the symbol consistent with
        // what `try_render_direct_call` resolves at the use site,
        // which uses `constructor.variant.module`. Since the
        // constructor is `static inline`, emitting it in every
        // calling TU is fine (no link-time duplicate-symbol issue).
        for variant in variants {
            let ctor_name = format!(
                "{}__{}{}",
                mangle_module_name(module),
                mangle_ident_unsuffixed(&variant.name),
                suffix,
            );
            let tag = variant_tag_name(type_name, &variant.name);
            let mut params = Vec::with_capacity(variant.fields.len());
            for (index, field) in variant.fields.iter().enumerate() {
                let type_c = render_type(&field.type_, &self.module_name);
                let field_name = match &field.label {
                    Some(label) => mangle_ident(label),
                    None => format!("_{index}"),
                };
                params.push(format!("{type_c} {field_name}"));
            }
            let params_str = if params.is_empty() {
                "void".into()
            } else {
                params.join(", ")
            };
            let _ = writeln!(
                buffer,
                "static inline {type_name} {ctor_name}({params_str}) {{",
            );
            let _ = writeln!(buffer, "    {type_name} _v;");
            let _ = writeln!(buffer, "    _v.tag = {tag};");
            let variant_field = mangle_ident(&variant.name);
            for (index, field) in variant.fields.iter().enumerate() {
                let field_name = match &field.label {
                    Some(label) => mangle_ident(label),
                    None => format!("_{index}"),
                };
                if is_self(&field.type_) {
                    let _ = writeln!(
                        buffer,
                        "    {type_name} *_p_{field_name} = ({type_name} *)gleam_alloc(sizeof({type_name}));",
                    );
                    let _ = writeln!(buffer, "    *_p_{field_name} = {field_name};");
                    let _ = writeln!(
                        buffer,
                        "    _v.as_.{variant_field}.{field_name} = _p_{field_name};",
                    );
                } else {
                    let _ = writeln!(
                        buffer,
                        "    _v.as_.{variant_field}.{field_name} = {field_name};",
                    );
                }
            }
            let _ = writeln!(buffer, "    return _v;");
            let _ = writeln!(buffer, "}}");
        }
        let _ = writeln!(buffer);

        // Equality — forward decl + body. Same structure as
        // `emit_custom_type`.
        let _ = writeln!(
            self.eq_decls,
            "static inline bool {type_name}_eq({type_name} a, {type_name} b);",
        );
        let _ = writeln!(
            self.eq_defs,
            "static inline bool {type_name}_eq({type_name} a, {type_name} b) {{",
        );
        let _ = writeln!(self.eq_defs, "    if (a.tag != b.tag) return false;");
        let mut wrote_switch = false;
        for variant in variants {
            if variant.fields.is_empty() {
                continue;
            }
            if !wrote_switch {
                let _ = writeln!(self.eq_defs, "    switch (a.tag) {{");
                wrote_switch = true;
            }
            let tag = variant_tag_name(type_name, &variant.name);
            let variant_field = mangle_ident(&variant.name);
            let _ = writeln!(self.eq_defs, "        case {tag}: {{");
            let parts: Vec<String> = variant
                .fields
                .iter()
                .enumerate()
                .map(|(index, field)| {
                    let field_name = match &field.label {
                        Some(label) => mangle_ident(label),
                        None => format!("_{index}"),
                    };
                    let deref = if is_self(&field.type_) { "*" } else { "" };
                    render_value_eq(
                        &field.type_,
                        &format!("{deref}a.as_.{variant_field}.{field_name}"),
                        &format!("{deref}b.as_.{variant_field}.{field_name}"),
                    )
                })
                .collect();
            let _ = writeln!(self.eq_defs, "            return {};", parts.join(" && "));
            let _ = writeln!(self.eq_defs, "        }}");
        }
        if wrote_switch {
            let _ = writeln!(self.eq_defs, "        default: return true;");
            let _ = writeln!(self.eq_defs, "    }}");
        } else {
            let _ = writeln!(self.eq_defs, "    return true;");
        }
        let _ = writeln!(self.eq_defs, "}}");
        let _ = writeln!(self.eq_defs);
    }

    fn emit_custom_type(&mut self, custom_type: &TypedCustomType) {
        // Types declared with `@external(c, "header.h", "c_typedef")`
        // map straight to the user-supplied typedef — codegen emits
        // nothing, and `render_type` rewrites references via the
        // `EXTERNAL_C_TYPE_REGISTRY`. §5.4 opaque-type ABI.
        if custom_type.external_c.is_some() {
            return;
        }
        // Generic types are deferred to `emit_generic_instantiations`,
        // which emits one specialised version per discovered
        // (module, name, type_args) instantiation. The template was
        // already stashed by `register_custom_types`.
        if !custom_type.parameters.is_empty() {
            return;
        }

        let type_name = user_type_struct_name(&self.module_name, &custom_type.name, &[]);
        let tag_enum = format!("{type_name}_tag");
        let parent_module = self.module_name.clone();
        let parent_name = custom_type.name.clone();
        let is_self =
            |argument: &crate::ast::TypedRecordConstructorArg| -> bool {
                arg_is_self_recursive(&argument.type_, &parent_module, &parent_name)
            };
        let buffer = &mut self.custom_type_decls;

        let _ = writeln!(buffer, "typedef struct {type_name} {type_name};");

        // Tag enum — one tag per constructor, in declaration order so
        // the variant index matches `inferred_variant`.
        let _ = writeln!(buffer, "typedef enum {tag_enum} {{");
        for constructor in &custom_type.constructors {
            let tag = variant_tag_name(&type_name, &constructor.name);
            let _ = writeln!(buffer, "    {tag},");
        }
        let _ = writeln!(buffer, "}} {tag_enum};");

        // Tagged-union body. The `as_` field is omitted entirely when
        // every variant is nullary (C forbids empty unions).
        let any_payload = custom_type
            .constructors
            .iter()
            .any(|c| !c.arguments.is_empty());
        let _ = writeln!(buffer, "struct {type_name} {{");
        let _ = writeln!(buffer, "    {tag_enum} tag;");
        if any_payload {
            let _ = writeln!(buffer, "    union {{");
            for constructor in &custom_type.constructors {
                if constructor.arguments.is_empty() {
                    continue;
                }
                let variant_field = mangle_ident(&constructor.name);
                let _ = writeln!(buffer, "        struct {{");
                for (index, argument) in constructor.arguments.iter().enumerate() {
                    let type_c = render_type(&argument.type_, &self.module_name);
                    let field = variant_field_name(argument, index);
                    // Self-recursive fields hold the parent type by
                    // pointer to break the otherwise infinite struct
                    // size. Construction copies the value to a fresh
                    // GC allocation; reads (pattern destructure /
                    // field access) on these fields are not yet
                    // wired up — see AGENTS.md §5.3.
                    let star = if is_self(argument) { "*" } else { "" };
                    let _ = writeln!(
                        buffer,
                        "            {type_c}{star} {field};",
                        type_c = type_c,
                        star = star,
                        field = field,
                    );
                }
                let _ = writeln!(buffer, "        }} {variant_field};");
            }
            let _ = writeln!(buffer, "    }} as_;");
        }
        let _ = writeln!(buffer, "}};");

        // Per-variant constructor as a `static inline` function. The
        // mangled name is `<module>__<Variant>` so a Gleam `Variant(…)`
        // call lowers to a plain C function call.
        for constructor in &custom_type.constructors {
            let ctor_name = format!(
                "{}__{}",
                mangle_module_name(&self.module_name),
                mangle_ident_unsuffixed(&constructor.name),
            );
            let tag = variant_tag_name(&type_name, &constructor.name);
            let mut params = Vec::with_capacity(constructor.arguments.len());
            for (index, argument) in constructor.arguments.iter().enumerate() {
                let type_c = render_type(&argument.type_, &self.module_name);
                let field = variant_field_name(argument, index);
                params.push(format!("{type_c} {field}"));
            }
            let params_str = if params.is_empty() {
                "void".into()
            } else {
                params.join(", ")
            };
            let _ = writeln!(
                buffer,
                "static inline {type_name} {ctor_name}({params_str}) {{",
            );
            let _ = writeln!(buffer, "    {type_name} _v;");
            let _ = writeln!(buffer, "    _v.tag = {tag};");
            if !constructor.arguments.is_empty() {
                let variant_field = mangle_ident(&constructor.name);
                for (index, argument) in constructor.arguments.iter().enumerate() {
                    let field = variant_field_name(argument, index);
                    if is_self(argument) {
                        // Heap-box the self-reference. `gleam_alloc`
                        // is GC-tracked, so the cell stays live as
                        // long as any parent reaches it.
                        let _ = writeln!(
                            buffer,
                            "    {type_name} *_p_{field} = ({type_name} *)gleam_alloc(sizeof({type_name}));",
                        );
                        let _ = writeln!(buffer, "    *_p_{field} = {field};");
                        let _ = writeln!(
                            buffer,
                            "    _v.as_.{variant_field}.{field} = _p_{field};",
                        );
                    } else {
                        let _ = writeln!(
                            buffer,
                            "    _v.as_.{variant_field}.{field} = {field};",
                        );
                    }
                }
            }
            let _ = writeln!(buffer, "    return _v;");
            let _ = writeln!(buffer, "}}");
        }

        let _ = writeln!(buffer);

        // Structural-equality function. The tag is compared first;
        // matching tags then compare the variant's payload fields.
        // Nullary-only types still need an `_eq` so generic code that
        // calls `<type>_eq(a, b)` compiles regardless of shape.
        //
        // The forward declaration goes into `eq_decls` and the body into
        // `eq_defs`. Header assembly places every `_eq` forward decl
        // before any `_eq` definition so cross-references between them
        // (e.g. a variant `_eq` calling a list `_eq`) resolve regardless
        // of emission order.
        let _ = writeln!(
            self.eq_decls,
            "static inline bool {type_name}_eq({type_name} a, {type_name} b);",
        );
        let _ = writeln!(
            self.eq_defs,
            "static inline bool {type_name}_eq({type_name} a, {type_name} b) {{",
        );
        let _ = writeln!(self.eq_defs, "    if (a.tag != b.tag) return false;");
        let mut wrote_switch = false;
        for constructor in &custom_type.constructors {
            if constructor.arguments.is_empty() {
                continue;
            }
            if !wrote_switch {
                let _ = writeln!(self.eq_defs, "    switch (a.tag) {{");
                wrote_switch = true;
            }
            let tag = variant_tag_name(&type_name, &constructor.name);
            let variant_field = mangle_ident(&constructor.name);
            let _ = writeln!(self.eq_defs, "        case {tag}: {{");
            let parts: Vec<String> = constructor
                .arguments
                .iter()
                .enumerate()
                .map(|(index, argument)| {
                    let field = variant_field_name(argument, index);
                    let deref = if is_self(argument) { "*" } else { "" };
                    render_value_eq(
                        &argument.type_,
                        &format!("{deref}a.as_.{variant_field}.{field}"),
                        &format!("{deref}b.as_.{variant_field}.{field}"),
                    )
                })
                .collect();
            let _ = writeln!(self.eq_defs, "            return {};", parts.join(" && "));
            let _ = writeln!(self.eq_defs, "        }}");
        }
        if wrote_switch {
            let _ = writeln!(self.eq_defs, "        default: return true;");
            let _ = writeln!(self.eq_defs, "    }}");
        } else {
            let _ = writeln!(self.eq_defs, "    return true;");
        }
        let _ = writeln!(self.eq_defs, "}}");
        let _ = writeln!(self.eq_defs);
    }

    fn collect_aggregate_types_from_constant(
        &mut self,
        constant: &crate::ast::TypedModuleConstant,
    ) {
        let generic_known: std::collections::BTreeSet<_> =
            self.generic_types.keys().cloned().collect();
        let mut registry = AggregateRegistry {
            tuples: &mut self.tuple_types,
            lists: &mut self.list_types,
            generic_instantiations: &mut self.generic_instantiations,
            generic_known: &generic_known,
            cross_module_imports: &mut self.cross_module_imports,
            current_module: self.module_name.as_str(),
        };
        collect_aggregates_from_type(&constant.type_, &mut registry);
    }

    /// Emit a module-level `pub const` (or private `const`) as a
    /// `static inline` getter function. The body re-evaluates the
    /// constant expression on every call; for primitive types the C
    /// compiler trivially inlines this, and for compound types the
    /// guard / value-eq paths already memoise where it matters.
    fn emit_module_constant(&mut self, constant: &crate::ast::TypedModuleConstant) {
        let type_c = render_type(&constant.type_, &self.module_name);
        let mangled = format!(
            "{}__{}_const",
            mangle_module_name(&self.module_name),
            mangle_ident_unsuffixed(&constant.name),
        );
        let value = render_typed_constant_for_guard(&constant.value, &self.module_name);
        let _ = writeln!(
            self.definitions,
            "static inline {type_c} {mangled}(void) {{ return {value}; }}",
        );
        if matches!(constant.publicity, crate::ast::Publicity::Public) {
            let _ = writeln!(self.declarations, "{type_c} {mangled}(void);");
        }
    }

    fn collect_aggregate_types_from_custom_type(&mut self, custom_type: &TypedCustomType) {
        let generic_known: std::collections::BTreeSet<_> =
            self.generic_types.keys().cloned().collect();
        let mut registry = AggregateRegistry {
            tuples: &mut self.tuple_types,
            lists: &mut self.list_types,
            generic_instantiations: &mut self.generic_instantiations,
            generic_known: &generic_known,
            cross_module_imports: &mut self.cross_module_imports,
            current_module: self.module_name.as_str(),
        };
        for constructor in &custom_type.constructors {
            for argument in &constructor.arguments {
                collect_aggregates_from_type(&argument.type_, &mut registry);
            }
        }
    }

    fn collect_aggregate_types(&mut self, function: &TypedFunction) {
        let generic_known: std::collections::BTreeSet<_> =
            self.generic_types.keys().cloned().collect();
        let mut registry = AggregateRegistry {
            tuples: &mut self.tuple_types,
            lists: &mut self.list_types,
            generic_instantiations: &mut self.generic_instantiations,
            generic_known: &generic_known,
            cross_module_imports: &mut self.cross_module_imports,
            current_module: self.module_name.as_str(),
        };
        for argument in &function.arguments {
            collect_aggregates_from_type(&argument.type_, &mut registry);
        }
        collect_aggregates_from_type(&function.return_type, &mut registry);
        for statement in &function.body {
            collect_aggregates_from_statement(statement, &mut registry);
        }
    }

    /// Emit a specialised C function for every discovered generic-fn
    /// instantiation. Each emission goes through
    /// [`Self::emit_function_specialised`] with the substitution map
    /// computed from the callee's declared schema.
    fn emit_generic_fn_instantiations(&mut self) {
        let instantiations: Vec<(String, (EcoString, EcoString, Vec<Arc<Type>>))> = self
            .generic_fn_instantiations
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (mangled, (module, name, type_args)) in instantiations {
            let template =
                match self.generic_fns.get(&(module.clone(), name.clone())) {
                    Some(f) => f.clone(),
                    None => continue,
                };
            let subs =
                crate::monomorphisation::build_substitutions(&template, &type_args);
            self.emit_function_specialised(&template, &mangled, subs);
        }
    }

    /// Emit one specialised instantiation of a generic function.
    /// The signature uses substituted argument and return types so
    /// primitives stay unboxed; the body is rendered through a
    /// [`BodyEmitter`] whose `current_subs` is set, so any
    /// `Var(Generic{id})` references inside the body resolve to the
    /// concrete type.
    fn emit_function_specialised(
        &mut self,
        function: &TypedFunction,
        mangled: &str,
        subs: Substitutions,
    ) {
        let return_type =
            substitute_generic_type(&function.return_type, &subs);
        let return_type_c = render_type(&return_type, &self.module_name);
        let arguments_c = render_function_arguments_subbed(
            &function.arguments,
            &self.module_name,
            &subs,
        );
        let signature =
            format!("{return_type_c} {mangled}({arguments_c})");

        if function.publicity.is_public() {
            let _ = writeln!(self.declarations, "{};", signature);
        }

        if function.body.is_empty() {
            return;
        }

        let mut body_emitter = BodyEmitter::new(
            self.module_name.clone(),
            Arc::clone(&self.custom_types),
            Rc::clone(&self.closures),
            Rc::clone(&self.inspectors),
            Rc::clone(&self.module_fn_shims),
            Arc::new(BTreeMap::new()),
            subs,
            Arc::clone(&self.generic_fn_names),
            Arc::clone(&self.generic_fn_templates),
        );
        body_emitter.emit_statements(&function.body, TailForm::Return);

        let _ = writeln!(
            self.definitions,
            "{} {{\n{}}}\n",
            signature,
            body_emitter.finish(),
        );
    }

    fn emit_function(&mut self, function: &TypedFunction) {
        let Some((_, name)) = &function.name else {
            return;
        };

        // Generic functions are emitted per-instantiation by
        // `emit_generic_fn_instantiations` (called from `module()`).
        // Skip them here so we don't produce a redundant
        // `gleam_value_t`-typed version that no in-module caller
        // would actually invoke.
        //
        // Exception: a function with `@external(c, …)` and generic
        // type parameters that only appear inside opaque-typed
        // positions (e.g. `pub fn new() -> Dict(k, v)` where `Dict`
        // is opaque) erases its parameters at the C level — there's
        // just one possible C signature, so the wrapper is emitted
        // here. The instantiation worklist would never visit it
        // because the body is empty and call sites can resolve
        // directly to the single mangled name.
        if function_is_generic(function) && function.external_c.is_none() {
            return;
        }

        let mangled = format!("{}__{}", self.symbol_prefix, mangle_ident_unsuffixed(name));
        let return_type_c = render_type(&function.return_type, &self.module_name);
        let arguments_c =
            render_function_arguments(&function.arguments, &self.module_name);

        let signature = format!(
            "{return_type_c} {mangled}({arguments_c})",
            return_type_c = return_type_c,
            mangled = mangled,
            arguments_c = arguments_c,
        );

        // A C external (`@external(c, "header.h", "fn")`) becomes a
        // `#include` plus a thin wrapper that forwards to the
        // user-supplied function. The wrapper has the mangled Gleam
        // signature; callers don't need to know about the rename.
        //
        // When the return type is `Result(T, E)` we go through a
        // stable C-ABI glue struct — the handwritten extern doesn't
        // (and can't) know the user-monomorphised Result struct, so
        // the codegen synthesises a `gleam_extern_result__T__E_t`
        // typedef and a wrapper that unpacks it into the Result. See
        // AGENTS.md §5.4.
        if let Some((header, external_name, _)) = &function.external_c {
            let _ = self.external_c_includes.insert(header.clone());
            let _ = writeln!(self.declarations, "{};", signature);
            let argument_names = forward_argument_names(&function.arguments);
            let resolved_return = resolve_type(&function.return_type);
            let body = match resolved_return.as_ref() {
                Type::Named { name, module, .. }
                    if is_prelude(module) && name == "Nil" =>
                {
                    let call = format!(
                        "{external_name}({})",
                        argument_names.join(", ")
                    );
                    format!("    (void){call};\n    return gleam_nil;\n")
                }
                Type::Named {
                    name,
                    module,
                    arguments,
                    ..
                } if is_prelude(module)
                    && name == "Result"
                    && arguments.len() == 2 =>
                {
                    // Stable extern-ABI struct, one per (T, E)
                    // instantiation seen in this module.
                    let ok_type = &arguments[0];
                    let err_type = &arguments[1];
                    let ok_c = render_type(ok_type, &self.module_name);
                    let err_c = render_type(err_type, &self.module_name);
                    let ok_tag = short_type_tag(ok_type);
                    let err_tag = short_type_tag(err_type);
                    let glue_name = format!(
                        "gleam_extern_result__{ok_tag}__{err_tag}_t"
                    );
                    if self.extern_result_glue.insert(glue_name.clone()) {
                        // First time we see this (T, E) — emit the
                        // typedef into the `.c`. It's a TU-local POD
                        // so re-emitting per module is harmless.
                        let _ = writeln!(
                            self.definitions,
                            "typedef struct {glue} {{\n    \
                                 uint8_t is_ok;\n    \
                                 {ok_c} ok_value;\n    \
                                 {err_c} err_value;\n\
                             }} {glue};\n",
                            glue = glue_name,
                        );
                    }
                    // Forward-declare the extern with the stable ABI
                    // return type (overrides what the header would
                    // have given us — the header is expected to use
                    // the same name).
                    let arg_types: Vec<String> = function
                        .arguments
                        .iter()
                        .map(|a| render_type(&a.type_, &self.module_name))
                        .collect();
                    let argv = if arg_types.is_empty() {
                        "void".into()
                    } else {
                        arg_types.join(", ")
                    };
                    let _ = writeln!(
                        self.definitions,
                        "extern {glue} {external_name}({argv});\n",
                        glue = glue_name,
                    );
                    // Wrapper body: call the extern, unpack into the
                    // user-monomorphised Result via the per-
                    // instantiation `Ok` / `Error` constructors.
                    let user_result_name =
                        user_type_struct_name(module, name, arguments);
                    let ctor_suffix = instantiation_arg_suffix(arguments);
                    let ok_ctor = format!("gleam__Ok{ctor_suffix}");
                    let err_ctor = format!("gleam__Error{ctor_suffix}");
                    let mut wrapper = String::new();
                    let _ = writeln!(
                        wrapper,
                        "    {glue} _r = {external_name}({});",
                        argument_names.join(", "),
                        glue = glue_name,
                    );
                    let _ = writeln!(
                        wrapper,
                        "    return _r.is_ok ? {ok_ctor}(_r.ok_value) : {err_ctor}(_r.err_value);",
                    );
                    // Silence unused-var lint when both arms ignore _r — never the case here.
                    let _ = user_result_name; // referenced indirectly via ctors
                    wrapper
                }
                Type::Tuple { elements } if !elements.is_empty() => {
                    // Stable POD with the same `_0`, `_1`, ... layout
                    // as the user tuple struct. Wrapper is a trivial
                    // field-by-field copy — the layouts are
                    // identical, so the codegen and stdlib agree.
                    let element_tags: Vec<String> =
                        elements.iter().map(short_type_tag).collect();
                    let glue_name = format!(
                        "gleam_extern_tuple__{}_t",
                        element_tags.join("__")
                    );
                    if self.extern_tuple_glue.insert(glue_name.clone()) {
                        let mut fields = String::new();
                        for (index, element) in elements.iter().enumerate() {
                            let type_c = render_type(element, &self.module_name);
                            let _ = writeln!(
                                fields,
                                "    {type_c} _{index};",
                            );
                        }
                        let _ = writeln!(
                            self.definitions,
                            "typedef struct {glue} {{\n{fields}\
                             }} {glue};\n",
                            glue = glue_name,
                            fields = fields,
                        );
                    }
                    let arg_types: Vec<String> = function
                        .arguments
                        .iter()
                        .map(|a| render_type(&a.type_, &self.module_name))
                        .collect();
                    let argv = if arg_types.is_empty() {
                        "void".into()
                    } else {
                        arg_types.join(", ")
                    };
                    let _ = writeln!(
                        self.definitions,
                        "extern {glue} {external_name}({argv});\n",
                        glue = glue_name,
                    );
                    let user_tuple = tuple_struct_name(elements);
                    let mut wrapper = String::new();
                    let _ = writeln!(
                        wrapper,
                        "    {glue} _r = {external_name}({});",
                        argument_names.join(", "),
                        glue = glue_name,
                    );
                    let copies: Vec<String> = (0..elements.len())
                        .map(|i| format!("._{i} = _r._{i}"))
                        .collect();
                    let _ = writeln!(
                        wrapper,
                        "    return ({user_tuple}){{ {} }};",
                        copies.join(", "),
                    );
                    wrapper
                }
                _ => {
                    let call = format!(
                        "{external_name}({})",
                        argument_names.join(", ")
                    );
                    format!("    return {call};\n")
                }
            };
            let _ = writeln!(self.definitions, "{signature} {{\n{body}}}\n");
            return;
        }

        // Pure-external functions for *other* targets compile to
        // nothing on the C side — they have no Gleam body and no C
        // external to forward to.
        if function.body.is_empty() {
            return;
        }

        // Public functions get exposed in the header.
        if function.publicity.is_public() {
            let _ = writeln!(self.declarations, "{};", signature);
        }

        let mut body_emitter = BodyEmitter::new(
            self.module_name.clone(),
            Arc::clone(&self.custom_types),
            Rc::clone(&self.closures),
            Rc::clone(&self.inspectors),
            Rc::clone(&self.module_fn_shims),
            Arc::new(BTreeMap::new()),
            Substitutions::new(),
            Arc::clone(&self.generic_fn_names),
            Arc::clone(&self.generic_fn_templates),
        );
        body_emitter.emit_statements(&function.body, TailForm::Return);

        let _ = writeln!(
            self.definitions,
            "{} {{\n{}}}\n",
            signature,
            body_emitter.finish()
        );
    }

    /// Drain pending closures and emit their env struct + thunk into
    /// `definitions`. Each thunk's body may itself register further
    /// closures; we re-pop the collector until it stabilises.
    fn emit_pending_closures(&mut self) {
        loop {
            let pending = std::mem::take(&mut self.closures.borrow_mut().pending);
            if pending.is_empty() {
                break;
            }
            for spec in pending {
                self.emit_closure(&spec);
            }
        }
    }

    fn emit_closure(&mut self, spec: &ClosureSpec) {
        // The env struct + thunk forward declaration were emitted
        // eagerly into `closures.decls` at the construction site
        // (see `lower_closure`). Here we only render the thunk body.
        let env_struct = closure_env_struct_name(&self.symbol_prefix, spec.id);
        let thunk_name = closure_thunk_name(&self.symbol_prefix, spec.id);

        let return_c = render_type(&spec.return_type, &self.module_name);
        let mut params = vec!["void *env_raw".to_string()];
        let mut discard_counter = 0u32;
        for argument in &spec.arguments {
            let type_c = render_type(&argument.type_, &self.module_name);
            let name = match argument.get_variable_name() {
                Some(name) => mangle_ident(name),
                None => {
                    let n = discard_counter;
                    discard_counter += 1;
                    format!("_gleam_unused{n}")
                }
            };
            params.push(format!("{type_c} {name}"));
        }
        let params_str = params.join(", ");
        let _ = writeln!(
            self.definitions,
            "static {return_c} {thunk_name}({params_str}) {{",
        );
        if spec.captures.is_empty() {
            let _ = writeln!(self.definitions, "    (void)env_raw;");
        } else {
            let _ = writeln!(
                self.definitions,
                "    struct {env_struct} *_g_env = (struct {env_struct} *)env_raw;",
            );
        }

        // Build the captures map for the body emitter.
        let mut captures = BTreeMap::new();
        for (name, _) in &spec.captures {
            let _ = captures.insert(name.clone(), format!("_g_env->{}", mangle_ident(name)));
        }

        let mut body_emitter = BodyEmitter::new(
            self.module_name.clone(),
            Arc::clone(&self.custom_types),
            Rc::clone(&self.closures),
            Rc::clone(&self.inspectors),
            Rc::clone(&self.module_fn_shims),
            Arc::new(captures),
            Substitutions::new(),
            Arc::clone(&self.generic_fn_names),
            Arc::clone(&self.generic_fn_templates),
        );
        body_emitter.emit_statements(&spec.body, TailForm::Return);
        self.definitions.push_str(&body_emitter.finish());
        let _ = writeln!(self.definitions, "}}\n");
    }

    /// Drain the inspector worklist. Each inspector body may register
    /// more inspectors (a tuple inspector reaches for its elements'
    /// inspectors, etc.); we loop until the queue is empty.
    fn emit_pending_inspectors(&mut self) {
        loop {
            let pending: Vec<InspectorSpec> = {
                let mut col = self.inspectors.borrow_mut();
                col.pending.drain(..).collect()
            };
            if pending.is_empty() {
                break;
            }
            for spec in pending {
                self.emit_inspector(&spec);
            }
        }
    }

    /// Drain pending module-function shims. The body is mechanical
    /// — forward the arguments to the real callee — so a single
    /// pass is sufficient (shims never register more shims).
    fn emit_pending_module_fn_shims(&mut self) {
        let pending: Vec<ModuleFnShimSpec> = {
            let mut col = self.module_fn_shims.borrow_mut();
            col.pending.drain(..).collect()
        };
        for spec in pending {
            self.emit_module_fn_shim(&spec);
        }
    }

    fn emit_module_fn_shim(&mut self, spec: &ModuleFnShimSpec) {
        let return_c = render_type(&spec.return_type, &self.module_name);
        let mut params = vec!["void *env_raw".to_string()];
        let mut call_args = Vec::with_capacity(spec.arg_types.len());
        for (i, arg_type) in spec.arg_types.iter().enumerate() {
            let type_c = render_type(arg_type, &self.module_name);
            params.push(format!("{type_c} a{i}"));
            call_args.push(format!("a{i}"));
        }
        let _ = writeln!(
            self.definitions,
            "static {return_c} {name}({params}) {{",
            name = spec.name,
            params = params.join(", "),
        );
        let _ = writeln!(self.definitions, "    (void)env_raw;");
        let is_nil_return = matches!(
            resolve_type(&spec.return_type).as_ref(),
            Type::Named { name, module, .. } if is_prelude(module) && name == "Nil",
        );
        let call = format!("{}({})", spec.callee, call_args.join(", "));
        if is_nil_return {
            let _ = writeln!(self.definitions, "    (void){call};");
            let _ = writeln!(self.definitions, "    return gleam_nil;");
        } else {
            let _ = writeln!(self.definitions, "    return {call};");
        }
        let _ = writeln!(self.definitions, "}}\n");
    }

    fn emit_inspector(&mut self, spec: &InspectorSpec) {
        let Some(signature) = inspector_signature(&spec.name, &spec.type_, &self.module_name)
        else {
            return;
        };
        let _ = writeln!(self.definitions, "static {signature} {{");
        let body = self.render_inspector_body(&spec.type_);
        self.definitions.push_str(&body);
        let _ = writeln!(self.definitions, "}}\n");
    }

    fn render_inspector_body(&self, type_: &Arc<Type>) -> String {
        let resolved = resolve_type(type_);
        let mut out = String::new();
        match resolved.as_ref() {
            Type::Tuple { elements } => {
                let _ = writeln!(
                    out,
                    "    gleam_string_t s = GLEAM_STRING_LITERAL(\"#(\");",
                );
                if elements.is_empty() {
                    // `#()` — empty tuple. Just emit the closing paren.
                } else {
                    for (i, element) in elements.iter().enumerate() {
                        let accessor = format!("v._{i}");
                        let piece = stringify_value_in(
                            element,
                            &accessor,
                            &self.module_name,
                            &self.custom_types,
                            &self.inspectors,
                        );
                        let _ = writeln!(
                            out,
                            "    s = gleam_string_concat(s, {piece});",
                        );
                        if i + 1 < elements.len() {
                            let _ = writeln!(
                                out,
                                "    s = gleam_string_concat(s, GLEAM_STRING_LITERAL(\", \"));",
                            );
                        }
                    }
                }
                let _ = writeln!(
                    out,
                    "    s = gleam_string_concat(s, GLEAM_STRING_LITERAL(\")\"));",
                );
                let _ = writeln!(out, "    return s;");
            }
            Type::Named { name, module, arguments, .. }
                if is_prelude(module) && name == "List" =>
            {
                if let Some(element) = arguments.first() {
                    let piece = stringify_value_in(
                        element,
                        "v->head",
                        &self.module_name,
                        &self.custom_types,
                        &self.inspectors,
                    );
                    let _ = writeln!(
                        out,
                        "    gleam_string_t s = GLEAM_STRING_LITERAL(\"[\");",
                    );
                    let _ = writeln!(out, "    bool first = true;");
                    let _ = writeln!(out, "    while (v != 0) {{");
                    let _ = writeln!(out, "        if (!first) {{");
                    let _ = writeln!(
                        out,
                        "            s = gleam_string_concat(s, GLEAM_STRING_LITERAL(\", \"));",
                    );
                    let _ = writeln!(out, "        }}");
                    let _ = writeln!(out, "        s = gleam_string_concat(s, {piece});");
                    let _ = writeln!(out, "        first = false;");
                    let _ = writeln!(out, "        v = v->tail;");
                    let _ = writeln!(out, "    }}");
                    let _ = writeln!(
                        out,
                        "    s = gleam_string_concat(s, GLEAM_STRING_LITERAL(\"]\"));",
                    );
                    let _ = writeln!(out, "    return s;");
                }
            }
            Type::Named { module, name, .. } if module == &self.module_name => {
                let mangled = user_type_struct_name(module, name, &[]);
                let Some(variants) = self.custom_types.get(&mangled) else {
                    let _ = writeln!(
                        out,
                        "    return GLEAM_STRING_LITERAL(\"<{name}>\");",
                    );
                    return out;
                };
                let _ = writeln!(out, "    switch (v.tag) {{");
                for variant in variants {
                    let tag = variant_tag_name(&mangled, &variant.name);
                    let _ = writeln!(out, "        case {tag}: {{");
                    if variant.fields.is_empty() {
                        let _ = writeln!(
                            out,
                            "            return GLEAM_STRING_LITERAL(\"{}\");",
                            escape_c_string(&variant.name),
                        );
                    } else {
                        let _ = writeln!(
                            out,
                            "            gleam_string_t s = GLEAM_STRING_LITERAL(\"{}(\");",
                            escape_c_string(&variant.name),
                        );
                        let variant_field = mangle_ident(&variant.name);
                        for (index, field) in variant.fields.iter().enumerate() {
                            if index > 0 {
                                let _ = writeln!(
                                    out,
                                    "            s = gleam_string_concat(s, GLEAM_STRING_LITERAL(\", \"));",
                                );
                            }
                            if let Some(label) = &field.label {
                                let _ = writeln!(
                                    out,
                                    "            s = gleam_string_concat(s, GLEAM_STRING_LITERAL(\"{}: \"));",
                                    escape_c_string(label),
                                );
                            }
                            let field_name = match &field.label {
                                Some(label) => mangle_ident(label),
                                None => format!("_{index}"),
                            };
                            let deref = if arg_is_self_recursive(
                                &field.type_,
                                module,
                                name,
                            ) {
                                "*"
                            } else {
                                ""
                            };
                            let accessor =
                                format!("{deref}v.as_.{variant_field}.{field_name}");
                            let piece = stringify_value_in(
                                &field.type_,
                                &accessor,
                                &self.module_name,
                                &self.custom_types,
                                &self.inspectors,
                            );
                            let _ = writeln!(
                                out,
                                "            s = gleam_string_concat(s, {piece});",
                            );
                        }
                        let _ = writeln!(
                            out,
                            "            s = gleam_string_concat(s, GLEAM_STRING_LITERAL(\")\"));",
                        );
                        let _ = writeln!(out, "            return s;");
                    }
                    let _ = writeln!(out, "        }}");
                }
                let _ = writeln!(out, "    }}");
                let _ = writeln!(
                    out,
                    "    return GLEAM_STRING_LITERAL(\"<unknown variant>\");",
                );
            }
            _ => {
                let _ = writeln!(out, "    return GLEAM_STRING_LITERAL(\"<value>\");");
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Function-body emitter
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TailForm {
    /// Wrap the final expression in `return …;` — used at the
    /// top level of a function body.
    Return,
    /// Emit the final expression bare so it becomes the value of an
    /// enclosing GCC statement-expression `({ … })`.
    ValueOnly,
    /// Cast every value to `(void)` — used inside non-tail positions
    /// to silence `-Wunused-value` for any expression that returned
    /// something we're throwing away.
    Discard,
}

struct BodyEmitter {
    /// Indent level (each level = 4 spaces).
    indent: usize,
    /// The C statements we've emitted, line by line.
    out: String,
    /// Counter used to invent unique temporary names when needed.
    temp_counter: u32,
    /// Source module name (the un-mangled Gleam form like `my/mod`).
    /// Threaded through so [`render_type`] can recognise references
    /// to user-defined types declared in this module.
    current_module: EcoString,
    /// Shared with [`ModuleEmitter`]; consulted by RecordAccess lowering.
    custom_types: Arc<CustomTypeRegistry>,
    /// Shared with [`ModuleEmitter`]. New closures encountered while
    /// rendering expressions are pushed here so the module emitter
    /// can later emit their thunks.
    closures: Rc<RefCell<ClosureCollector>>,
    /// Shared with [`ModuleEmitter`]. Reached from `lower_echo` to
    /// register per-type inspectors lazily.
    inspectors: Rc<RefCell<InspectorCollector>>,
    /// Shared with [`ModuleEmitter`]. Reached from
    /// `lower_module_select` to register per-function shims used as
    /// closure values.
    module_fn_shims: Rc<RefCell<ModuleFnShimCollector>>,
    /// Captured-variable accessor table. Empty inside ordinary
    /// function bodies; populated when emitting a closure thunk so
    /// `Var` references to captured names lower to `_g_env-><name>`
    /// instead of the bare local name.
    captures: Arc<BTreeMap<EcoString, String>>,
    /// `{generic_id → concrete}` substitution applied to every type
    /// inspected while rendering this body. Set when emitting a
    /// specialised generic-function instantiation; empty for normal
    /// monomorphic bodies. Use [`BodyEmitter::render_type`] (the
    /// `self`-bound method) rather than the free [`render_type`]
    /// function so the subs are applied transparently.
    current_subs: Substitutions,
    /// Generic-fn registry shared with the parent module emitter.
    /// Read by [`BodyEmitter::try_render_direct_call`] to detect
    /// when a callee is generic and should route through its
    /// per-instantiation mangled name.
    generic_fns: Arc<std::collections::BTreeSet<(EcoString, EcoString)>>,
    /// Cloned schemas of every registered generic function. Used by
    /// the call-site lowering to derive the per-instantiation suffix
    /// (which generic ids are being bound to which concrete types
    /// at this call site).
    generic_fn_templates: Arc<BTreeMap<(EcoString, EcoString), TypedFunction>>,
}

impl BodyEmitter {
    fn new(
        current_module: EcoString,
        custom_types: Arc<CustomTypeRegistry>,
        closures: Rc<RefCell<ClosureCollector>>,
        inspectors: Rc<RefCell<InspectorCollector>>,
        module_fn_shims: Rc<RefCell<ModuleFnShimCollector>>,
        captures: Arc<BTreeMap<EcoString, String>>,
        current_subs: Substitutions,
        generic_fns: Arc<std::collections::BTreeSet<(EcoString, EcoString)>>,
        generic_fn_templates: Arc<BTreeMap<(EcoString, EcoString), TypedFunction>>,
    ) -> Self {
        Self {
            indent: 1,
            out: String::new(),
            temp_counter: 0,
            current_module,
            custom_types,
            closures,
            inspectors,
            module_fn_shims,
            captures,
            current_subs,
            generic_fns,
            generic_fn_templates,
        }
    }

    /// Apply `current_subs` to `t` and dispatch to the free
    /// [`render_type`]. Specialised generic-fn bodies use this so
    /// `Var(Generic{id})` references resolve to the concrete
    /// instantiation's argument; monomorphic bodies start with an
    /// empty `current_subs`, so this is a no-op for them.
    fn render_type(&self, t: &Arc<Type>) -> String {
        let substituted = substitute_generic_type(t, &self.current_subs);
        render_type(&substituted, &self.current_module)
    }

    fn finish(self) -> String {
        self.out
    }

    fn write_indent(&mut self) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
    }

    fn fresh_temp(&mut self) -> String {
        let n = self.temp_counter;
        self.temp_counter += 1;
        format!("_gleam_t{n}")
    }

    /// `tail_form` selects how the *last* statement is emitted:
    ///
    /// - `TailForm::Return` — used for function bodies; the last
    ///   expression is wrapped in `return …;`.
    /// - `TailForm::ValueOnly` — used for blocks lowered to GCC
    ///   statement-expressions (`({ … last_expr; })`); the last
    ///   expression appears as a bare statement so it becomes the
    ///   value of the statement-expression.
    /// - `TailForm::Discard` — used at non-tail positions; every
    ///   value is `(void)`-cast.
    fn emit_statements(&mut self, statements: &[TypedStatement], tail_form: TailForm) {
        let last_index = statements.len().saturating_sub(1);
        for (i, statement) in statements.iter().enumerate() {
            let is_last = i == last_index;
            let statement_form = if is_last { tail_form } else { TailForm::Discard };
            match statement {
                Statement::Expression(expr) => match statement_form {
                    TailForm::Return => {
                        self.write_indent();
                        self.out.push_str("return ");
                        let rendered = self.render_expression(expr);
                        self.out.push_str(&rendered);
                        self.out.push_str(";\n");
                    }
                    TailForm::ValueOnly => {
                        self.write_indent();
                        let rendered = self.render_expression(expr);
                        let _ = write!(self.out, "{rendered};\n");
                    }
                    TailForm::Discard => {
                        self.write_indent();
                        let rendered = self.render_expression(expr);
                        // Discarding a value: cast to void to silence
                        // -Wunused-value warnings.
                        let _ = write!(self.out, "(void)({rendered});\n");
                    }
                },
                Statement::Assignment(assignment) => {
                    self.emit_assignment(assignment);
                }
                Statement::Use(use_) => {
                    // The type checker keeps a `Statement::Use`
                    // wrapper around the desugared call; lowering is
                    // the same as for a regular expression statement.
                    match statement_form {
                        TailForm::Return => {
                            self.write_indent();
                            self.out.push_str("return ");
                            let rendered = self.render_expression(&use_.call);
                            self.out.push_str(&rendered);
                            self.out.push_str(";\n");
                        }
                        TailForm::ValueOnly => {
                            self.write_indent();
                            let rendered = self.render_expression(&use_.call);
                            let _ = write!(self.out, "{rendered};\n");
                        }
                        TailForm::Discard => {
                            self.write_indent();
                            let rendered = self.render_expression(&use_.call);
                            let _ = write!(self.out, "(void)({rendered});\n");
                        }
                    }
                }
                Statement::Assert(assertion) => {
                    let condition = self.render_expression(&assertion.value);
                    let message = match &assertion.message {
                        Some(message) => self.render_expression(message),
                        None => render_string_literal("assertion failed"),
                    };
                    self.write_indent();
                    let _ = write!(
                        self.out,
                        "if (!({condition})) gleam_panic({message});\n",
                    );
                    // An `assert` evaluates to `Nil` if it's the
                    // final expression of a block; emit the value
                    // when the surrounding tail form expects one.
                    match statement_form {
                        TailForm::Return => {
                            self.write_indent();
                            self.out.push_str("return gleam_nil;\n");
                        }
                        TailForm::ValueOnly => {
                            self.write_indent();
                            self.out.push_str("gleam_nil;\n");
                        }
                        TailForm::Discard => {}
                    }
                }
            }
        }
        if statements.is_empty() {
            match tail_form {
                TailForm::Return => {
                    self.write_indent();
                    self.out.push_str("return gleam_nil;\n");
                }
                TailForm::ValueOnly => {
                    self.write_indent();
                    self.out.push_str("gleam_nil;\n");
                }
                TailForm::Discard => {}
            }
        }
    }

    fn render_expression(&mut self, expr: &TypedExpr) -> String {
        match expr {
            TypedExpr::Int { value, .. } => format!("((gleam_int_t){value}LL)"),
            TypedExpr::Float { value, .. } => format!("((gleam_float_t){value})"),
            TypedExpr::String { value, .. } => render_string_literal(value),

            TypedExpr::Var {
                name, constructor, ..
            } => {
                // Nullary constructors are referenced like ordinary
                // variables (e.g. `Empty` not `Empty()`), but at the
                // C level they're a call into the inline factory.
                if let ValueConstructorVariant::Record {
                    name: variant_name,
                    module,
                    arity: 0,
                    ..
                } = &constructor.variant
                {
                    // Prelude nullary constructors (`True`, `False`,
                    // `Nil`) map to runtime constants, not generated
                    // factory functions — fall through to the
                    // variable-reference helper.
                    if !is_prelude(module) {
                        // Apply the per-instantiation suffix so e.g.
                        // `None: Option(Int)` resolves to
                        // `gleam__option__None__int()` (matching the
                        // emitted factory), not the bare
                        // `gleam__option__None()`.
                        return format!(
                            "{}__{}{}()",
                            mangle_module_name(module),
                            mangle_ident_unsuffixed(variant_name),
                            constructor_args_suffix(&constructor.type_),
                        );
                    }
                }
                // Captured variables (only set when emitting a
                // closure thunk body) take precedence over the bare
                // local name.
                if let Some(accessor) = self.captures.get(name) {
                    return accessor.clone();
                }
                // A bare reference to a same-module function (e.g.
                // `let f = my_fn`) needs the closure boxing — the
                // raw symbol has the wrong calling convention for
                // indirect calls.
                if let ValueConstructorVariant::ModuleFn {
                    module, name: fn_name, ..
                } = &constructor.variant
                {
                    return self.box_function_reference(
                        module,
                        fn_name,
                        &constructor.type_,
                    );
                }
                // A bare reference to a multi-arity record
                // constructor in the same module is the same story.
                if let ValueConstructorVariant::Record {
                    name: variant_name,
                    module,
                    arity,
                    ..
                } = &constructor.variant
                {
                    if *arity > 0 && !is_prelude(module) {
                        return self.box_function_reference(
                            module,
                            variant_name,
                            &constructor.type_,
                        );
                    }
                }
                // Module-level `pub const` values are emitted as
                // getter functions (`<mangled>_const()`) and called
                // here. Guards still inline the literal at
                // pattern-match time via `render_typed_constant_for_guard`.
                if let ValueConstructorVariant::ModuleConstant {
                    module,
                    name: const_name,
                    ..
                } = &constructor.variant
                {
                    return format!(
                        "{}__{}_const()",
                        mangle_module_name(module),
                        mangle_ident_unsuffixed(const_name)
                    );
                }
                render_variable_reference(name)
            }

            TypedExpr::NegateBool { value, .. } => {
                let inner = self.render_expression(value);
                format!("(!({inner}))")
            }
            TypedExpr::NegateInt { value, .. } => {
                let inner = self.render_expression(value);
                format!("(-({inner}))")
            }

            TypedExpr::BinOp {
                name, left, right, ..
            } => {
                let left_c = self.render_expression(left);
                let right_c = self.render_expression(right);
                render_binop(*name, &left_c, &right_c, &left.type_())
            }

            TypedExpr::Block { statements, .. } => {
                // Lower a block to a GCC statement-expression. Portable
                // C doesn't have these, so for v1 we accept the GCC/clang
                // dependency. A more portable lowering would hoist into
                // a helper function — left as future work.
                let mut inner = BodyEmitter::new(
                    self.current_module.clone(),
                    Arc::clone(&self.custom_types),
                    Rc::clone(&self.closures),
                    Rc::clone(&self.inspectors),
                    Rc::clone(&self.module_fn_shims),
                    Arc::clone(&self.captures),
                    self.current_subs.clone(),
                    Arc::clone(&self.generic_fns),
                    Arc::clone(&self.generic_fn_templates),
                );
                inner.indent = self.indent + 1;
                // ValueOnly: the last statement's expression appears as
                // a bare value, becoming the statement-expression's
                // result. Using Return here would `return` from the
                // enclosing function instead.
                inner.emit_statements(statements, TailForm::ValueOnly);
                let body = inner.finish();
                // Trim the trailing newline so the closing brace is on
                // the same logical line.
                let body = body.trim_end_matches('\n');
                format!("({{\n{body}\n{indent}}})", indent = "    ".repeat(self.indent))
            }

            TypedExpr::Call {
                fun, arguments, ..
            } => {
                let mut args_c = Vec::with_capacity(arguments.len());
                for argument in arguments {
                    args_c.push(self.render_expression(&argument.value));
                }
                self.render_call(fun, &args_c)
            }

            // -----------------------------------------------------------
            // The remaining variants are not yet lowered. Each emits a
            // typed placeholder (`(T){0}` or similar) so the surrounding
            // C still type-checks, plus a comment marking the gap. This
            // lets us land partial codegen without breaking the build.
            // -----------------------------------------------------------
            TypedExpr::List {
                type_,
                elements,
                tail,
                ..
            } => {
                // Pull the element type out of `List(T)`. If something
                // upstream broke the invariant fall through to the
                // typed placeholder so the surrounding C still parses.
                let resolved = resolve_type(type_);
                let element_type = match resolved.as_ref() {
                    Type::Named { arguments, name, module, .. }
                        if is_prelude(module) && name == "List" =>
                    {
                        match arguments.first() {
                            Some(t) => Arc::clone(t),
                            None => {
                                return unimplemented_expr(
                                    "list",
                                    type_,
                                    &self.current_module,
                                );
                            }
                        }
                    }
                    _ => return unimplemented_expr("list", type_, &self.current_module),
                };
                let list_name = list_struct_name(&element_type);
                // Empty-tail base case: a `..rest` spread tail, or a
                // `NULL`-cast to the list pointer type otherwise.
                let mut acc = match tail {
                    Some(tail) => self.render_expression(tail),
                    None => format!("(({list_name} *)0)"),
                };
                // Build the right-fold of cons calls in reverse so the
                // last element wraps the empty/spread tail innermost.
                for element in elements.iter().rev() {
                    let head = self.render_expression(element);
                    acc = format!("{list_name}_cons({head}, {acc})");
                }
                acc
            }
            TypedExpr::Tuple { type_, elements, .. } => {
                // Apply the body's current substitutions so any
                // generic element types resolve to their concrete
                // instantiation before computing the struct name.
                // For monomorphic bodies `current_subs` is empty
                // and this is a no-op.
                let substituted = substitute_generic_type(type_, &self.current_subs);
                let resolved = resolve_type(&substituted);
                let struct_name = match resolved.as_ref() {
                    Type::Tuple { elements } => tuple_struct_name(elements),
                    // Defensive: a `Tuple` expression should always have
                    // a `Type::Tuple` type. If something upstream broke
                    // that invariant, fall through to the placeholder.
                    _ => return unimplemented_expr("tuple", type_, &self.current_module),
                };
                if elements.is_empty() {
                    return format!("(({struct_name}){{0}})");
                }
                let mut field_inits = Vec::with_capacity(elements.len());
                for (index, element) in elements.iter().enumerate() {
                    let value = self.render_expression(element);
                    field_inits.push(format!("._{index} = {value}"));
                }
                format!("(({struct_name}){{ {} }})", field_inits.join(", "))
            }
            TypedExpr::TupleIndex { tuple, index, .. } => {
                let inner = self.render_expression(tuple);
                format!("(({inner})._{index})")
            }
            TypedExpr::Case {
                type_,
                subjects,
                clauses,
                compiled_case,
                ..
            } => self.lower_case(subjects, clauses, compiled_case, type_),
            TypedExpr::RecordAccess {
                type_,
                record,
                label,
                index,
                ..
            } => self
                .render_field_access(record, Some(label), *index)
                .unwrap_or_else(|| {
                    unimplemented_expr("record-access", type_, &self.current_module)
                }),
            TypedExpr::PositionalAccess {
                type_,
                record,
                index,
                ..
            } => self
                .render_field_access(record, None, *index)
                .unwrap_or_else(|| {
                    unimplemented_expr("positional-access", type_, &self.current_module)
                }),
            TypedExpr::ModuleSelect {
                type_,
                label,
                module_name,
                constructor,
                ..
            } => self.lower_module_select(constructor, module_name, label, type_),
            TypedExpr::Pipeline { finally, .. } => self.render_expression(finally),
            TypedExpr::Fn {
                type_,
                arguments,
                body,
                ..
            } => self.lower_closure(arguments, body, type_),
            TypedExpr::BitArray { segments, .. } => self.lower_bit_array(segments),
            TypedExpr::RecordUpdate {
                record_assignment,
                constructor,
                arguments,
                ..
            } => self.lower_record_update(
                record_assignment.as_deref(),
                constructor,
                arguments,
            ),
            TypedExpr::Echo {
                type_,
                expression,
                message,
                ..
            } => self.lower_echo(expression.as_deref(), message.as_deref(), type_),

            TypedExpr::Todo { .. } => {
                "(gleam_panic(GLEAM_STRING_LITERAL(\"todo\")), gleam_nil)".into()
            }
            TypedExpr::Panic { .. } => {
                "(gleam_panic(GLEAM_STRING_LITERAL(\"panic\")), gleam_nil)".into()
            }
            TypedExpr::Invalid { .. } => {
                "/* invalid */0".into()
            }
        }
    }

    /// Lower a field access (labelled or positional) on a value of
    /// a custom type. Returns `None` if we can't represent the access
    /// — the caller falls back to an `unimplemented_expr` placeholder.
    ///
    /// Three cases, in priority order:
    /// 1. `inferred_variant: Some(idx)` — the type checker proved
    ///    statically which variant we have, so we read the field
    ///    directly from that variant's union arm.
    /// 2. Exactly one constructor — same as case 1 with `idx = 0`.
    /// 3. Multi-variant labelled access — the Gleam type system
    ///    only allows `record.field` here when every variant has a
    ///    field with that label *and* a compatible type. We emit a
    ///    runtime tag dispatch (`v.tag == V1 ? v.as_.V1.field :
    ///    v.tag == V2 ? v.as_.V2.field : …`), wrapping the inner
    ///    expression in a GCC statement-expression so it's only
    ///    evaluated once. Positional access on multi-variant types
    ///    is rejected by the type checker, so we don't handle that.
    fn render_field_access(
        &mut self,
        record: &TypedExpr,
        label: Option<&EcoString>,
        index: u64,
    ) -> Option<String> {
        let record_type = resolve_type(&record.type_());
        let (module, type_name, inferred_variant, arguments) = match record_type.as_ref() {
            Type::Named {
                module,
                name,
                inferred_variant,
                arguments,
                ..
            } => (module.clone(), name.clone(), *inferred_variant, arguments.clone()),
            _ => return None,
        };
        let mangled = user_type_struct_name(&module, &type_name, &arguments);
        // Clone so we don't hold an immutable borrow on `self`
        // while later calls go through `&mut self` (render_expression,
        // fresh_temp, …). The registry is seeded with sibling-module
        // types via `register_foreign_custom_types`, so cross-module
        // access works as long as both modules are in the same
        // package; cross-*package* types still bail because their
        // typedef info isn't available at codegen time.
        let variants = self.custom_types.get(&mangled)?.clone();

        // Variant resolved statically.
        let static_variant = match inferred_variant {
            Some(idx) => Some(usize::from(idx)),
            None if variants.len() == 1 => Some(0),
            None => None,
        };
        if let Some(idx) = static_variant {
            let variant = variants.get(idx)?;
            let variant_field = mangle_ident(&variant.name);
            let (field, field_info) = match label {
                Some(label) => {
                    let f = mangle_ident(label);
                    let info = variant
                        .fields
                        .iter()
                        .find(|f| f.label.as_deref() == Some(label.as_str()));
                    (f, info)
                }
                None => (
                    format!("_{index}"),
                    variant.fields.get(index as usize),
                ),
            };
            let deref = match field_info {
                Some(info) if arg_is_self_recursive(&info.type_, &module, &type_name) => "*",
                _ => "",
            };
            let inner = self.render_expression(record);
            return Some(format!("({deref}({inner}).as_.{variant_field}.{field})"));
        }

        // Multi-variant access. Positional access is rejected by the
        // type checker so we only need to handle labelled access.
        let label = label?;
        let inner = self.render_expression(record);
        let temp = self.fresh_temp();
        let type_c = render_type(&record_type, &self.current_module);

        let field_name = mangle_ident(label);
        let mut branches: Vec<(String, String)> = Vec::new(); // (tag, accessor)
        for variant in &variants {
            // Only variants that actually carry this label can be
            // matched. The type checker guarantees at least one (and
            // for valid Gleam, all of them).
            let has_label = variant
                .fields
                .iter()
                .any(|f| f.label.as_deref() == Some(label.as_str()));
            if !has_label {
                continue;
            }
            let tag = variant_tag_name(&mangled, &variant.name);
            let variant_field = mangle_ident(&variant.name);
            let field_info = variant
                .fields
                .iter()
                .find(|f| f.label.as_deref() == Some(label.as_str()));
            let deref = match field_info {
                Some(info) if arg_is_self_recursive(&info.type_, &module, &type_name) => "*",
                _ => "",
            };
            branches.push((
                tag,
                format!("{deref}{temp}.as_.{variant_field}.{field_name}"),
            ));
        }
        if branches.is_empty() {
            return None;
        }

        // Build a right-associated ternary chain. The last branch is
        // the catch-all (the type system has proved one variant must
        // match), so we don't need its tag check.
        let mut iter = branches.into_iter().rev();
        let (_, last_accessor) = iter.next()?;
        let mut expr = last_accessor;
        for (tag, accessor) in iter {
            expr = format!("({temp}.tag == {tag} ? {accessor} : {expr})");
        }
        Some(format!("({{ {type_c} {temp} = {inner}; {expr}; }})"))
    }

    /// Render a Gleam function call. Direct calls — references to
    /// `ModuleFn`s or record constructors — lower to plain C calls.
    /// Anything else (function-typed locals, closures returned from
    /// other calls, …) goes through the indirect path: cast the
    /// closure's `fn` field to the right shape and forward `env` as
    /// the first argument.
    fn render_call(&mut self, fun: &TypedExpr, args: &[String]) -> String {
        if let Some(direct) = self.try_render_direct_call(fun) {
            return format!("{direct}({})", args.join(", "));
        }
        self.render_indirect_call(fun, args)
    }

    fn try_render_direct_call(&mut self, fun: &TypedExpr) -> Option<String> {
        match fun {
            TypedExpr::Var { constructor, .. } => match &constructor.variant {
                ValueConstructorVariant::ModuleFn {
                    module, name: fn_name, ..
                } => Some(format!(
                    "{}__{}{}",
                    mangle_module_name(module),
                    mangle_ident_unsuffixed(fn_name),
                    self.module_fn_instantiation_suffix(
                        module, fn_name, &constructor.type_,
                    ),
                )),
                ValueConstructorVariant::Record {
                    module, name: fn_name, ..
                } => Some(format!(
                    "{}__{}{}",
                    mangle_module_name(module),
                    mangle_ident_unsuffixed(fn_name),
                    constructor_args_suffix(&constructor.type_),
                )),
                _ => None,
            },
            TypedExpr::ModuleSelect {
                module_name, label, type_, constructor, ..
            } => {
                let suffix = match constructor {
                    crate::type_::ModuleValueConstructor::Fn { .. } => self
                        .module_fn_instantiation_suffix(module_name, label, type_),
                    _ => constructor_args_suffix(type_),
                };
                Some(format!(
                    "{}__{}{}",
                    mangle_module_name(module_name),
                    mangle_ident_unsuffixed(label),
                    suffix,
                ))
            }
            _ => None,
        }
    }

    /// Per-instantiation suffix for a module-function callee. When
    /// the callee is a registered generic function and we can
    /// derive its concrete type args at the call site, append a
    /// suffix matching the specialised emit. Otherwise (monomorphic
    /// callee, cross-package callee not registered, or unresolved
    /// type args) return an empty suffix so the call falls through
    /// to the unspecialised mangled name.
    fn module_fn_instantiation_suffix(
        &self,
        module: &EcoString,
        name: &EcoString,
        concrete_callee_type: &Arc<Type>,
    ) -> String {
        if !self
            .generic_fns
            .contains(&(module.clone(), name.clone()))
        {
            return String::new();
        }
        // Apply this body's current substitutions first — relevant
        // when a specialised generic body calls another generic
        // function whose args mention the outer body's generics.
        let subbed = substitute_generic_type(concrete_callee_type, &self.current_subs);
        let template = match self
            .generic_fn_templates
            .get(&(module.clone(), name.clone()))
        {
            Some(t) => t,
            None => return String::new(),
        };
        let mut table: crate::monomorphisation::FunctionTable<'_> =
            std::collections::HashMap::new();
        let _ = table.insert((module.clone(), name.clone()), template);
        match crate::monomorphisation::derive_type_args_for_callee(
            module, name, &subbed, &table,
        ) {
            Some(args) if !args.is_empty() => instantiation_arg_suffix(&args),
            _ => String::new(),
        }
    }

    /// Render an indirect call through a `gleam_closure_t`. We need
    /// the closure's full Gleam function type (arg types + return)
    /// to build the C function-pointer cast — without it we can only
    /// emit a placeholder.
    fn render_indirect_call(&mut self, fun: &TypedExpr, args: &[String]) -> String {
        let fn_type = resolve_type(&fun.type_());
        let (arg_types, return_type) = match fn_type.as_ref() {
            Type::Fn { arguments, return_ } => (arguments.clone(), return_.clone()),
            _ => {
                let _ = args;
                return "/* TODO(target-c): non-function call target */ 0".into();
            }
        };
        let return_c = render_type(&return_type, &self.current_module);
        let mut cast_params = vec!["void *".to_string()];
        for type_ in &arg_types {
            cast_params.push(render_type(type_, &self.current_module));
        }
        let cast = format!("({return_c} (*)({}))", cast_params.join(", "));
        let temp = self.fresh_temp();
        let fun_c = self.render_expression(fun);
        let mut call_args = vec![format!("{temp}.env")];
        for arg in args {
            call_args.push(arg.clone());
        }
        format!(
            "({{ gleam_closure_t {temp} = {fun_c}; ({cast}{temp}.fn)({}); }})",
            call_args.join(", "),
        )
    }

    /// Lower a `fn(...) -> ...` literal to a `gleam_closure_t`.
    /// Side-effect: registers a [`ClosureSpec`] with the module's
    /// collector so the env struct + thunk get emitted alongside the
    /// rest of the module's functions.
    fn lower_closure(
        &mut self,
        arguments: &[TypedArg],
        body: &[TypedStatement],
        type_: &Arc<Type>,
    ) -> String {
        // Compute free variables so we know what to capture. Anything
        // already in `self.captures` must be threaded through the new
        // closure's env too — those names came from a *surrounding*
        // closure's env, not the local stack frame, so the inner
        // thunk has to receive a copy.
        let mut bound: HashSet<EcoString> = HashSet::new();
        for argument in arguments {
            if let Some(name) = argument.get_variable_name() {
                let _ = bound.insert(name.clone());
            }
        }
        let mut captures: BTreeMap<EcoString, Arc<Type>> = BTreeMap::new();
        for statement in body {
            collect_free_in_statement(statement, &mut bound, &mut captures);
        }
        // Drop captures of names we don't recognise — the type checker
        // can produce references to module-level constants etc that
        // aren't real locals. Filter to names we have a binding for.
        // For v1 we don't have a fully accurate "is this a local"
        // signal here, so we trust the LocalVariable filter inside
        // `collect_free_in_*`.

        let captures_vec: Vec<(EcoString, Arc<Type>)> =
            captures.into_iter().collect();

        let return_type = match resolve_type(type_).as_ref() {
            Type::Fn { return_, .. } => Arc::clone(return_),
            _ => Arc::clone(type_),
        };

        let module_prefix = mangle_module_name(&self.current_module);
        let id = {
            let mut col = self.closures.borrow_mut();
            let id = col.next_id;
            col.next_id += 1;
            // Eager declarations: env struct + thunk forward
            // declaration. These must appear before any function body
            // that references the thunk's address.
            let env_struct = closure_env_struct_name(&module_prefix, id);
            let thunk_name = closure_thunk_name(&module_prefix, id);
            let _ = writeln!(col.decls, "struct {env_struct} {{");
            if captures_vec.is_empty() {
                let _ = writeln!(col.decls, "    char _gleam_unit;");
            } else {
                for (name, type_) in &captures_vec {
                    let type_c = render_type(type_, &self.current_module);
                    let _ = writeln!(
                        col.decls,
                        "    {type_c} {name};",
                        name = mangle_ident(name),
                    );
                }
            }
            let _ = writeln!(col.decls, "}};");
            let return_c = render_type(&return_type, &self.current_module);
            let mut params = vec!["void *env_raw".to_string()];
            let mut discard_counter = 0u32;
            for argument in arguments {
                let type_c = render_type(&argument.type_, &self.current_module);
                let name = match argument.get_variable_name() {
                    Some(name) => mangle_ident(name),
                    None => {
                        let n = discard_counter;
                        discard_counter += 1;
                        format!("_gleam_unused{n}")
                    }
                };
                params.push(format!("{type_c} {name}"));
            }
            let _ = writeln!(
                col.decls,
                "static {return_c} {thunk_name}({});",
                params.join(", "),
            );
            col.pending.push(ClosureSpec {
                id,
                captures: captures_vec.clone(),
                arguments: arguments.to_vec(),
                return_type: Arc::clone(&return_type),
                body: body.to_vec(),
            });
            id
        };

        let env_struct = closure_env_struct_name(&module_prefix, id);
        let thunk_name = closure_thunk_name(&module_prefix, id);

        // Construction. Allocate the env struct (if any captures) and
        // copy each captured value in. The result is a compound
        // literal of `gleam_closure_t`. For zero-capture closures the
        // env pointer is left null.
        if captures_vec.is_empty() {
            return format!(
                "((gleam_closure_t){{ .fn = (void *){thunk_name}, .env = (void *)0 }})",
            );
        }

        let env_temp = self.fresh_temp();
        let mut buf = String::new();
        let _ = writeln!(
            buf,
            "({{ struct {env_struct} *{env_temp} = (struct {env_struct} *)gleam_alloc(sizeof(struct {env_struct}));",
        );
        for (name, _) in &captures_vec {
            let mangled = mangle_ident(name);
            // The captured value is whatever the *surrounding* scope
            // calls it: either a bare local, or — if we're already
            // inside an enclosing closure's thunk — the env pointer
            // for that outer closure.
            let outer = match self.captures.get(name) {
                Some(accessor) => accessor.clone(),
                None => render_variable_reference(name),
            };
            let _ = writeln!(buf, "{env_temp}->{mangled} = {outer};",);
        }
        let _ = write!(
            buf,
            "(gleam_closure_t){{ .fn = (void *){thunk_name}, .env = (void *){env_temp} }}; }})",
        );
        buf
    }
}

// ---------------------------------------------------------------------------
// Case / pattern matching lowering
// ---------------------------------------------------------------------------

/// Per-Variable accessor table built up while descending the decision
/// tree. Keys are `Variable.id`s (from the exhaustiveness IR); values
/// are the C expression that reads the corresponding piece of the
/// subject (e.g. `_g_subj7.as_.Cat._0`). The table grows monotonically
/// as we enter destructuring branches; we clone-and-extend at each
/// level so siblings don't see each other's bindings.
type Accessors = BTreeMap<usize, String>;

impl BodyEmitter {
    /// Lower a `case` expression to a GCC statement-expression. The
    /// shape is:
    ///
    /// ```c
    /// ({
    ///     T0 _g_subj0 = <subject0>;
    ///     T_result _g_caseN = (T_result){0};
    ///     if (<check>) { ... _g_caseN = <body>; }
    ///     else if (<check>) { ... _g_caseN = <body>; }
    ///     else { ... }
    ///     _g_caseN;
    /// })
    /// ```
    ///
    /// Lower a `..base, field: value` record update. The type checker
    /// has already expanded the argument list to cover *every* field
    /// of the constructor — overridden fields carry the new value,
    /// untouched fields are filled in with a `RecordAccess` on the
    /// base. So at this point we only need to:
    ///
    /// 1. Materialise the optional temp binding (`record_assignment`
    ///    is `Some` whenever the base expression isn't already a
    ///    simple variable; the rendered arguments reference that
    ///    temp via its compiler-chosen name `_record`).
    /// 2. Emit a plain constructor call.
    ///
    /// When there's no temp binding the base is already a `Var`, so
    /// the arguments reference it directly and we can return the
    /// call expression as-is.
    fn lower_record_update(
        &mut self,
        record_assignment: Option<&crate::ast::RecordUpdateAssignment>,
        constructor: &TypedExpr,
        arguments: &[crate::ast::CallArg<TypedExpr>],
    ) -> String {
        let mut args_c = Vec::with_capacity(arguments.len());
        for argument in arguments {
            args_c.push(self.render_expression(&argument.value));
        }
        let call = self.render_call(constructor, &args_c);

        match record_assignment {
            None => call,
            Some(assignment) => {
                let value = self.render_expression(&assignment.value);
                let type_c =
                    render_type(&assignment.value.type_(), &self.current_module);
                let name = mangle_ident(&assignment.name);
                format!("({{ {type_c} {name} = {value}; {call}; }})")
            }
        }
    }

    /// Lower a `<<...>>` bit-array literal. The fast path folds every
    /// segment to a constant byte sequence at compile time and emits a
    /// single `gleam_bitarray_new`. When a segment carries a variable
    /// value the codegen falls back to building each segment at
    /// runtime as its own `gleam_bitarray_t` and concatenating with
    /// `gleam_bitarray_concat`. Constant runs in the mixed case are
    /// still coalesced into a single byte literal to keep the chain
    /// short. Anything we can't represent (sub-byte sizes,
    /// UTF-16/32, codepoints, float segments, signed/native ints)
    /// still falls back to a `gleam_unreachable` trap.
    fn lower_bit_array(&mut self, segments: &[TypedExprBitArraySegment]) -> String {
        // Fast path: every segment folds to a constant.
        let mut fast: Vec<u8> = Vec::new();
        let mut all_constant = true;
        for segment in segments {
            if !try_fold_bit_array_segment(segment, &mut fast) {
                all_constant = false;
                break;
            }
        }
        if all_constant {
            return render_constant_bit_array(&fast);
        }

        // Mixed path: walk segments, coalescing constant runs while
        // emitting a runtime piece for each variable segment.
        let mut pieces: Vec<String> = Vec::new();
        let mut run: Vec<u8> = Vec::new();
        let flush_run = |run: &mut Vec<u8>, pieces: &mut Vec<String>| {
            if !run.is_empty() {
                pieces.push(render_constant_bit_array(run));
                run.clear();
            }
        };
        for segment in segments {
            // Try to fold this segment alone (so its bytes append to
            // the current run without growing across variable
            // segments).
            let pre_run_len = run.len();
            if try_fold_bit_array_segment(segment, &mut run) {
                continue;
            }
            run.truncate(pre_run_len);
            flush_run(&mut run, &mut pieces);
            match self.render_variable_bit_array_segment(segment) {
                Some(piece) => pieces.push(piece),
                None => {
                    return "(gleam_unreachable(\"non-constant bit-array segment \
                            (TODO target-c)\"), (gleam_bitarray_t){0})"
                        .into();
                }
            }
        }
        flush_run(&mut run, &mut pieces);

        let mut iter = pieces.into_iter();
        let Some(first) = iter.next() else {
            return "gleam_bitarray_new((const uint8_t[]){0}, 0)".into();
        };
        let mut expr = first;
        for next in iter {
            expr = format!("gleam_bitarray_concat({expr}, {next})");
        }
        expr
    }

    /// Render a single variable-valued bit-array segment as a
    /// `gleam_bitarray_t` expression. Returns `None` for shapes that
    /// have no runtime support yet (sub-byte sizes, signed/native
    /// ints, float segments, UTF-16/32, codepoints).
    fn render_variable_bit_array_segment(
        &mut self,
        segment: &TypedExprBitArraySegment,
    ) -> Option<String> {
        // Reject unsupported options first. Booleans tracking which
        // capability the segment requested are easier than re-walking
        // the option list.
        let mut is_bytes = false;
        let mut is_bits = false;
        let mut is_utf8 = false;
        let mut is_utf16 = false;
        let mut is_utf32 = false;
        let mut is_utf8_cp = false;
        let mut is_utf16_cp = false;
        let mut is_utf32_cp = false;
        let mut is_float = false;
        // The size of this segment in bits. `Constant(n)` means the
        // codegen can pick a byte-keyed helper at compile time;
        // `Runtime(expr)` means the bit count is only known at run
        // time, so the codegen routes through a `_bits` helper that
        // asserts byte alignment at runtime.
        enum SegSize {
            Default,
            Constant(u32),
            Runtime(String),
        }
        let mut size: SegSize = SegSize::Default;
        let mut size_is_constant_byte_aligned = true;
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Endian {
            Big,
            Little,
            Native,
        }
        let mut endian = Endian::Big;
        for option in &segment.options {
            match option {
                BitArrayOption::Bytes { .. } => is_bytes = true,
                BitArrayOption::Bits { .. } => is_bits = true,
                BitArrayOption::Utf8 { .. } => is_utf8 = true,
                BitArrayOption::Utf16 { .. } => is_utf16 = true,
                BitArrayOption::Utf32 { .. } => is_utf32 = true,
                BitArrayOption::Float { .. } => is_float = true,
                // `Signed` and `Unsigned` only affect interpretation
                // on read; the wire bytes are identical, so writes
                // don't care.
                BitArrayOption::Int { .. }
                | BitArrayOption::Unsigned { .. }
                | BitArrayOption::Signed { .. } => {}
                BitArrayOption::Big { .. } => endian = Endian::Big,
                BitArrayOption::Little { .. } => endian = Endian::Little,
                BitArrayOption::Native { .. } => endian = Endian::Native,
                BitArrayOption::Size { value, .. } => match value.as_ref() {
                    TypedExpr::Int { int_value, .. } => match int_value.to_u32() {
                        Some(n) if n % 8 == 0 => size = SegSize::Constant(n),
                        Some(n) => {
                            // Sub-byte constant: route through the
                            // bit-keyed helper (it now supports any
                            // 1..64 bit width via shift/mask).
                            size = SegSize::Runtime(n.to_string());
                        }
                        None => size_is_constant_byte_aligned = false,
                    },
                    other => {
                        // Non-literal size → emit a runtime helper.
                        // Note: `self.render_expression` is `&mut`,
                        // so we have to use a partial borrow here.
                        let expr = self.render_expression(other);
                        size = SegSize::Runtime(expr);
                    }
                },
                BitArrayOption::Utf8Codepoint { .. } => is_utf8_cp = true,
                BitArrayOption::Utf16Codepoint { .. } => is_utf16_cp = true,
                BitArrayOption::Utf32Codepoint { .. } => is_utf32_cp = true,
                BitArrayOption::Unit { .. } => return None,
            }
        }
        if !size_is_constant_byte_aligned {
            return None;
        }

        // Single-codepoint segments. The value is an `Int` holding
        // the Unicode codepoint; the helper encodes it in the
        // requested form. Sizes are implicit per encoding (1-4 for
        // UTF-8, 2 or 4 for UTF-16, always 4 for UTF-32), so an
        // explicit `:size` would be a type-checker bug.
        if is_utf8_cp {
            let value_c = self.render_expression(&segment.value);
            return Some(format!(
                "gleam_bitarray_from_utf8_codepoint((gleam_utf_codepoint_t)({value_c}))"
            ));
        }
        if is_utf16_cp {
            let helper = match endian {
                Endian::Big => "gleam_bitarray_from_utf16_codepoint_be",
                Endian::Little => "gleam_bitarray_from_utf16_codepoint_le",
                Endian::Native => "gleam_bitarray_from_utf16_codepoint_native",
            };
            let value_c = self.render_expression(&segment.value);
            return Some(format!("{helper}((gleam_utf_codepoint_t)({value_c}))"));
        }
        if is_utf32_cp {
            let helper = match endian {
                Endian::Big => "gleam_bitarray_from_utf32_codepoint_be",
                Endian::Little => "gleam_bitarray_from_utf32_codepoint_le",
                Endian::Native => "gleam_bitarray_from_utf32_codepoint_native",
            };
            let value_c = self.render_expression(&segment.value);
            return Some(format!("{helper}((gleam_utf_codepoint_t)({value_c}))"));
        }

        // Float segments: the value is a `gleam_float_t` (C `double`)
        // and the runtime helper takes the byte size (4 = single,
        // 8 = double precision; default 8 when no `:size(n)` given).
        let value_type = resolve_type(&segment.value.type_());
        let is_float_typed = matches!(
            value_type.as_ref(),
            Type::Named { module, name, .. }
                if is_prelude(module) && name == "Float"
        );
        if is_float || is_float_typed {
            // Constant size: pick a 32- or 64-bit byte-keyed helper
            // at compile time. Runtime size: route through the
            // `_bits` helper which asserts `bit_size ∈ {32, 64}` at
            // run time.
            match size {
                SegSize::Runtime(size_expr) => {
                    let helper = match endian {
                        Endian::Big => "gleam_bitarray_from_float_be_bits",
                        Endian::Little => "gleam_bitarray_from_float_le_bits",
                        Endian::Native => "gleam_bitarray_from_float_native_bits",
                    };
                    let value_c = self.render_expression(&segment.value);
                    return Some(format!(
                        "{helper}((gleam_float_t)({value_c}), (size_t)({size_expr}))"
                    ));
                }
                _ => {
                    let size_bits = match size {
                        SegSize::Default => 64,
                        SegSize::Constant(n) => n,
                        SegSize::Runtime(_) => unreachable!(),
                    };
                    if size_bits != 16 && size_bits != 32 && size_bits != 64 {
                        return None;
                    }
                    let byte_size = (size_bits / 8) as usize;
                    let helper = match endian {
                        Endian::Big => "gleam_bitarray_from_float_be",
                        Endian::Little => "gleam_bitarray_from_float_le",
                        Endian::Native => "gleam_bitarray_from_float_native",
                    };
                    let value_c = self.render_expression(&segment.value);
                    return Some(format!(
                        "{helper}((gleam_float_t)({value_c}), {byte_size})"
                    ));
                }
            }
        }

        let value_c = self.render_expression(&segment.value);

        // String-typed segment.
        let is_string = matches!(
            value_type.as_ref(),
            Type::Named { module, name, .. }
                if is_prelude(module) && name == "String"
        );

        // Wide string encodings: walk the UTF-8 source and re-emit
        // as UTF-16 / UTF-32 code units. The helpers handle
        // surrogate pairs for UTF-16 supplementary codepoints.
        if is_utf16 {
            let helper = match endian {
                Endian::Big => "gleam_bitarray_from_string_utf16_be",
                Endian::Little => "gleam_bitarray_from_string_utf16_le",
                Endian::Native => "gleam_bitarray_from_string_utf16_native",
            };
            return Some(format!("{helper}({value_c})"));
        }
        if is_utf32 {
            let helper = match endian {
                Endian::Big => "gleam_bitarray_from_string_utf32_be",
                Endian::Little => "gleam_bitarray_from_string_utf32_le",
                Endian::Native => "gleam_bitarray_from_string_utf32_native",
            };
            return Some(format!("{helper}({value_c})"));
        }

        // Plain UTF-8 (default for string-typed segments): borrow
        // the string's underlying bytes verbatim.
        if is_utf8 || is_string {
            return Some(format!("gleam_bitarray_from_string({value_c})"));
        }

        // BitArray-typed segment (`:bytes` / `:bits` options or
        // default for bit-array values): pass through directly.
        let is_bitarray = matches!(
            value_type.as_ref(),
            Type::Named { module, name, .. }
                if is_prelude(module) && name == "BitArray"
        );
        if is_bytes || is_bits || is_bitarray {
            return Some(value_c);
        }

        // Default: an `Int` segment. Default size is 8 bits unless
        // overridden. Constant byte-aligned sizes use the byte-keyed
        // helper; a runtime-sized segment routes through the
        // bit-keyed helper, which asserts byte alignment at run
        // time (sub-byte alignment traps via `gleam_unreachable`).
        match size {
            SegSize::Runtime(size_expr) => {
                let helper = match endian {
                    Endian::Big => "gleam_bitarray_from_int_be_bits",
                    Endian::Little => "gleam_bitarray_from_int_le_bits",
                    Endian::Native => "gleam_bitarray_from_int_native_bits",
                };
                Some(format!(
                    "{helper}((gleam_int_t)({value_c}), (size_t)({size_expr}))"
                ))
            }
            _ => {
                let size_bits = match size {
                    SegSize::Default => 8,
                    SegSize::Constant(n) => n,
                    SegSize::Runtime(_) => unreachable!(),
                };
                let byte_size = (size_bits / 8) as usize;
                let helper = match endian {
                    Endian::Big => "gleam_bitarray_from_int_be",
                    Endian::Little => "gleam_bitarray_from_int_le",
                    Endian::Native => "gleam_bitarray_from_int_native",
                };
                Some(format!("{helper}((gleam_int_t)({value_c}), {byte_size})"))
            }
        }
    }

    /// Lower a `ModuleSelect` used as a value (i.e. not as the
    /// callee of a `Call` — those go through `try_render_direct_call`).
    /// Functions and constructors become `gleam_closure_t` values
    /// boxed around a per-callee shim with the standard
    /// `(void *env, args...)` shape; constants inline their literal
    /// when it's a primitive and fall through to a placeholder
    /// otherwise.
    fn lower_module_select(
        &mut self,
        constructor: &crate::type_::ModuleValueConstructor,
        module_name: &EcoString,
        label: &EcoString,
        type_: &Arc<Type>,
    ) -> String {
        use crate::type_::ModuleValueConstructor;
        match constructor {
            ModuleValueConstructor::Fn { module, name, .. } => {
                self.box_function_reference(module, name, type_)
            }
            ModuleValueConstructor::Record { arity: 0, name, .. } => {
                // Nullary constructor used as a value: invoke the
                // constructor (a `static inline` fn we emitted with
                // `emit_custom_type`).
                format!(
                    "{}__{}()",
                    mangle_module_name(module_name),
                    mangle_ident_unsuffixed(name),
                )
            }
            ModuleValueConstructor::Record { name, .. } => {
                // Multi-arity constructor used as a function value.
                self.box_function_reference(module_name, name, type_)
            }
            ModuleValueConstructor::Constant { literal, .. } => {
                render_typed_constant_for_guard(literal, &self.current_module)
            }
        }
    }

    /// Construct the `gleam_closure_t` literal that boxes a module
    /// function (or constructor) into the runtime closure ABI. The
    /// shim — generated once per callee — adapts the
    /// `(void *env, args...)` calling convention closures use to
    /// the bare `(args...)` shape of the underlying function.
    fn box_function_reference(
        &mut self,
        module: &EcoString,
        name: &EcoString,
        fn_type: &Arc<Type>,
    ) -> String {
        let resolved = resolve_type(fn_type);
        let (arg_types, return_type) = match resolved.as_ref() {
            Type::Fn { arguments, return_ } => (arguments.clone(), return_.clone()),
            _ => {
                return unimplemented_expr(
                    "non-Fn module-select",
                    fn_type,
                    &self.current_module,
                );
            }
        };
        let callee = format!(
            "{}__{}",
            mangle_module_name(module),
            mangle_ident_unsuffixed(name)
        );
        let shim_prefix = mangle_module_name(&self.current_module);
        let shim_name = format!("{shim_prefix}__shim_{}", callee);
        let mut col = self.module_fn_shims.borrow_mut();
        if col.seen.insert(shim_name.clone()) {
            // Forward declaration so the function literal below
            // sees the symbol.
            let return_c = render_type(&return_type, &self.current_module);
            let mut params = vec!["void *env_raw".to_string()];
            for (i, arg_type) in arg_types.iter().enumerate() {
                let type_c = render_type(arg_type, &self.current_module);
                params.push(format!("{type_c} a{i}"));
            }
            let _ = writeln!(
                col.decls,
                "static {return_c} {shim_name}({});",
                params.join(", "),
            );
            col.pending.push_back(ModuleFnShimSpec {
                name: shim_name.clone(),
                callee,
                return_type: Arc::clone(&return_type),
                arg_types,
            });
        }
        format!(
            "((gleam_closure_t){{ .fn = (void *){shim_name}, .env = (void *)0 }})"
        )
    }

    /// `Decision::Fail` lowers to `gleam_panic(...)`; the type checker
    /// guarantees this is unreachable but we still need something
    /// valid where C expects a statement.
    ///
    /// Variants intentionally not yet supported (each falls through
    /// with a TODO comment): `RuntimeCheck::BitArray`. Float, string
    /// prefix, and guards are now handled.
    fn lower_case(
        &mut self,
        subjects: &[TypedExpr],
        clauses: &[TypedClause],
        compiled: &CompiledCase,
        type_: &Arc<Type>,
    ) -> String {
        let result_type = render_type(type_, &self.current_module);
        let result_var = self.fresh_temp();
        let inner_indent = self.indent + 1;

        let mut accessors: Accessors = BTreeMap::new();
        let mut body = String::new();

        let _ = writeln!(
            body,
            "{indent}{result_type} {result_var} = ({result_type}){{0}};",
            indent = indent_str(inner_indent),
        );

        for (index, subject) in subjects.iter().enumerate() {
            let Some(var) = compiled.subject_variables.get(index) else {
                continue;
            };
            let name = subject_var_name(var.id);
            let type_c = render_type(&var.type_, &self.current_module);
            let value = self.render_expression(subject);
            let _ = writeln!(
                body,
                "{indent}{type_c} {name} = {value};",
                indent = indent_str(inner_indent),
            );
            let _ = accessors.insert(var.id, name);
        }

        self.emit_decision(
            &compiled.tree,
            clauses,
            &accessors,
            &result_var,
            inner_indent,
            &mut body,
        );

        let _ = writeln!(
            body,
            "{indent}{result_var};",
            indent = indent_str(inner_indent),
        );

        let body = body.trim_end_matches('\n');
        format!(
            "({{\n{body}\n{outer}}})",
            outer = indent_str(self.indent),
        )
    }

    fn emit_decision(
        &mut self,
        decision: &Decision,
        clauses: &[TypedClause],
        accessors: &Accessors,
        result_var: &str,
        indent: usize,
        out: &mut String,
    ) {
        match decision {
            Decision::Run { body } => {
                self.emit_run_body(body, clauses, accessors, result_var, indent, out);
            }
            Decision::Fail => {
                let _ = writeln!(
                    out,
                    "{indent}gleam_panic(GLEAM_STRING_LITERAL(\"unreachable case\"));",
                    indent = indent_str(indent),
                );
            }
            Decision::Guard {
                guard,
                if_true,
                if_false,
            } => self.emit_guarded(
                *guard, if_true, if_false, clauses, accessors, result_var, indent, out,
            ),
            Decision::Switch {
                var,
                choices,
                fallback,
                fallback_check,
            } => self.emit_switch(
                var,
                choices,
                fallback,
                fallback_check,
                clauses,
                accessors,
                result_var,
                indent,
                out,
            ),
        }
    }

    fn emit_switch(
        &mut self,
        var: &Variable,
        choices: &[(RuntimeCheck, Decision)],
        fallback: &Decision,
        fallback_check: &FallbackCheck,
        clauses: &[TypedClause],
        accessors: &Accessors,
        result_var: &str,
        indent: usize,
        out: &mut String,
    ) {
        let Some(subject) = accessors.get(&var.id).cloned() else {
            let _ = writeln!(
                out,
                "{indent}gleam_panic(GLEAM_STRING_LITERAL(\"internal: unknown case variable\"));",
                indent = indent_str(indent),
            );
            return;
        };

        let mut first = true;
        for (check, sub_decision) in choices {
            let condition = self.render_runtime_check(check, &subject, &var.type_);
            let prefix = if first { "if" } else { "} else if" };
            first = false;
            let _ = writeln!(
                out,
                "{indent}{prefix} ({condition}) {{",
                indent = indent_str(indent),
            );
            let mut child = accessors.clone();
            self.bind_check_fields(check, &subject, &var.type_, &mut child);
            self.emit_decision(sub_decision, clauses, &child, result_var, indent + 1, out);
        }

        if first {
            let _ = writeln!(out, "{indent}{{", indent = indent_str(indent));
        } else {
            let _ = writeln!(out, "{indent}}} else {{", indent = indent_str(indent));
        }
        // The fallback may itself be a guaranteed-matching variant
        // (e.g. the second branch of a `Result(_, _)` exhaustive match),
        // in which case the type checker recorded its runtime check so
        // we can still bind any fields it exposes.
        let mut fallback_accessors = accessors.clone();
        if let FallbackCheck::RuntimeCheck { check } = fallback_check {
            self.bind_check_fields(check, &subject, &var.type_, &mut fallback_accessors);
        }
        self.emit_decision(
            fallback,
            clauses,
            &fallback_accessors,
            result_var,
            indent + 1,
            out,
        );
        let _ = writeln!(out, "{indent}}}", indent = indent_str(indent));
    }

    fn emit_run_body(
        &mut self,
        body: &Body,
        clauses: &[TypedClause],
        accessors: &Accessors,
        result_var: &str,
        indent: usize,
        out: &mut String,
    ) {
        for (name, value) in &body.bindings {
            let mangled = mangle_ident(name);
            match value {
                BoundValue::Variable(var) => {
                    let Some(accessor) = accessors.get(&var.id) else {
                        let _ = writeln!(
                            out,
                            "{indent}/* TODO(target-c): unbound case variable {id} */",
                            indent = indent_str(indent),
                            id = var.id,
                        );
                        continue;
                    };
                    let type_c = render_type(&var.type_, &self.current_module);
                    let _ = writeln!(
                        out,
                        "{indent}{type_c} {mangled} = {accessor};",
                        indent = indent_str(indent),
                    );
                }
                BoundValue::LiteralInt(value) => {
                    let _ = writeln!(
                        out,
                        "{indent}gleam_int_t {mangled} = (gleam_int_t){value}LL;",
                        indent = indent_str(indent),
                    );
                }
                BoundValue::LiteralFloat(value) => {
                    let _ = writeln!(
                        out,
                        "{indent}gleam_float_t {mangled} = (gleam_float_t){value};",
                        indent = indent_str(indent),
                    );
                }
                BoundValue::LiteralString(value) => {
                    let literal = render_string_literal(value);
                    let _ = writeln!(
                        out,
                        "{indent}gleam_string_t {mangled} = {literal};",
                        indent = indent_str(indent),
                    );
                }
                BoundValue::BitArraySlice {
                    bit_array,
                    read_action,
                } => {
                    let source = accessors
                        .get(&bit_array.id)
                        .cloned()
                        .unwrap_or_else(|| format!("/* unbound var {} */", bit_array.id));
                    match render_bit_array_slice_binding(&source, read_action) {
                        Some((type_c, init)) => {
                            let _ = writeln!(
                                out,
                                "{indent}{type_c} {mangled} = {init};",
                                indent = indent_str(indent),
                            );
                        }
                        None => {
                            let _ = writeln!(
                                out,
                                "{indent}/* TODO(target-c): unsupported bit-array slice */",
                                indent = indent_str(indent),
                            );
                        }
                    }
                }
            }
        }

        let Some(clause) = clauses.get(body.clause_index) else {
            let _ = writeln!(
                out,
                "{indent}gleam_panic(GLEAM_STRING_LITERAL(\"internal: missing clause\"));",
                indent = indent_str(indent),
            );
            return;
        };
        let then_c = self.render_expression(&clause.then);
        let _ = writeln!(
            out,
            "{indent}{result_var} = {then_c};",
            indent = indent_str(indent),
        );
    }

    /// Lower a `Decision::Guard` node. The pattern bindings from
    /// `if_true.bindings` need to be in scope for both the guard
    /// expression and the clause body, so we open a fresh block,
    /// emit the bindings, evaluate the guard, and run either the
    /// body or the falsy decision branch.
    ///
    /// If the guard expression can't be lowered (unsupported variant)
    /// we emit a `gleam_panic` so the surrounding C still compiles
    /// and the failure mode is visible at runtime.
    #[allow(clippy::too_many_arguments)]
    fn emit_guarded(
        &mut self,
        guard: usize,
        if_true: &Body,
        if_false: &Decision,
        clauses: &[TypedClause],
        accessors: &Accessors,
        result_var: &str,
        indent: usize,
        out: &mut String,
    ) {
        let Some(clause) = clauses.get(guard) else {
            let _ = writeln!(
                out,
                "{indent}gleam_panic(GLEAM_STRING_LITERAL(\"internal: missing clause\"));",
                indent = indent_str(indent),
            );
            return;
        };
        let Some(guard_expr) = clause.guard.as_ref() else {
            let _ = writeln!(
                out,
                "{indent}gleam_panic(GLEAM_STRING_LITERAL(\"internal: missing guard\"));",
                indent = indent_str(indent),
            );
            return;
        };

        // Outer block so the pattern bindings used by the guard
        // don't leak into the if_false branch's scope.
        let _ = writeln!(out, "{indent}{{", indent = indent_str(indent));
        self.emit_let_bindings_to(&if_true.bindings, accessors, indent + 1, out);
        let guard_c = self.render_clause_guard(guard_expr);
        let _ = writeln!(
            out,
            "{indent}if ({guard_c}) {{",
            indent = indent_str(indent + 1),
        );
        // Body: run the clause's `then` expression.
        let then_c = self.render_expression(&clause.then);
        let _ = writeln!(
            out,
            "{indent}{result_var} = {then_c};",
            indent = indent_str(indent + 2),
        );
        let _ = writeln!(out, "{indent}}} else {{", indent = indent_str(indent + 1));
        self.emit_decision(if_false, clauses, accessors, result_var, indent + 2, out);
        let _ = writeln!(out, "{indent}}}", indent = indent_str(indent + 1));
        let _ = writeln!(out, "{indent}}}", indent = indent_str(indent));
    }

    /// Emit body bindings as `<type> name = …;` lines at the given
    /// indent level. Mirrors the binding code in `emit_run_body` but
    /// targets the supplied `out` buffer for reuse from guards.
    fn emit_let_bindings_to(
        &self,
        bindings: &[(EcoString, BoundValue)],
        accessors: &Accessors,
        indent: usize,
        out: &mut String,
    ) {
        for (name, value) in bindings {
            let mangled = mangle_ident(name);
            match value {
                BoundValue::Variable(var) => {
                    let Some(accessor) = accessors.get(&var.id) else {
                        let _ = writeln!(
                            out,
                            "{indent}/* TODO(target-c): unbound guard variable {id} */",
                            indent = indent_str(indent),
                            id = var.id,
                        );
                        continue;
                    };
                    let type_c = render_type(&var.type_, &self.current_module);
                    let _ = writeln!(
                        out,
                        "{indent}{type_c} {mangled} = {accessor};",
                        indent = indent_str(indent),
                    );
                }
                BoundValue::LiteralInt(value) => {
                    let _ = writeln!(
                        out,
                        "{indent}gleam_int_t {mangled} = (gleam_int_t){value}LL;",
                        indent = indent_str(indent),
                    );
                }
                BoundValue::LiteralFloat(value) => {
                    let _ = writeln!(
                        out,
                        "{indent}gleam_float_t {mangled} = (gleam_float_t){value};",
                        indent = indent_str(indent),
                    );
                }
                BoundValue::LiteralString(value) => {
                    let literal = render_string_literal(value);
                    let _ = writeln!(
                        out,
                        "{indent}gleam_string_t {mangled} = {literal};",
                        indent = indent_str(indent),
                    );
                }
                BoundValue::BitArraySlice {
                    bit_array,
                    read_action,
                } => {
                    let source = accessors
                        .get(&bit_array.id)
                        .cloned()
                        .unwrap_or_else(|| format!("/* unbound var {} */", bit_array.id));
                    match render_bit_array_slice_binding(&source, read_action) {
                        Some((type_c, init)) => {
                            let _ = writeln!(
                                out,
                                "{indent}{type_c} {mangled} = {init};",
                                indent = indent_str(indent),
                            );
                        }
                        None => {
                            let _ = writeln!(
                                out,
                                "{indent}/* TODO(target-c): unsupported bit-array slice in guard */",
                                indent = indent_str(indent),
                            );
                        }
                    }
                }
            }
        }
    }

    /// Lower a `TypedClauseGuard` expression to a C boolean
    /// expression. Guards are a small typed sublanguage — binary
    /// operators, `!`, variable references, constants, and
    /// tuple / record field accesses. Unsupported variants fall
    /// through to `0` so the surrounding `if` parses but never
    /// matches; that path is unreachable in well-typed Gleam.
    fn render_clause_guard(&mut self, guard: &crate::ast::TypedClauseGuard) -> String {
        use crate::ast::ClauseGuard;
        match guard {
            ClauseGuard::Block { value, .. } => {
                format!("({})", self.render_clause_guard(value))
            }
            ClauseGuard::Not { expression, .. } => {
                format!("(!({}))", self.render_clause_guard(expression))
            }
            ClauseGuard::BinaryOperator {
                operator,
                left,
                right,
                ..
            } => {
                let left_c = self.render_clause_guard(left);
                let right_c = self.render_clause_guard(right);
                render_binop(*operator, &left_c, &right_c, &left.type_())
            }
            ClauseGuard::Var { name, .. } => render_variable_reference(name),
            ClauseGuard::TupleIndex { tuple, index, .. } => {
                let tuple_c = self.render_clause_guard(tuple);
                format!("(({tuple_c})._{index})")
            }
            ClauseGuard::Constant(constant) => {
                render_typed_constant_for_guard(constant, &self.current_module)
            }
            ClauseGuard::FieldAccess {
                container,
                label,
                index,
                ..
            } => self
                .render_guard_field_access(container, label, *index)
                .unwrap_or_else(|| "/* TODO(target-c): guard field-access */ 0".into()),
            ClauseGuard::ModuleSelect { literal, .. } => {
                // The type checker captures the resolved literal value
                // in the AST node; for guards we can inline it
                // directly instead of going through a runtime symbol
                // reference.
                render_typed_constant_for_guard(literal, &self.current_module)
            }
        }
    }

    /// Render a record-field access inside a guard. Guards run only
    /// on a single statically-known variant (an earlier pattern check
    /// has already narrowed it), so we only have to handle the
    /// single-variant / inferred-variant case. Returns `None` when
    /// the container's type isn't a same-module named record we know
    /// how to index into.
    fn render_guard_field_access(
        &mut self,
        container: &crate::ast::TypedClauseGuard,
        label: &EcoString,
        index: Option<u64>,
    ) -> Option<String> {
        let container_type = resolve_type(&container.type_());
        let (module, type_name, inferred_variant, arguments) = match container_type.as_ref() {
            Type::Named {
                module,
                name,
                inferred_variant,
                arguments,
                ..
            } => (module.clone(), name.clone(), *inferred_variant, arguments.clone()),
            _ => return None,
        };
        let mangled = user_type_struct_name(&module, &type_name, &arguments);
        // Clone variants out so we don't hold a borrow of `self`
        // while the multi-variant path needs `fresh_temp` (a `&mut`
        // method). Cross-module records resolve as long as the type
        // is in the seeded registry (same-package).
        let variants = self.custom_types.get(&mangled)?.clone();

        let static_variant = match inferred_variant {
            Some(idx) => Some(usize::from(idx)),
            None if variants.len() == 1 => Some(0),
            None => None,
        };
        if let Some(idx) = static_variant {
            let variant = variants.get(idx)?;
            let variant_field = mangle_ident(&variant.name);
            let (field, field_info) = if !label.is_empty() {
                let info = variant
                    .fields
                    .iter()
                    .find(|f| f.label.as_deref() == Some(label.as_str()));
                (mangle_ident(label), info)
            } else if let Some(index) = index {
                (format!("_{index}"), variant.fields.get(index as usize))
            } else {
                return None;
            };
            let deref = match field_info {
                Some(info) if arg_is_self_recursive(&info.type_, &module, &type_name) => "*",
                _ => "",
            };
            let inner = self.render_clause_guard(container);
            return Some(format!("({deref}({inner}).as_.{variant_field}.{field})"));
        }

        // Multi-variant access. Guards only allow labelled access
        // (the parser rejects `pair.0` on a polymorphic record); fall
        // through if there's no label to dispatch on.
        if label.is_empty() {
            return None;
        }
        let field_name = mangle_ident(label);
        let mut branches: Vec<(String, String)> = Vec::new();
        let temp = self.fresh_temp();
        for variant in &variants {
            let has_label = variant
                .fields
                .iter()
                .any(|f| f.label.as_deref() == Some(label.as_str()));
            if !has_label {
                continue;
            }
            let tag = variant_tag_name(&mangled, &variant.name);
            let variant_field = mangle_ident(&variant.name);
            let field_info = variant
                .fields
                .iter()
                .find(|f| f.label.as_deref() == Some(label.as_str()));
            let deref = match field_info {
                Some(info) if arg_is_self_recursive(&info.type_, &module, &type_name) => "*",
                _ => "",
            };
            branches.push((
                tag,
                format!("{deref}{temp}.as_.{variant_field}.{field_name}"),
            ));
        }
        if branches.is_empty() {
            return None;
        }
        let inner = self.render_clause_guard(container);
        let type_c = render_type(&container_type, &self.current_module);
        let mut iter = branches.into_iter().rev();
        let (_, last_accessor) = iter.next()?;
        let mut expr = last_accessor;
        for (tag, accessor) in iter {
            expr = format!("({temp}.tag == {tag} ? {accessor} : {expr})");
        }
        Some(format!("({{ {type_c} {temp} = {inner}; {expr}; }})"))
    }

    fn render_runtime_check(
        &self,
        check: &RuntimeCheck,
        subject: &str,
        subject_type: &Arc<Type>,
    ) -> String {
        match check {
            RuntimeCheck::Int { int_value } => {
                format!("({subject}) == (gleam_int_t){int_value}LL")
            }
            RuntimeCheck::String { value } => {
                let literal = render_string_literal(value);
                format!("gleam_string_eq({subject}, {literal})")
            }
            RuntimeCheck::Tuple { .. } => "1".into(),
            RuntimeCheck::EmptyList => format!("({subject}) == 0"),
            RuntimeCheck::NonEmptyList { .. } => format!("({subject}) != 0"),
            RuntimeCheck::Variant { match_, .. } => {
                let variant_name = match_.name();
                let resolved = resolve_type(subject_type);
                match resolved.as_ref() {
                    Type::Named { name, module, .. }
                        if is_prelude(module) && name == "Bool" =>
                    {
                        if variant_name == "True" {
                            format!("({subject})")
                        } else {
                            format!("(!({subject}))")
                        }
                    }
                    Type::Named { name, module, .. }
                        if is_prelude(module) && name == "Nil" =>
                    {
                        "1".into()
                    }
                    Type::Named { name, module, arguments, .. } => {
                        let type_name = user_type_struct_name(module, name, arguments);
                        let tag = variant_tag_name(&type_name, &variant_name);
                        format!("({subject}).tag == {tag}")
                    }
                    _ => "/* TODO(target-c): variant on non-named type */ 0".into(),
                }
            }
            RuntimeCheck::Float { float_value } => {
                format!(
                    "({subject}) == (gleam_float_t){value}",
                    value = float_literal_for_c(float_value.value()),
                )
            }
            RuntimeCheck::StringPrefix { prefix, .. } => {
                let prefix_literal = render_string_literal(prefix);
                format!("gleam_string_starts_with({subject}, {prefix_literal})")
            }
            RuntimeCheck::BitArray { test } => render_bit_array_test(test, subject),
        }
    }

    fn bind_check_fields(
        &self,
        check: &RuntimeCheck,
        subject: &str,
        subject_type: &Arc<Type>,
        accessors: &mut Accessors,
    ) {
        match check {
            RuntimeCheck::Tuple { elements, .. } => {
                for (index, element) in elements.iter().enumerate() {
                    let _ = accessors.insert(
                        element.id,
                        format!("({subject})._{index}"),
                    );
                }
            }
            RuntimeCheck::NonEmptyList { first, rest } => {
                let _ = accessors.insert(first.id, format!("({subject})->head"));
                let _ = accessors.insert(rest.id, format!("({subject})->tail"));
            }
            RuntimeCheck::Variant {
                match_,
                fields,
                labels,
                ..
            } => {
                let variant_name = match_.name();
                let resolved = resolve_type(subject_type);
                let (parent_module, parent_name, parent_args) = match resolved.as_ref() {
                    Type::Named { module, name, arguments, .. } if !is_prelude(module) => {
                        (module.clone(), name.clone(), arguments.clone())
                    }
                    Type::Named { .. } => return, // prelude type — handled elsewhere
                    _ => return,
                };
                let variant_field = mangle_ident(&variant_name);
                // Look up the variant in the registry so we can ask
                // whether each bound field holds a self-recursive
                // payload (boxed through a pointer at construction —
                // see `emit_custom_type`). Self-recursive accessors
                // need a leading `*` so downstream readers see the
                // value, not the pointer.
                let mangled = user_type_struct_name(&parent_module, &parent_name, &parent_args);
                let variant_info = self
                    .custom_types
                    .get(&mangled)
                    .and_then(|variants| {
                        variants.iter().find(|v| v.name.as_str() == variant_name.as_str())
                    });
                for (index, field) in fields.iter().enumerate() {
                    let field_name = match labels.get(&index) {
                        Some(label) => mangle_ident(label),
                        None => format!("_{index}"),
                    };
                    let deref = match variant_info.and_then(|v| v.fields.get(index)) {
                        Some(info)
                            if arg_is_self_recursive(&info.type_, &parent_module, &parent_name) =>
                        {
                            "*"
                        }
                        _ => "",
                    };
                    let accessor = if deref.is_empty() {
                        format!("({subject}).as_.{variant_field}.{field_name}")
                    } else {
                        format!("(*({subject}).as_.{variant_field}.{field_name})")
                    };
                    let _ = accessors.insert(field.id, accessor);
                }
            }
            RuntimeCheck::StringPrefix { prefix, rest } => {
                // After a successful prefix check the remainder is
                // a byte-suffix view over the same buffer.
                let len = prefix.len();
                let _ = accessors.insert(
                    rest.id,
                    format!(
                        "((gleam_string_t){{ .len = ({subject}).len - {len}, \
                         .bytes = ({subject}).bytes + {len} }})",
                    ),
                );
            }
            RuntimeCheck::Int { .. }
            | RuntimeCheck::Float { .. }
            | RuntimeCheck::String { .. }
            | RuntimeCheck::EmptyList
            | RuntimeCheck::BitArray { .. } => {}
        }
    }

    /// Lower a `let` or `let assert` statement. Plain variable
    /// bindings (`let x = …`) and the compiler-generated intermediates
    /// stay as the simple `T x = v;` form. Destructuring patterns
    /// (`let #(a, b) = pair`, `let Wibble(x) = w`) reuse the
    /// exhaustiveness `CompiledCase` to compute field accessors, then
    /// emit one `let` per bound name in the current scope. `let
    /// assert` additionally guards the matching branch with a runtime
    /// check, panicking on a mismatch.
    fn emit_assignment(&mut self, assignment: &crate::ast::TypedAssignment) {
        use crate::ast::{AssignmentKind, Pattern};

        // Trivial: `let x = v` — keep the cheap path so it doesn't
        // synthesise a redundant temp.
        if let Pattern::Variable { name, .. } = &assignment.pattern {
            let value = self.render_expression(&assignment.value);
            let type_c = render_type(&assignment.value.type_(), &self.current_module);
            self.write_indent();
            let _ = write!(
                self.out,
                "{type_c} {name} = {value};\n",
                name = mangle_ident(name),
            );
            return;
        }

        // Compute the subject once, then lower the decision tree.
        let value = self.render_expression(&assignment.value);
        let subject_type = assignment.value.type_();
        let subject_type_c = render_type(&subject_type, &self.current_module);
        let subj_temp = self.fresh_temp();
        self.write_indent();
        let _ = write!(self.out, "{subject_type_c} {subj_temp} = {value};\n");

        let compiled = &assignment.compiled_case;
        let mut accessors: Accessors = BTreeMap::new();
        if let Some(var) = compiled.subject_variables.first() {
            let _ = accessors.insert(var.id, subj_temp.clone());
        }

        let is_assert = matches!(assignment.kind, AssignmentKind::Assert { .. });
        self.lower_destructure(
            &compiled.tree,
            accessors,
            is_assert,
            assignment.pattern.location().start,
        );
    }

    /// Walk a `let`'s decision tree, emitting `let`-style bindings at
    /// the current scope level. For plain `let` / `Generated`, the
    /// tree resolves to a single `Run` (since the pattern is required
    /// to be exhaustive); we descend through any wrapping `Switch`
    /// nodes that always-match, applying their `fallback_check` /
    /// first-choice bindings as we go.
    ///
    /// `let assert` may have a real branching tree. Today we lower
    /// only the simple case: a single `Switch` whose first choice is
    /// the matched variant and whose fallback is `Fail`. We emit:
    /// `if (!check) gleam_panic(...); /* bindings */`.
    fn lower_destructure(
        &mut self,
        decision: &Decision,
        accessors: Accessors,
        is_assert: bool,
        _location: u32,
    ) {
        match decision {
            Decision::Run { body } => {
                self.emit_let_bindings(body, &accessors);
            }
            Decision::Switch {
                var,
                choices,
                fallback,
                fallback_check,
            } => {
                let Some(subject) = accessors.get(&var.id).cloned() else {
                    return;
                };

                // Plain `let` with an exhaustive single-pattern: the
                // useful information is in fallback_check, the
                // matching branch is `fallback`, and choices is
                // typically empty (or its sole choice equals the
                // fallback).
                if !is_assert {
                    let mut child = accessors.clone();
                    match fallback_check.as_ref() {
                        FallbackCheck::RuntimeCheck { check } => {
                            self.bind_check_fields(check, &subject, &var.type_, &mut child);
                        }
                        FallbackCheck::CatchAll { .. } | FallbackCheck::InfiniteCatchAll => {}
                    }
                    // If there's a single choice we descend into it
                    // (this happens for nested destructures); else
                    // descend into fallback.
                    if let Some((check, sub)) = choices.first() {
                        let mut c2 = accessors.clone();
                        self.bind_check_fields(check, &subject, &var.type_, &mut c2);
                        self.lower_destructure(sub, c2, is_assert, _location);
                    } else {
                        self.lower_destructure(fallback, child, is_assert, _location);
                    }
                    return;
                }

                // `let assert` path. We support a single explicit
                // choice + `Fail` fallback for v1.
                let (check, sub) = match choices.first() {
                    Some(c) => c,
                    None => {
                        // Degenerates to a plain let.
                        let mut child = accessors.clone();
                        if let FallbackCheck::RuntimeCheck { check } = fallback_check.as_ref() {
                            self.bind_check_fields(check, &subject, &var.type_, &mut child);
                        }
                        self.lower_destructure(fallback, child, is_assert, _location);
                        return;
                    }
                };
                let condition = self.render_runtime_check(check, &subject, &var.type_);
                self.write_indent();
                let _ = write!(
                    self.out,
                    "if (!({condition})) gleam_panic(GLEAM_STRING_LITERAL(\"let assert pattern did not match\"));\n",
                );
                let mut child = accessors.clone();
                self.bind_check_fields(check, &subject, &var.type_, &mut child);
                self.lower_destructure(sub, child, is_assert, _location);
            }
            Decision::Fail => {
                if is_assert {
                    self.write_indent();
                    self.out.push_str(
                        "gleam_panic(GLEAM_STRING_LITERAL(\"let assert pattern did not match\"));\n",
                    );
                }
            }
            Decision::Guard { .. } => {
                self.write_indent();
                self.out.push_str(
                    "/* TODO(target-c): guarded let-assert clauses are not yet lowered */\n",
                );
            }
        }
    }

    /// Emit the body bindings of a `let` destructure as a sequence
    /// of plain C `let`-style statements at the current scope.
    fn emit_let_bindings(&mut self, body: &Body, accessors: &Accessors) {
        for (name, value) in &body.bindings {
            let mangled = mangle_ident(name);
            match value {
                BoundValue::Variable(var) => {
                    let Some(accessor) = accessors.get(&var.id) else {
                        self.write_indent();
                        let _ = write!(
                            self.out,
                            "/* TODO(target-c): unbound let variable {id} */\n",
                            id = var.id,
                        );
                        continue;
                    };
                    let type_c = render_type(&var.type_, &self.current_module);
                    self.write_indent();
                    let _ = write!(self.out, "{type_c} {mangled} = {accessor};\n");
                }
                BoundValue::LiteralInt(value) => {
                    self.write_indent();
                    let _ = write!(
                        self.out,
                        "gleam_int_t {mangled} = (gleam_int_t){value}LL;\n",
                    );
                }
                BoundValue::LiteralFloat(value) => {
                    self.write_indent();
                    let _ = write!(self.out, "gleam_float_t {mangled} = (gleam_float_t){value};\n");
                }
                BoundValue::LiteralString(value) => {
                    let literal = render_string_literal(value);
                    self.write_indent();
                    let _ = write!(self.out, "gleam_string_t {mangled} = {literal};\n");
                }
                BoundValue::BitArraySlice {
                    bit_array,
                    read_action,
                } => {
                    let source = accessors
                        .get(&bit_array.id)
                        .cloned()
                        .unwrap_or_else(|| format!("/* unbound var {} */", bit_array.id));
                    match render_bit_array_slice_binding(&source, read_action) {
                        Some((type_c, init)) => {
                            self.write_indent();
                            let _ = write!(
                                self.out,
                                "{type_c} {mangled} = {init};\n",
                            );
                        }
                        None => {
                            self.write_indent();
                            self.out.push_str(
                                "/* TODO(target-c): unsupported bit-array slice in let */\n",
                            );
                        }
                    }
                }
            }
        }
    }

    /// Lower an `echo <expr>` (optionally with a trailing `as <msg>`).
    /// The lowering binds the value to a temp, prints `"echo: " +
    /// stringified_value + "\n"` to stderr (preceded by the message
    /// when given), and yields the original value so `echo` can sit
    /// in any expression context.
    ///
    /// Stringification: primitive types use the prelude `_to_string`
    /// helpers inline; composite types (tuples, lists, custom types
    /// defined in the current module) get per-type inspectors
    /// registered via [`ensure_inspector`] and emitted as
    /// `static gleam_string_t <module>__inspect_<tag>(…)` functions
    /// alongside closures.
    fn lower_echo(
        &mut self,
        expression: Option<&TypedExpr>,
        message: Option<&TypedExpr>,
        type_: &Arc<Type>,
    ) -> String {
        let Some(expression) = expression else {
            return format!("({}){{0}}", render_type(type_, &self.current_module));
        };
        let value = self.render_expression(expression);
        let value_type = expression.type_();
        let value_type_c = render_type(&value_type, &self.current_module);
        let temp = self.fresh_temp();
        let stringified = self.stringify_value(&value_type, &temp);

        let mut buf = String::new();
        let _ = write!(buf, "({{ {value_type_c} {temp} = {value}; ");
        buf.push_str("gleam_io_print_error(GLEAM_STRING_LITERAL(\"echo: \")); ");
        if let Some(message) = message {
            let message_c = self.render_expression(message);
            let _ = write!(buf, "gleam_io_print_error({message_c}); ");
            buf.push_str("gleam_io_print_error(GLEAM_STRING_LITERAL(\" \")); ");
        }
        let _ = write!(
            buf,
            "gleam_io_print_error({stringified}); gleam_io_print_error(GLEAM_STRING_LITERAL(\"\\n\")); {temp}; }})",
        );
        buf
    }

    /// Build a C expression producing the `gleam_string_t` for the
    /// value at `accessor`, registering inspectors as needed.
    fn stringify_value(&self, type_: &Arc<Type>, accessor: &str) -> String {
        stringify_value_in(
            type_,
            accessor,
            &self.current_module,
            &self.custom_types,
            &self.inspectors,
        )
    }
}

/// Build a C expression that produces a `gleam_string_t` describing
/// the runtime value at `accessor`. Primitives are stringified inline
/// via the prelude helpers; composite types are dispatched to
/// per-type inspector functions, registered on first reference so the
/// module emitter can drain the worklist after function emission.
fn stringify_value_in(
    type_: &Arc<Type>,
    accessor: &str,
    current_module: &str,
    custom_types: &CustomTypeRegistry,
    inspectors: &Rc<RefCell<InspectorCollector>>,
) -> String {
    let resolved = resolve_type(type_);
    match resolved.as_ref() {
        Type::Named { name, module, .. } if is_prelude(module) => match name.as_str() {
            "Int" => format!("gleam_int_to_string({accessor})"),
            "Float" => format!("gleam_float_to_string({accessor})"),
            "Bool" => format!("gleam_bool_to_string({accessor})"),
            "String" => accessor.to_string(),
            "Nil" => format!("((void){accessor}, GLEAM_STRING_LITERAL(\"Nil\"))"),
            "BitArray" => format!("((void){accessor}, GLEAM_STRING_LITERAL(\"<bit_array>\"))"),
            "List" => {
                let element = match resolved.as_ref() {
                    Type::Named { arguments, .. } => arguments.first().cloned(),
                    _ => None,
                };
                match element {
                    Some(element) => {
                        let inspector = ensure_inspector(
                            &resolved,
                            current_module,
                            custom_types,
                            inspectors,
                        );
                        match inspector {
                            Some(name) => {
                                let _ = element;
                                format!("{name}({accessor})")
                            }
                            None => format!(
                                "((void){accessor}, GLEAM_STRING_LITERAL(\"<list>\"))"
                            ),
                        }
                    }
                    None => {
                        format!("((void){accessor}, GLEAM_STRING_LITERAL(\"<list>\"))")
                    }
                }
            }
            _ => format!("((void){accessor}, GLEAM_STRING_LITERAL(\"<{name}>\"))"),
        },
        Type::Tuple { .. } => match ensure_inspector(
            &resolved,
            current_module,
            custom_types,
            inspectors,
        ) {
            Some(name) => format!("{name}({accessor})"),
            None => format!("((void){accessor}, GLEAM_STRING_LITERAL(\"<tuple>\"))"),
        },
        Type::Named { module, .. } if module == current_module => {
            match ensure_inspector(&resolved, current_module, custom_types, inspectors) {
                Some(name) => format!("{name}({accessor})"),
                None => format!(
                    "((void){accessor}, GLEAM_STRING_LITERAL(\"<value>\"))"
                ),
            }
        }
        Type::Fn { .. } => {
            format!("((void){accessor}, GLEAM_STRING_LITERAL(\"<closure>\"))")
        }
        Type::Named { name, .. } => {
            format!("((void){accessor}, GLEAM_STRING_LITERAL(\"<{name}>\"))")
        }
        Type::Var { .. } => {
            format!("((void){accessor}, GLEAM_STRING_LITERAL(\"<value>\"))")
        }
    }
}

/// Decide whether `type_` has an inspector we can generate, and if
/// so register it (returning the inspector's C function name). For
/// types the C backend can't introspect — generics, cross-module
/// named types — returns `None` so the caller falls back to a
/// placeholder string.
fn ensure_inspector(
    type_: &Arc<Type>,
    current_module: &str,
    custom_types: &CustomTypeRegistry,
    inspectors: &Rc<RefCell<InspectorCollector>>,
) -> Option<String> {
    let resolved = resolve_type(type_);
    match resolved.as_ref() {
        Type::Tuple { elements } => {
            // A tuple of any concrete element types is inspectable.
            for element in elements {
                if !is_inspectable(element, current_module, custom_types) {
                    return None;
                }
            }
        }
        Type::Named { name, module, arguments, .. } if is_prelude(module) && name == "List" => {
            let element = arguments.first()?;
            if !is_inspectable(element, current_module, custom_types) {
                return None;
            }
        }
        Type::Named { module, name, arguments, .. } if module == current_module => {
            let mangled = user_type_struct_name(module, name, arguments);
            let variants = custom_types.get(&mangled)?;
            for variant in variants {
                for field in &variant.fields {
                    if !is_inspectable(&field.type_, current_module, custom_types) {
                        return None;
                    }
                }
            }
        }
        _ => return None,
    }

    let name = inspector_function_name(current_module, &resolved)?;
    let mut col = inspectors.borrow_mut();
    if col.seen.insert(name.clone()) {
        let signature = inspector_signature(&name, &resolved, current_module)?;
        let _ = writeln!(col.decls, "static {signature};");
        col.pending.push_back(InspectorSpec {
            name: name.clone(),
            type_: Arc::clone(&resolved),
        });
    }
    Some(name)
}

/// Sanity check: can `type_` be inspected without falling back to a
/// placeholder? Used so a tuple/list/variant of an opaque element
/// still degrades gracefully instead of trying to emit an inspector
/// it can't fill in.
fn is_inspectable(
    type_: &Arc<Type>,
    current_module: &str,
    custom_types: &CustomTypeRegistry,
) -> bool {
    let resolved = resolve_type(type_);
    match resolved.as_ref() {
        Type::Named { name, module, arguments, .. } if is_prelude(module) => match name.as_str() {
            "Int" | "Float" | "Bool" | "String" | "Nil" | "BitArray" => true,
            "List" => arguments
                .first()
                .is_some_and(|t| is_inspectable(t, current_module, custom_types)),
            _ => false,
        },
        Type::Tuple { elements } => elements
            .iter()
            .all(|t| is_inspectable(t, current_module, custom_types)),
        Type::Named { module, name, arguments, .. } if module == current_module => {
            let mangled = user_type_struct_name(module, name, arguments);
            custom_types.contains_key(&mangled)
        }
        _ => false,
    }
}

fn inspector_function_name(current_module: &str, type_: &Arc<Type>) -> Option<String> {
    let prefix = mangle_module_name(current_module);
    let tag = short_type_tag(type_);
    Some(format!("{prefix}__inspect_{tag}"))
}

/// Inspector C declaration: `static gleam_string_t name(<type> v)`.
/// Lists are passed by pointer (matching the runtime representation),
/// tuples and named types by value.
fn inspector_signature(
    name: &str,
    type_: &Arc<Type>,
    current_module: &str,
) -> Option<String> {
    let resolved = resolve_type(type_);
    let param = match resolved.as_ref() {
        Type::Named {
            name: tname,
            module,
            arguments,
            ..
        } if is_prelude(module) && tname == "List" => {
            let element = arguments.first()?;
            let list_name = list_struct_name(element);
            format!("{list_name} *v")
        }
        Type::Tuple { .. } | Type::Named { .. } => {
            let type_c = render_type(&resolved, current_module);
            format!("{type_c} v")
        }
        _ => return None,
    };
    Some(format!("gleam_string_t {name}({param})"))
}

fn subject_var_name(id: usize) -> String {
    format!("_g_subj{id}")
}

fn indent_str(level: usize) -> String {
    "    ".repeat(level)
}

// ---------------------------------------------------------------------------
// Closures
// ---------------------------------------------------------------------------

/// Per-module queue of closures that still need their env struct +
/// thunk emitted. Shared between the module emitter and every body
/// emitter via `Rc<RefCell<…>>`.
#[derive(Default)]
struct ClosureCollector {
    next_id: u32,
    /// Closures whose thunk body still needs to be rendered. The env
    /// struct and thunk forward declaration are emitted eagerly into
    /// `decls` at the construction site; only the body is deferred.
    pending: Vec<ClosureSpec>,
    /// Eager forward declarations: `struct ..._env { ... };` plus a
    /// `static R ..._thunk(void *env, ...);` line for each closure.
    /// Emitted at the top of the `.c` file so subsequent function
    /// bodies can take the thunk's address.
    decls: String,
}

/// Everything needed to emit a closure's env struct, thunk, and
/// construction expression.
#[derive(Debug, Clone)]
struct ClosureSpec {
    id: u32,
    captures: Vec<(EcoString, Arc<Type>)>,
    arguments: Vec<TypedArg>,
    return_type: Arc<Type>,
    body: Vec<TypedStatement>,
}

fn closure_env_struct_name(module_prefix: &str, id: u32) -> String {
    format!("{module_prefix}__closure{id}_env")
}

fn closure_thunk_name(module_prefix: &str, id: u32) -> String {
    format!("{module_prefix}__closure{id}_thunk")
}

// ---------------------------------------------------------------------------
// Echo inspectors
// ---------------------------------------------------------------------------

/// Per-module collector of `gleam_string_t inspect_<tag>(…)` functions.
/// Used by `echo` to stringify composite values at runtime. The
/// worklist drains in [`ModuleEmitter::emit_pending_inspectors`].
#[derive(Default)]
struct InspectorCollector {
    /// Inspector names already issued, so we never emit duplicates
    /// when several `echo` sites mention the same type.
    seen: std::collections::BTreeSet<String>,
    /// Forward declarations for every registered inspector, woven
    /// into the `.c` ahead of the function bodies.
    decls: String,
    /// Inspectors whose body still needs to be emitted. Each body
    /// may register further inspectors (e.g. tuple → list → element).
    pending: std::collections::VecDeque<InspectorSpec>,
}

#[derive(Debug, Clone)]
struct InspectorSpec {
    name: String,
    type_: Arc<Type>,
}

/// Per-module collector of `static R <name>(void *env, A...)` shims
/// used when a module function is referenced as a value. Each shim
/// forwards (ignoring the env pointer) to the real function.
#[derive(Default)]
struct ModuleFnShimCollector {
    /// Names already emitted to forward declarations.
    seen: std::collections::BTreeSet<String>,
    /// Forward declarations, emitted ahead of any function bodies
    /// that take the shim's address.
    decls: String,
    /// Specs whose body still needs to be rendered.
    pending: std::collections::VecDeque<ModuleFnShimSpec>,
}

#[derive(Debug, Clone)]
struct ModuleFnShimSpec {
    name: String,
    callee: String,
    return_type: Arc<Type>,
    arg_types: Vec<Arc<Type>>,
}

/// Walk a statement and collect any local-variable references that
/// aren't bound in `bound`. New bindings introduced by the statement
/// (e.g. `let`) extend `bound` for everything that follows.
fn collect_free_in_statement(
    statement: &TypedStatement,
    bound: &mut HashSet<EcoString>,
    out: &mut BTreeMap<EcoString, Arc<Type>>,
) {
    match statement {
        Statement::Expression(expr) => collect_free_in_expr(expr, bound, out),
        Statement::Assignment(assignment) => {
            collect_free_in_expr(&assignment.value, bound, out);
            for var in assignment.pattern.bound_variables() {
                let _ = bound.insert(var.name());
            }
        }
        Statement::Use(use_) => collect_free_in_expr(&use_.call, bound, out),
        Statement::Assert(assertion) => {
            collect_free_in_expr(&assertion.value, bound, out);
            if let Some(message) = &assertion.message {
                collect_free_in_expr(message, bound, out);
            }
        }
    }
}

fn collect_free_in_expr(
    expr: &TypedExpr,
    bound: &mut HashSet<EcoString>,
    out: &mut BTreeMap<EcoString, Arc<Type>>,
) {
    match expr {
        TypedExpr::Var {
            name, constructor, ..
        } => {
            if matches!(
                constructor.variant,
                ValueConstructorVariant::LocalVariable { .. }
            ) && !bound.contains(name)
            {
                let _ = out
                    .entry(name.clone())
                    .or_insert_with(|| Arc::clone(&constructor.type_));
            }
        }
        TypedExpr::Fn {
            arguments, body, ..
        } => {
            // A nested closure has its own scope. We snapshot the
            // outer bindings, walk the inner body, then restore so
            // the inner args and lets don't leak.
            let snapshot = bound.clone();
            for argument in arguments {
                if let Some(name) = argument.get_variable_name() {
                    let _ = bound.insert(name.clone());
                }
            }
            for statement in body {
                collect_free_in_statement(statement, bound, out);
            }
            *bound = snapshot;
        }
        TypedExpr::Block { statements, .. } => {
            let snapshot = bound.clone();
            for statement in statements {
                collect_free_in_statement(statement, bound, out);
            }
            *bound = snapshot;
        }
        TypedExpr::Case {
            subjects, clauses, ..
        } => {
            for subject in subjects {
                collect_free_in_expr(subject, bound, out);
            }
            for clause in clauses {
                let snapshot = bound.clone();
                for pattern in &clause.pattern {
                    for var in pattern.bound_variables() {
                        let _ = bound.insert(var.name());
                    }
                }
                collect_free_in_expr(&clause.then, bound, out);
                *bound = snapshot;
            }
        }
        TypedExpr::Call {
            fun, arguments, ..
        } => {
            collect_free_in_expr(fun, bound, out);
            for argument in arguments {
                collect_free_in_expr(&argument.value, bound, out);
            }
        }
        TypedExpr::Pipeline {
            first_value,
            assignments,
            finally,
            ..
        } => {
            collect_free_in_expr(&first_value.value, bound, out);
            for (assignment, _) in assignments {
                collect_free_in_expr(&assignment.value, bound, out);
            }
            collect_free_in_expr(finally, bound, out);
        }
        TypedExpr::BinOp { left, right, .. } => {
            collect_free_in_expr(left, bound, out);
            collect_free_in_expr(right, bound, out);
        }
        TypedExpr::NegateBool { value, .. } | TypedExpr::NegateInt { value, .. } => {
            collect_free_in_expr(value, bound, out);
        }
        TypedExpr::List { elements, tail, .. } => {
            for element in elements {
                collect_free_in_expr(element, bound, out);
            }
            if let Some(tail) = tail {
                collect_free_in_expr(tail, bound, out);
            }
        }
        TypedExpr::Tuple { elements, .. } => {
            for element in elements {
                collect_free_in_expr(element, bound, out);
            }
        }
        TypedExpr::TupleIndex { tuple, .. } => {
            collect_free_in_expr(tuple, bound, out);
        }
        TypedExpr::RecordAccess { record, .. } => {
            collect_free_in_expr(record, bound, out);
        }
        TypedExpr::PositionalAccess { record, .. } => {
            collect_free_in_expr(record, bound, out);
        }
        TypedExpr::RecordUpdate {
            record_assignment,
            constructor,
            arguments,
            ..
        } => {
            if let Some(assignment) = record_assignment {
                collect_free_in_expr(&assignment.value, bound, out);
            }
            collect_free_in_expr(constructor, bound, out);
            for argument in arguments {
                collect_free_in_expr(&argument.value, bound, out);
            }
        }
        TypedExpr::BitArray { segments, .. } => {
            for segment in segments {
                collect_free_in_expr(&segment.value, bound, out);
            }
        }
        TypedExpr::Echo { expression, .. } => {
            if let Some(expression) = expression {
                collect_free_in_expr(expression, bound, out);
            }
        }
        TypedExpr::Int { .. }
        | TypedExpr::Float { .. }
        | TypedExpr::String { .. }
        | TypedExpr::ModuleSelect { .. }
        | TypedExpr::Todo { .. }
        | TypedExpr::Panic { .. }
        | TypedExpr::Invalid { .. } => {}
    }
}

// ---------------------------------------------------------------------------
// Type rendering
// ---------------------------------------------------------------------------

fn render_type(t: &Arc<Type>, current_module: &str) -> String {
    match resolve_type(t).as_ref() {
        Type::Named {
            name,
            module,
            arguments,
            ..
        } if is_prelude(module) => match name.as_str() {
            "Int" => "gleam_int_t".into(),
            "Float" => "gleam_float_t".into(),
            "String" => "gleam_string_t".into(),
            "Bool" => "gleam_bool_t".into(),
            "Nil" => "gleam_nil_t".into(),
            "BitArray" => "gleam_bitarray_t".into(),
            "UtfCodepoint" => "gleam_utf_codepoint_t".into(),
            "List" => match arguments.first() {
                Some(element) => format!("{}*", list_struct_name(element)),
                None => "gleam_value_t".into(),
            },
            // `Result(T, E)` follows the same per-instantiation
            // emission path as user types: each `(T, E)` pair gets its
            // own typedef + `Ok` / `Error` constructors + `_eq`,
            // emitted by `emit_generic_instantiations` after the
            // aggregate prepass discovers the instantiation. The
            // generic template is seeded by
            // [`register_prelude_generic_types`].
            "Result" if arguments.len() == 2 => {
                user_type_struct_name(module, name, arguments)
            }
            // TODO(target-c): emit a monomorphised struct type name for
            // user-defined and parametrically-polymorphic types.
            _ => "gleam_value_t".into(),
        },
        // Custom types defined in the current module map to the
        // typedef we emit alongside their definition. Cross-module
        // user types resolve to the typedef defined in the imported
        // module's `.h` — `ModuleEmitter::finish` adds the
        // matching `#include` for every cross-module type it sees.
        Type::Named { name, module, arguments, .. } => {
            // Opaque types declared with `@external(c, "header.h",
            // "c_typedef")` take over the rendering — see §5.4.
            if let Some(typedef) = lookup_external_c_type(module, name) {
                return typedef;
            }
            // Parametric user types get a per-instantiation suffix
            // so distinct instantiations (e.g. `Box(Int)` vs
            // `Box(String)`) resolve to different C struct typedefs.
            user_type_struct_name(module, name, arguments)
        }
        Type::Tuple { elements } => tuple_struct_name(elements),
        Type::Fn { .. } => "gleam_closure_t".into(),
        _ => "gleam_value_t".into(),
    }
}

/// Stable, C-safe struct name for a list with the given element type.
fn list_struct_name(element: &Arc<Type>) -> String {
    format!("gleam_list_{}", short_type_tag(element))
}

/// Per-instantiation suffix for a parametric user type. Returns the
/// empty string for monomorphic types (zero type args), so call sites
/// can blindly thread the args without checking. Each arg is keyed
/// by [`short_type_tag`] — the same scheme already used for tuple
/// struct names — so `Box(Int)` and `Box(String)` produce distinct
/// instantiation suffixes.
/// Mangled C symbol for one instantiation of a generic function.
/// Mirrors the constructor naming scheme: `<module>__<name>__<args>`.
fn generic_fn_mangled_name(module: &str, name: &str, args: &[Arc<Type>]) -> String {
    format!(
        "{}__{}{}",
        mangle_module_name(module),
        mangle_ident_unsuffixed(name),
        instantiation_arg_suffix(args),
    )
}

/// Per-instantiation suffix to apply to a constructor's mangled name
/// when the constructor belongs to a parametric user type. Looks at
/// the constructor's *type*: a `Fn(args) -> ReturnedType` reveals the
/// instantiation through its return type, and a nullary constructor
/// is itself the value so its type is the named instantiation
/// directly. For monomorphic types the result is empty so call sites
/// stay backwards-compatible.
fn constructor_args_suffix(constructor_type: &Arc<Type>) -> String {
    let resolved = resolve_type(constructor_type);
    let args_source = match resolved.as_ref() {
        Type::Fn { return_, .. } => return_.clone(),
        _ => Arc::clone(&resolved),
    };
    match resolve_type(&args_source).as_ref() {
        // User types: always per-instantiation suffix when there are
        // type args. Monomorphic types get the empty suffix and call
        // sites resolve to the unsuffixed mangled name.
        Type::Named { arguments, module, .. } if !is_prelude(module) => {
            instantiation_arg_suffix(arguments)
        }
        // Prelude `Result(T, E)` constructors (`Ok`, `Error`) are
        // emitted per-instantiation, mirroring user types. Other
        // prelude constructors (`True`, `False`, `Nil`) are monomorphic
        // singletons and stay unsuffixed.
        Type::Named { arguments, module, name, .. }
            if is_prelude(module) && name == "Result" =>
        {
            instantiation_arg_suffix(arguments)
        }
        _ => String::new(),
    }
}

fn instantiation_arg_suffix(args: &[Arc<Type>]) -> String {
    if args.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = args.iter().map(short_type_tag).collect();
    format!("__{}", parts.join("_"))
}

/// Stable C symbol for a user-defined custom type. The type's struct,
/// tag enum, and constructor functions are all rooted on this name.
/// For parametric types, the type arguments are appended via
/// [`instantiation_arg_suffix`] so each instantiation gets its own
/// distinct symbols.
fn user_type_struct_name(module: &str, name: &str, args: &[Arc<Type>]) -> String {
    let suffix = instantiation_arg_suffix(args);
    format!(
        "{}__{}{}_t",
        mangle_module_name(module),
        mangle_ident_unsuffixed(name),
        suffix,
    )
}

/// Tag-enum identifier for a single constructor of a custom type.
fn variant_tag_name(type_name: &str, variant: &str) -> String {
    // The result is glued onto a non-empty alphanumeric prefix
    // (`<type_name>__`), so the lexer reads the whole thing as one
    // identifier — no need to dodge C keywords.
    format!("{type_name}__{}", mangle_ident_unsuffixed(variant))
}

/// Field name to use inside a variant payload struct: the labelled
/// name when the constructor argument has a label, and a positional
/// `_<index>` fallback otherwise.
fn variant_field_name(
    argument: &crate::ast::TypedRecordConstructorArg,
    index: usize,
) -> String {
    match &argument.label {
        Some((_, label)) => mangle_ident(label),
        None => format!("_{index}"),
    }
}

/// Stable, C-safe struct name for a tuple type. Derived purely from the
/// element types so two references to `#(Int, String)` agree on a name
/// without the codegen needing a shared registry for lookup.
fn tuple_struct_name(elements: &[Arc<Type>]) -> String {
    if elements.is_empty() {
        return "gleam_tuple0".into();
    }
    let parts: Vec<String> = elements.iter().map(short_type_tag).collect();
    format!("gleam_tuple{}_{}", elements.len(), parts.join("_"))
}

/// Short, structural tag for a type, used as a piece of a tuple struct
/// name. Not a full mangling — collisions on user-defined types are
/// possible (custom types all flatten to "value" today). Once
/// monomorphised user-type names exist, this should switch to them.
fn short_type_tag(t: &Arc<Type>) -> String {
    match resolve_type(t).as_ref() {
        Type::Named {
            name,
            module,
            arguments,
            ..
        } if is_prelude(module) => match name.as_str() {
            "Int" => "int".into(),
            "Float" => "float".into(),
            "String" => "string".into(),
            "Bool" => "bool".into(),
            "Nil" => "nil".into(),
            "BitArray" => "bitarray".into(),
            "List" => match arguments.first() {
                Some(element) => list_struct_name(element),
                None => "value".into(),
            },
            other => format!("v_{}", mangle_ident_unsuffixed(other)),
        },
        Type::Named { name, module, .. } => {
            // Opaque types with an `@external(c, …)` C typedef tag
            // by the typedef name so stable-ABI mangling (Result /
            // tuple extern glue) lines up with the typedef the
            // stdlib `.h` declares. Without this, the codegen
            // would say `gleam_extern_result__v_my__mod__Dynamic__nil_t`
            // while the stdlib expects `gleam_extern_result__gleam_dynamic_t__nil_t`.
            if let Some(typedef) = lookup_external_c_type(module, name) {
                return mangle_ident_unsuffixed(&typedef);
            }
            format!(
                "v_{}__{}",
                mangle_module_name(module),
                mangle_ident_unsuffixed(name)
            )
        }
        Type::Tuple { elements } => tuple_struct_name(elements),
        Type::Fn { .. } => "closure".into(),
        _ => "value".into(),
    }
}

/// Mutable view over the per-module aggregate-type registries. Threaded
/// through the collection walkers so we can register tuples and lists
/// in a single pass.
struct AggregateRegistry<'a> {
    tuples: &'a mut BTreeMap<String, Vec<Arc<Type>>>,
    lists: &'a mut BTreeMap<String, Arc<Type>>,
    /// Per-instantiation specialisations of parametric user types.
    /// Discovery is keyed by the per-instantiation mangled name so
    /// re-visits dedupe automatically.
    generic_instantiations:
        &'a mut BTreeMap<String, (EcoString, EcoString, Vec<Arc<Type>>)>,
    /// The set of `(module, name)` pairs for parametric user types
    /// registered in the current compilation unit; used by the
    /// discovery walker to filter for *user* generics vs. prelude
    /// or external generics.
    generic_known: &'a std::collections::BTreeSet<(EcoString, EcoString)>,
    /// Names of other Gleam modules whose typedefs appear in this
    /// module's signatures or bodies (e.g. `cat/breed`). Each one
    /// becomes a `#include "<safe>.h"` directive.
    cross_module_imports: &'a mut std::collections::BTreeSet<EcoString>,
    current_module: &'a str,
}

/// Walk a type tree, registering every tuple and list type encountered
/// (including nested ones inside other aggregates and through function
/// arguments / returns) into the supplied registry.
fn collect_aggregates_from_type(t: &Arc<Type>, out: &mut AggregateRegistry<'_>) {
    let resolved = resolve_type(t);
    match resolved.as_ref() {
        Type::Tuple { elements } => {
            for element in elements {
                collect_aggregates_from_type(element, out);
            }
            let name = tuple_struct_name(elements);
            let _ = out.tuples.entry(name).or_insert_with(|| elements.clone());
        }
        Type::Named {
            name,
            module,
            arguments,
            ..
        } if is_prelude(module) && name == "List" => {
            if let Some(element) = arguments.first() {
                collect_aggregates_from_type(element, out);
                let list_name = list_struct_name(element);
                let _ = out
                    .lists
                    .entry(list_name)
                    .or_insert_with(|| Arc::clone(element));
            }
        }
        Type::Named {
            module, name, arguments, ..
        } => {
            if !is_prelude(module) && module.as_str() != out.current_module {
                let _ = out.cross_module_imports.insert(module.clone());
            }
            for argument in arguments {
                collect_aggregates_from_type(argument, out);
            }
            // Record a parametric instantiation if (a) the type
            // has any type arguments and (b) we know about its
            // generic template. Prelude-defined generics fall
            // through (they live in `prelude.h` / get specialised
            // by the runtime, e.g. `List`).
            if !arguments.is_empty()
                && out
                    .generic_known
                    .contains(&(module.clone(), name.clone()))
            {
                let mangled = user_type_struct_name(module, name, arguments);
                let _ = out.generic_instantiations.entry(mangled).or_insert_with(|| {
                    (module.clone(), name.clone(), arguments.clone())
                });
            }
        }
        Type::Fn { arguments, return_ } => {
            for argument in arguments {
                collect_aggregates_from_type(argument, out);
            }
            collect_aggregates_from_type(return_, out);
        }
        Type::Var { .. } => {}
    }
}

fn collect_aggregates_from_statement(
    statement: &TypedStatement,
    out: &mut AggregateRegistry<'_>,
) {
    match statement {
        Statement::Expression(expr) => collect_aggregates_from_expr(expr, out),
        Statement::Assignment(assignment) => {
            collect_aggregates_from_type(&assignment.value.type_(), out);
            collect_aggregates_from_expr(&assignment.value, out);
        }
        Statement::Use(use_) => collect_aggregates_from_expr(&use_.call, out),
        Statement::Assert(assertion) => {
            collect_aggregates_from_expr(&assertion.value, out);
            if let Some(message) = &assertion.message {
                collect_aggregates_from_expr(message, out);
            }
        }
    }
}

fn collect_aggregates_from_expr(expr: &TypedExpr, out: &mut AggregateRegistry<'_>) {
    collect_aggregates_from_type(&expr.type_(), out);
    match expr {
        TypedExpr::Int { .. }
        | TypedExpr::Float { .. }
        | TypedExpr::String { .. }
        | TypedExpr::Var { .. }
        | TypedExpr::ModuleSelect { .. }
        | TypedExpr::Todo { .. }
        | TypedExpr::Panic { .. }
        | TypedExpr::Invalid { .. } => {}
        TypedExpr::NegateBool { value, .. } | TypedExpr::NegateInt { value, .. } => {
            collect_aggregates_from_expr(value, out);
        }
        TypedExpr::BinOp { left, right, .. } => {
            collect_aggregates_from_expr(left, out);
            collect_aggregates_from_expr(right, out);
        }
        TypedExpr::Block { statements, .. } => {
            for statement in statements {
                collect_aggregates_from_statement(statement, out);
            }
        }
        TypedExpr::Pipeline {
            first_value,
            assignments,
            finally,
            ..
        } => {
            collect_aggregates_from_expr(&first_value.value, out);
            for (assignment, _) in assignments {
                collect_aggregates_from_expr(&assignment.value, out);
            }
            collect_aggregates_from_expr(finally, out);
        }
        TypedExpr::Call { fun, arguments, .. } => {
            collect_aggregates_from_expr(fun, out);
            for argument in arguments {
                collect_aggregates_from_expr(&argument.value, out);
            }
        }
        TypedExpr::Fn { body, .. } => {
            for statement in body {
                collect_aggregates_from_statement(statement, out);
            }
        }
        TypedExpr::List { elements, tail, .. } => {
            for element in elements {
                collect_aggregates_from_expr(element, out);
            }
            if let Some(tail) = tail {
                collect_aggregates_from_expr(tail, out);
            }
        }
        TypedExpr::Tuple { elements, .. } => {
            for element in elements {
                collect_aggregates_from_expr(element, out);
            }
        }
        TypedExpr::TupleIndex { tuple, .. } => {
            collect_aggregates_from_expr(tuple, out);
        }
        TypedExpr::Case {
            subjects, clauses, ..
        } => {
            for subject in subjects {
                collect_aggregates_from_expr(subject, out);
            }
            for clause in clauses {
                collect_aggregates_from_expr(&clause.then, out);
            }
        }
        TypedExpr::RecordAccess { record, .. } => {
            collect_aggregates_from_expr(record, out);
        }
        TypedExpr::PositionalAccess { record, .. } => {
            collect_aggregates_from_expr(record, out);
        }
        TypedExpr::RecordUpdate {
            record_assignment,
            constructor,
            arguments,
            ..
        } => {
            if let Some(assignment) = record_assignment {
                collect_aggregates_from_expr(&assignment.value, out);
            }
            collect_aggregates_from_expr(constructor, out);
            for argument in arguments {
                collect_aggregates_from_expr(&argument.value, out);
            }
        }
        TypedExpr::BitArray { segments, .. } => {
            for segment in segments {
                collect_aggregates_from_expr(&segment.value, out);
            }
        }
        TypedExpr::Echo { expression, .. } => {
            if let Some(expression) = expression {
                collect_aggregates_from_expr(expression, out);
            }
        }
    }
}

/// Maximum tuple-nesting depth for a list of element types. A
/// non-tuple element contributes depth 0; a tuple element's depth is
/// `1 + max_depth(its elements)`.
fn tuple_max_depth(elements: &[Arc<Type>]) -> usize {
    let mut deepest = 0usize;
    for element in elements {
        let resolved = resolve_type(element);
        if let Type::Tuple { elements: inner } = resolved.as_ref() {
            let candidate = 1 + tuple_max_depth(inner);
            if candidate > deepest {
                deepest = candidate;
            }
        }
    }
    deepest
}

/// Render typedef declarations for every tuple and list type collected
/// during the pre-pass. Emitted at the top of the `.h` so any function
/// signature can refer to them by their typedef name.
///
/// Emission strategy (order matters for C):
///
/// 1. **List forward typedefs.** Tuple struct fields that hold a list
///    do so by pointer (`gleam_list_X *`), so they only need the list
///    typedef name in scope — a forward declaration is enough.
/// 2. **Tuple bodies**, sorted by tuple-nesting depth so an outer tuple
///    that contains another tuple by value sees the inner one fully
///    defined first.
/// 3. **List bodies.** A list cell may hold a tuple `head` by value, so
///    list bodies come *after* tuple bodies. Lists only refer to other
///    lists by pointer, so no inter-list ordering is required.
/// 4. **`_cons` helpers** as `static inline` functions, one per list
///    element type, so call sites can build cons cells without the
///    codegen having to inline the GC allocation each time.
struct AggregateTypedefs {
    types: String,
    eq_decls: String,
    eq_defs: String,
}

fn render_aggregate_typedefs(
    tuples: &BTreeMap<String, Vec<Arc<Type>>>,
    lists: &BTreeMap<String, Arc<Type>>,
    current_module: &str,
) -> AggregateTypedefs {
    if tuples.is_empty() && lists.is_empty() {
        return AggregateTypedefs {
            types: String::new(),
            eq_decls: String::new(),
            eq_defs: String::new(),
        };
    }
    let mut types = String::new();
    let mut eq_decls = String::new();
    let mut eq_defs = String::new();
    let out = &mut types;

    if !lists.is_empty() {
        out.push_str("/* List type forward declarations. */\n");
        for name in lists.keys() {
            let _ = writeln!(out, "typedef struct {name} {name};", name = name);
        }
        out.push('\n');
    }

    if !tuples.is_empty() {
        let mut ordered: Vec<(&String, &Vec<Arc<Type>>)> = tuples.iter().collect();
        ordered.sort_by(|(name_a, elements_a), (name_b, elements_b)| {
            let depth_a = tuple_max_depth(elements_a);
            let depth_b = tuple_max_depth(elements_b);
            depth_a.cmp(&depth_b).then_with(|| name_a.cmp(name_b))
        });
        out.push_str("/* Tuple type definitions. */\n");
        for (name, elements) in &ordered {
            if elements.is_empty() {
                // C forbids empty structs; carry a single dummy field
                // so zero-arity tuples (`#()`) still have a well-
                // defined type.
                let _ = writeln!(
                    out,
                    "typedef struct {name} {{ char _gleam_unit; }} {name};",
                    name = name,
                );
                continue;
            }
            let _ = writeln!(out, "typedef struct {name} {{", name = name);
            for (index, element) in elements.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "    {type_c} _{index};",
                    type_c = render_type(element, current_module),
                    index = index,
                );
            }
            let _ = writeln!(out, "}} {name};", name = name);
        }
        out.push('\n');

        for (name, elements) in &ordered {
            // Empty tuples carry no data; equality is handled inline by
            // `render_value_eq` (see Type::Tuple branch), so we skip the
            // helper here to avoid an unused-function warning.
            if elements.is_empty() {
                continue;
            }
            let _ = writeln!(
                eq_decls,
                "static inline bool {name}_eq({name} a, {name} b);",
            );
            let _ = writeln!(
                eq_defs,
                "static inline bool {name}_eq({name} a, {name} b) {{",
            );
            let parts: Vec<String> = elements
                .iter()
                .enumerate()
                .map(|(index, element)| {
                    render_value_eq(
                        element,
                        &format!("a._{index}"),
                        &format!("b._{index}"),
                    )
                })
                .collect();
            let _ = writeln!(eq_defs, "    return {};", parts.join(" && "));
            let _ = writeln!(eq_defs, "}}");
        }
    }

    if !lists.is_empty() {
        out.push_str("/* List type definitions. */\n");
        for (name, element) in lists {
            let element_c = render_type(element, current_module);
            let _ = writeln!(out, "struct {name} {{", name = name);
            let _ = writeln!(out, "    {element_c} head;", element_c = element_c);
            let _ = writeln!(out, "    struct {name} *tail;", name = name);
            let _ = writeln!(out, "}};");
        }
        out.push('\n');

        out.push_str("/* List cons helpers. */\n");
        for (name, element) in lists {
            let element_c = render_type(element, current_module);
            let _ = writeln!(
                out,
                "static inline {name} *{name}_cons({element_c} head, {name} *tail) {{",
                name = name,
                element_c = element_c,
            );
            let _ = writeln!(
                out,
                "    {name} *cell = ({name} *)gleam_alloc(sizeof({name}));",
                name = name,
            );
            let _ = writeln!(out, "    cell->head = head;");
            let _ = writeln!(out, "    cell->tail = tail;");
            let _ = writeln!(out, "    return cell;");
            let _ = writeln!(out, "}}");
        }
        out.push('\n');

        for (name, _element) in lists {
            let _ = writeln!(
                eq_decls,
                "static inline bool {name}_eq(const {name} *a, const {name} *b);",
            );
        }
        for (name, element) in lists {
            let head_eq = render_value_eq(element, "a->head", "b->head");
            let _ = writeln!(
                eq_defs,
                "static inline bool {name}_eq(const {name} *a, const {name} *b) {{",
            );
            let _ = writeln!(eq_defs, "    while (1) {{");
            let _ = writeln!(eq_defs, "        if (a == b) return true;");
            let _ = writeln!(eq_defs, "        if (a == 0 || b == 0) return false;");
            let _ = writeln!(eq_defs, "        if (!({head_eq})) return false;");
            let _ = writeln!(eq_defs, "        a = a->tail;");
            let _ = writeln!(eq_defs, "        b = b->tail;");
            let _ = writeln!(eq_defs, "    }}");
            let _ = writeln!(eq_defs, "}}");
        }
    }

    AggregateTypedefs {
        types,
        eq_decls,
        eq_defs,
    }
}

fn is_prelude(module: &str) -> bool {
    module == "gleam"
}

thread_local! {
    /// Per-codegen-invocation registry mapping `(module, type_name)` →
    /// `(header_path, c_typedef_name)` for types declared with
    /// `@external(c, "header.h", "c_typedef")`. Set once at the top of
    /// [`module_with_full_context`] and cleared at the end so a panic
    /// during one module doesn't leak state into a subsequent build.
    ///
    /// A thread-local registry beats threading a new parameter through
    /// the ~60 call sites of [`render_type`]; per the compile-isolation
    /// model the compiler runs each module's codegen sequentially on
    /// the calling thread, so cross-test interference can't happen.
    static EXTERNAL_C_TYPE_REGISTRY: std::cell::RefCell<
        std::collections::BTreeMap<(EcoString, EcoString), (EcoString, EcoString)>,
    > = std::cell::RefCell::new(std::collections::BTreeMap::new());
}

/// RAII guard that installs `@external(c, ...)`-typed declarations
/// from all in-scope types into [`EXTERNAL_C_TYPE_REGISTRY`] for the
/// lifetime of a [`module_with_full_context`] call.
struct ExternalCTypeGuard;

impl ExternalCTypeGuard {
    fn install(
        module: &TypedModule,
        siblings: &[&TypedModule],
        cross_package: &[&TypedModule],
        foreign_interfaces: &im::HashMap<EcoString, crate::type_::ModuleInterface>,
        emitter: &mut ModuleEmitter,
    ) -> Self {
        EXTERNAL_C_TYPE_REGISTRY.with(|cell| {
            let mut map = cell.borrow_mut();
            map.clear();
            let mut register = |m: &EcoString, types: &[TypedCustomType]| {
                for ct in types {
                    if let Some((header, typedef, _)) = &ct.external_c {
                        let _ = map.insert(
                            (m.clone(), ct.name.clone()),
                            (header.clone(), typedef.clone()),
                        );
                        // Side effect: register the header for inclusion
                        // in this module's `.c`. The body wrapper for
                        // an extern returning an opaque type also drops
                        // an `#include` via the existing mechanism, but
                        // a bare type reference (e.g. a function arg)
                        // wouldn't trigger that, so we register here
                        // upfront.
                        let _ = emitter.external_c_includes.insert(header.clone());
                    }
                }
            };
            register(&module.name, &module.definitions.custom_types);
            for sibling in siblings {
                register(&sibling.name, &sibling.definitions.custom_types);
            }
            for cross in cross_package {
                register(&cross.name, &cross.definitions.custom_types);
            }
            // ModuleInterface doesn't carry the `external_c` attribute
            // today — the interface format predates this attribute. Add
            // when the interface schema is extended.
            let _ = foreign_interfaces;
        });
        ExternalCTypeGuard
    }
}

impl Drop for ExternalCTypeGuard {
    fn drop(&mut self) {
        EXTERNAL_C_TYPE_REGISTRY.with(|cell| {
            cell.borrow_mut().clear();
        });
    }
}

/// Look up the C typedef declared on a Gleam type via
/// `@external(c, "header.h", "c_typedef")`. Returns `None` if no such
/// attribute exists for `(module, name)` in the current codegen
/// invocation.
///
/// The matching header is registered in the calling module's
/// `external_c_includes` at registration time, not at lookup time —
/// see [`ModuleEmitter::register_external_c_types`]. That keeps
/// `render_type` a pure function w.r.t. the rest of the emitter.
fn lookup_external_c_type(module: &str, name: &str) -> Option<String> {
    EXTERNAL_C_TYPE_REGISTRY.with(|cell| {
        let map = cell.borrow();
        let key = (EcoString::from(module), EcoString::from(name));
        map.get(&key).map(|(_, typedef)| typedef.to_string())
    })
}

/// True when any of the function's declared arg or return types
/// contains a `Type::Var(Generic{id})`. Used to decide whether a
/// function needs per-instantiation specialisation in C codegen.
fn function_is_generic(function: &TypedFunction) -> bool {
    for argument in &function.arguments {
        if type_contains_generic(&argument.type_) {
            return true;
        }
    }
    type_contains_generic(&function.return_type)
}

fn type_contains_generic(t: &Arc<Type>) -> bool {
    let resolved = resolve_type(t);
    match resolved.as_ref() {
        Type::Var { type_: var } => {
            matches!(&*var.borrow(), TypeVar::Generic { .. })
        }
        Type::Named { arguments, .. } => {
            arguments.iter().any(type_contains_generic)
        }
        Type::Fn { arguments, return_ } => {
            arguments.iter().any(type_contains_generic) || type_contains_generic(return_)
        }
        Type::Tuple { elements } => elements.iter().any(type_contains_generic),
    }
}

/// Substitute every `Type::Var(Generic{id})` occurring in `t` using
/// the given `{generic_id → concrete}` map. Non-generic vars and
/// `Type::Var(Link)` chains are followed transparently.
fn substitute_generic_type(
    t: &Arc<Type>,
    subs: &std::collections::HashMap<u64, Arc<Type>>,
) -> Arc<Type> {
    let resolved = resolve_type(t);
    match resolved.as_ref() {
        Type::Var { type_: var } => {
            let borrowed = var.borrow();
            match &*borrowed {
                TypeVar::Generic { id } => {
                    if let Some(replacement) = subs.get(id) {
                        Arc::clone(replacement)
                    } else {
                        Arc::clone(&resolved)
                    }
                }
                _ => Arc::clone(&resolved),
            }
        }
        Type::Named {
            publicity,
            package,
            module,
            name,
            arguments,
            inferred_variant,
        } => {
            let new_args: Vec<Arc<Type>> = arguments
                .iter()
                .map(|a| substitute_generic_type(a, subs))
                .collect();
            Arc::new(Type::Named {
                publicity: *publicity,
                package: package.clone(),
                module: module.clone(),
                name: name.clone(),
                arguments: new_args,
                inferred_variant: *inferred_variant,
            })
        }
        Type::Fn { arguments, return_ } => {
            let new_args = arguments
                .iter()
                .map(|a| substitute_generic_type(a, subs))
                .collect();
            let new_ret = substitute_generic_type(return_, subs);
            Arc::new(Type::Fn {
                arguments: new_args,
                return_: new_ret,
            })
        }
        Type::Tuple { elements } => {
            let new_elements = elements
                .iter()
                .map(|e| substitute_generic_type(e, subs))
                .collect();
            Arc::new(Type::Tuple { elements: new_elements })
        }
    }
}

/// Build a `{generic_id → concrete}` map from a generic type's
/// `typed_parameters` (each is a `Type::Var(Generic{id})`) paired
/// with the concrete `type_args` at an instantiation site. Parameter
/// ids that aren't `Generic` vars are silently skipped; this only
/// affects malformed inputs.
fn generic_param_subs(
    typed_parameters: &[Arc<Type>],
    type_args: &[Arc<Type>],
) -> std::collections::HashMap<u64, Arc<Type>> {
    let mut subs = std::collections::HashMap::new();
    for (param, concrete) in typed_parameters.iter().zip(type_args.iter()) {
        let resolved = resolve_type(param);
        if let Type::Var { type_: var } = resolved.as_ref() {
            if let TypeVar::Generic { id } = &*var.borrow() {
                let _ = subs.insert(*id, Arc::clone(concrete));
            }
        }
    }
    subs
}

/// True when the argument type resolves to a direct (non-pointer)
/// reference to the parent custom type. Such fields must be boxed in
/// generated C structs to avoid an infinite-size definition.
fn arg_is_self_recursive(arg_type: &Arc<Type>, parent_module: &str, parent_name: &str) -> bool {
    let resolved = resolve_type(arg_type);
    matches!(
        resolved.as_ref(),
        Type::Named { module, name, .. }
            if module.as_str() == parent_module && name.as_str() == parent_name
    )
}

/// Resolve `Var(Link)` chains to whatever they point at. Returns an `Arc`
/// pointing at the resolved type.
fn resolve_type(t: &Arc<Type>) -> Arc<Type> {
    match t.as_ref() {
        Type::Var { type_: var } => {
            let borrowed = var.borrow();
            if let TypeVar::Link { type_: linked } = &*borrowed {
                let linked = Arc::clone(linked);
                drop(borrowed);
                return resolve_type(&linked);
            }
            Arc::clone(t)
        }
        _ => Arc::clone(t),
    }
}

/// The same argument names used by [`render_function_arguments`], but
/// as a bare list — used to forward parameters from the generated
/// wrapper into a `@external(c, …)` call.
fn forward_argument_names(arguments: &[Arg<Arc<Type>>]) -> Vec<String> {
    let mut parts = Vec::with_capacity(arguments.len());
    let mut discard_counter = 0u32;
    for argument in arguments {
        let name = match argument.get_variable_name() {
            Some(name) => mangle_ident(name),
            None => {
                let n = discard_counter;
                discard_counter += 1;
                format!("_gleam_unused{n}")
            }
        };
        parts.push(name);
    }
    parts
}

fn render_function_arguments(
    arguments: &[Arg<Arc<Type>>],
    current_module: &str,
) -> String {
    render_function_arguments_subbed(arguments, current_module, &Substitutions::new())
}

/// Variant of [`render_function_arguments`] that applies a generic
/// substitution to each argument's declared type before dispatch.
/// Used when emitting a specialised generic-function instantiation.
fn render_function_arguments_subbed(
    arguments: &[Arg<Arc<Type>>],
    current_module: &str,
    subs: &Substitutions,
) -> String {
    if arguments.is_empty() {
        return "void".into();
    }
    let mut parts = Vec::with_capacity(arguments.len());
    let mut discard_counter = 0u32;
    for argument in arguments {
        let type_ = substitute_generic_type(&argument.type_, subs);
        let type_c = render_type(&type_, current_module);
        let name = match argument.get_variable_name() {
            Some(name) => mangle_ident(name),
            None => {
                let n = discard_counter;
                discard_counter += 1;
                format!("_gleam_unused{n}")
            }
        };
        parts.push(format!("{type_c} {name}"));
    }
    parts.join(", ")
}

// ---------------------------------------------------------------------------
// Operators
// ---------------------------------------------------------------------------

/// Generate a C boolean expression that compares two values of the
/// given Gleam type for structural equality. Primitive types use
/// `==` (or the dedicated string / bit-array runtime helpers);
/// compound types dispatch to per-type `*_eq` functions emitted
/// alongside their typedefs.
fn render_value_eq(type_: &Arc<Type>, a: &str, b: &str) -> String {
    let resolved = resolve_type(type_);
    match resolved.as_ref() {
        Type::Named {
            module,
            name,
            arguments,
            ..
        } if is_prelude(module) => match name.as_str() {
            "Int" | "Float" | "Bool" | "Nil" => format!("(({a}) == ({b}))"),
            "String" => format!("gleam_string_eq({a}, {b})"),
            "BitArray" => format!("gleam_bitarray_eq({a}, {b})"),
            "List" => {
                if let Some(element) = arguments.first() {
                    let fname = list_struct_name(element);
                    format!("{fname}_eq({a}, {b})")
                } else {
                    format!("(({a}) == ({b}))")
                }
            }
            // `Result(_, _)` and other parametric prelude types fall
            // back to `==` until they get monomorphic typedefs.
            _ => format!("(({a}) == ({b}))"),
        },
        Type::Named { module, name, arguments, .. } => {
            let mangled = user_type_struct_name(module, name, arguments);
            format!("{mangled}_eq({a}, {b})")
        }
        Type::Tuple { elements } => {
            if elements.is_empty() {
                // Empty tuples carry no observable data, so any two
                // values of the type are equal. Evaluate the operands
                // through the comma operator to preserve side effects.
                format!("((void)({a}), (void)({b}), true)")
            } else {
                let mangled = tuple_struct_name(elements);
                format!("{mangled}_eq({a}, {b})")
            }
        }
        // Closures and unresolved type variables fall back to
        // pointer equality.
        _ => format!("(({a}) == ({b}))"),
    }
}

fn render_binop(name: BinOp, left: &str, right: &str, operand_type: &Arc<Type>) -> String {
    let resolved = resolve_type(operand_type);
    let is_float = matches!(
        resolved.as_ref(),
        Type::Named { name, module, .. } if name == "Float" && is_prelude(module)
    );

    match name {
        BinOp::And => format!("(({left}) && ({right}))"),
        BinOp::Or => format!("(({left}) || ({right}))"),
        BinOp::LtInt | BinOp::LtFloat => format!("(({left}) < ({right}))"),
        BinOp::LtEqInt | BinOp::LtEqFloat => format!("(({left}) <= ({right}))"),
        BinOp::GtInt | BinOp::GtFloat => format!("(({left}) > ({right}))"),
        BinOp::GtEqInt | BinOp::GtEqFloat => format!("(({left}) >= ({right}))"),
        BinOp::Eq => render_value_eq(operand_type, left, right),
        BinOp::NotEq => format!("(!{})", render_value_eq(operand_type, left, right)),
        BinOp::AddInt => format!("(({left}) + ({right}))"),
        BinOp::AddFloat => format!("(({left}) + ({right}))"),
        BinOp::SubInt => format!("(({left}) - ({right}))"),
        BinOp::SubFloat => format!("(({left}) - ({right}))"),
        BinOp::MultInt => format!("(({left}) * ({right}))"),
        BinOp::MultFloat => format!("(({left}) * ({right}))"),
        BinOp::DivInt => {
            // Gleam's `/` on Int returns 0 for division by zero. Use a
            // helper expression to preserve that semantic.
            format!("(({right}) == 0 ? (gleam_int_t)0 : ({left}) / ({right}))")
        }
        BinOp::DivFloat => {
            format!(
                "(({right}) == 0.0 ? (gleam_float_t)0.0 : ({left}) / ({right}))"
            )
        }
        BinOp::RemainderInt => {
            format!("(({right}) == 0 ? (gleam_int_t)0 : ({left}) % ({right}))")
        }
        BinOp::Concatenate => {
            let _ = is_float;
            format!("gleam_string_concat({left}, {right})")
        }
    }
}

// ---------------------------------------------------------------------------
// Mangling & string literals
// ---------------------------------------------------------------------------

/// Mangle a Gleam module name (e.g. `gleam/list`) to a C symbol prefix
/// (e.g. `gleam__list`).
fn mangle_module_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for byte in name.bytes() {
        match byte {
            b'/' => out.push_str("__"),
            b if b.is_ascii_alphanumeric() || b == b'_' => out.push(b as char),
            b => {
                let _ = write!(out, "_{b:02x}");
            }
        }
    }
    out
}

/// Mangle a Gleam identifier to a C-safe identifier. Reserved C
/// words get a `_g` suffix so they don't collide in *bare* identifier
/// positions (locals, struct field declarations, struct field
/// access, function parameter names — anywhere the lexer sees the
/// identifier alone).
fn mangle_ident(name: &str) -> String {
    let mut out = mangle_ident_unsuffixed(name);
    if is_c_keyword(&out) {
        out.push_str("_g");
    }
    out
}

/// Just the character-escape half of [`mangle_ident`]: same byte
/// rewriting, but no C-keyword suffix. Use this where the result
/// will be glued onto a non-empty alphanumeric prefix (e.g.
/// `<module_prefix>__<ident>` for module functions, or
/// `<type_name>__<variant>` for tag-enum values) — the lexer reads
/// the full string as a single identifier so the keyword check is
/// unnecessary noise.
fn mangle_ident_unsuffixed(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 2);
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'_' {
            out.push(byte as char);
        } else {
            let _ = write!(out, "_{byte:02x}");
        }
    }
    out
}

const C_KEYWORDS: &[&str] = &[
    "auto", "break", "case", "char", "const", "continue", "default", "do", "double", "else",
    "enum", "extern", "float", "for", "goto", "if", "inline", "int", "long", "register",
    "restrict", "return", "short", "signed", "sizeof", "static", "struct", "switch", "typedef",
    "union", "unsigned", "void", "volatile", "while", "_Alignas", "_Alignof", "_Atomic", "_Bool",
    "_Complex", "_Generic", "_Imaginary", "_Noreturn", "_Static_assert", "_Thread_local",
];

fn is_c_keyword(s: &str) -> bool {
    C_KEYWORDS.contains(&s)
}

/// Escape `value` so it can appear inside a C string literal (e.g.
/// as the argument to `GLEAM_STRING_LITERAL("...")`). Just the raw
/// escape — no surrounding quotes or macro call.
fn escape_c_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if (c as u32) < 0x20 || (c as u32) == 0x7f => {
                let _ = write!(escaped, "\\x{:02x}", c as u32);
            }
            c if (c as u32) < 0x80 => escaped.push(c),
            c => {
                let mut buffer = [0u8; 4];
                let bytes = c.encode_utf8(&mut buffer).as_bytes();
                for byte in bytes {
                    let _ = write!(escaped, "\\x{byte:02x}");
                }
            }
        }
    }
    escaped
}

/// Try to fold a constant string-concatenation tree into a single
/// owned `String`. Succeeds only if every leaf is a literal
/// `Constant::String`; returns `None` for anything that has to be
/// resolved at runtime (variable references, etc.).
fn try_fold_constant_string(c: &crate::ast::TypedConstant) -> Option<String> {
    use crate::ast::Constant;
    match c {
        Constant::String { value, .. } => Some(value.to_string()),
        Constant::StringConcatenation { left, right, .. } => {
            let mut out = try_fold_constant_string(left)?;
            out.push_str(&try_fold_constant_string(right)?);
            Some(out)
        }
        _ => None,
    }
}

/// Try to fold a constant-context `<<value:opts>>` segment (used in
/// `pub const x: BitArray = <<…>>`) into a byte sequence at compile
/// time. Mirrors [`try_fold_bit_array_segment`] but takes
/// [`TypedConstant`] values rather than [`TypedExpr`].
fn try_fold_constant_bit_array_segment(
    segment: &crate::ast::BitArraySegment<crate::ast::TypedConstant, Arc<Type>>,
    out: &mut Vec<u8>,
) -> bool {
    use crate::ast::Constant;
    for option in &segment.options {
        match option {
            BitArrayOption::Bytes { .. }
            | BitArrayOption::Int { .. }
            | BitArrayOption::Utf8 { .. }
            | BitArrayOption::Big { .. }
            | BitArrayOption::Little { .. }
            | BitArrayOption::Size { .. }
            | BitArrayOption::Unsigned { .. } => {}
            BitArrayOption::Float { .. }
            | BitArrayOption::Bits { .. }
            | BitArrayOption::Utf16 { .. }
            | BitArrayOption::Utf32 { .. }
            | BitArrayOption::Utf8Codepoint { .. }
            | BitArrayOption::Utf16Codepoint { .. }
            | BitArrayOption::Utf32Codepoint { .. }
            | BitArrayOption::Signed { .. }
            | BitArrayOption::Native { .. }
            | BitArrayOption::Unit { .. } => return false,
        }
    }

    if let Constant::String { value, .. } = segment.value.as_ref() {
        out.extend_from_slice(value.as_bytes());
        return true;
    }

    let Constant::Int { int_value, .. } = segment.value.as_ref() else {
        return false;
    };

    let size_bits: u32 = match segment.size() {
        None => 8,
        Some(Constant::Int { int_value, .. }) => match int_value.to_u32() {
            Some(n) if n % 8 == 0 => n,
            _ => return false,
        },
        _ => return false,
    };

    let endianness = segment.endianness();
    let byte_count = (size_bits / 8) as usize;
    let mut value = int_value.clone();
    if value.sign() == num_bigint::Sign::Minus {
        let modulus = BigInt::from(2).pow(size_bits);
        value = &modulus + (value % &modulus);
    }
    let mut bytes = vec![0u8; byte_count];
    for byte in bytes.iter_mut() {
        *byte = (&value % BigInt::from(256))
            .to_u8()
            .expect("byte modulo fits in u8");
        value /= BigInt::from(256);
    }
    if endianness.is_big() {
        bytes.reverse();
    }
    out.extend(bytes);
    true
}

/// Try to fold a `<<value:opts>>` segment into a byte sequence at
/// compile time. Returns `false` if the segment's value or size is
/// not a constant or if the segment requires features the C runtime
/// does not yet support (sub-byte alignment, UTF-16/32, codepoints,
/// float segments, unit override, signed flag).
/// Emit a `gleam_bitarray_t` expression for an already-folded byte
/// sequence. Used by both the all-constant fast path and the mixed
/// path to flush coalesced constant runs.
fn render_constant_bit_array(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "gleam_bitarray_new((const uint8_t[]){0}, 0)".into();
    }
    let bytes_str = bytes
        .iter()
        .map(|b| format!("0x{b:02x}"))
        .collect::<Vec<_>>()
        .join(", ");
    let len = bytes.len();
    format!("gleam_bitarray_new((const uint8_t[]){{ {bytes_str} }}, {len})")
}

fn try_fold_bit_array_segment(
    segment: &TypedExprBitArraySegment,
    out: &mut Vec<u8>,
) -> bool {
    // Reject options we don't handle yet. Signed ints share the
    // same bit pattern as unsigned (two's complement), so the
    // option is a no-op at constant-fold time. Native endianness
    // would require knowing the *host* byte order at codegen,
    // which we don't, so it goes to the runtime path instead.
    for option in &segment.options {
        match option {
            BitArrayOption::Bytes { .. }
            | BitArrayOption::Int { .. }
            | BitArrayOption::Utf8 { .. }
            | BitArrayOption::Big { .. }
            | BitArrayOption::Little { .. }
            | BitArrayOption::Size { .. }
            | BitArrayOption::Unsigned { .. }
            | BitArrayOption::Signed { .. } => {}
            BitArrayOption::Float { .. }
            | BitArrayOption::Bits { .. }
            | BitArrayOption::Utf16 { .. }
            | BitArrayOption::Utf32 { .. }
            | BitArrayOption::Utf8Codepoint { .. }
            | BitArrayOption::Utf16Codepoint { .. }
            | BitArrayOption::Utf32Codepoint { .. }
            | BitArrayOption::Native { .. }
            | BitArrayOption::Unit { .. } => return false,
        }
    }

    // String segments: emit their UTF-8 bytes directly (default for
    // string-typed segments is `utf8`).
    if let TypedExpr::String { value, .. } = segment.value.as_ref() {
        out.extend_from_slice(value.as_bytes());
        return true;
    }

    // Integer segments: require a constant value plus a constant
    // multiple-of-8 size.
    let TypedExpr::Int { int_value, .. } = segment.value.as_ref() else {
        return false;
    };

    let size_bits: u32 = match segment.size() {
        None => 8,
        Some(TypedExpr::Int { int_value, .. }) => match int_value.to_u32() {
            Some(n) if n % 8 == 0 => n,
            _ => return false,
        },
        _ => return false,
    };

    let endianness = segment.endianness();
    let byte_count = (size_bits / 8) as usize;
    let mut value = int_value.clone();
    if value.sign() == num_bigint::Sign::Minus {
        let modulus = BigInt::from(2).pow(size_bits);
        value = &modulus + (value % &modulus);
    }
    let mut bytes = vec![0u8; byte_count];
    for byte in bytes.iter_mut() {
        *byte = (&value % BigInt::from(256))
            .to_u8()
            .expect("byte modulo fits in u8");
        value /= BigInt::from(256);
    }
    if endianness.is_big() {
        bytes.reverse();
    }
    out.extend(bytes);
    true
}

/// Render a `BitArrayTest` (the case-pattern check produced by the
/// exhaustiveness pass) as a C boolean expression over `subject` (a
/// `gleam_bitarray_t` accessor). Only the byte-aligned subset is
/// supported in v1; anything else lowers to a runtime trap so the
/// program still compiles.
fn render_bit_array_test(test: &BitArrayTest, subject: &str) -> String {
    let bail = || -> String {
        "(gleam_unreachable(\"non-byte-aligned bit-array pattern (TODO target-c)\"), false)"
            .into()
    };
    match test {
        BitArrayTest::Size(SizeTest { operator, size }) => {
            let op = match operator {
                SizeOperator::Equal => "==",
                SizeOperator::GreaterEqual => ">=",
            };
            if let Some(bits) = size.constant_bits() {
                format!("({subject}).bit_size {op} (size_t){bits}")
            } else if let Some(expr) = render_offset_expr(size) {
                // Cast `bit_size` to a signed type so the comparison
                // stays well-defined when `expr` could evaluate to a
                // negative value (a sibling `ReadSizeIsNotNegative`
                // test in the same decision branch rules that out at
                // runtime).
                format!("((gleam_int_t)({subject}).bit_size) {op} ({expr})")
            } else {
                bail()
            }
        }
        BitArrayTest::CatchAllIsBytes { size_so_far } => {
            if let Some(bits) = size_so_far.constant_bits() {
                if bits == BigInt::ZERO {
                    format!("(({subject}).bit_size % 8) == 0")
                } else {
                    format!("((({subject}).bit_size - (size_t){bits}) % 8) == 0")
                }
            } else if let Some(expr) = render_offset_expr(size_so_far) {
                format!(
                    "((((gleam_int_t)({subject}).bit_size) - ({expr})) % 8) == 0"
                )
            } else {
                bail()
            }
        }
        BitArrayTest::Match(MatchTest { value, read_action }) => {
            let Some(byte_offset) = read_action.from.constant_bytes() else {
                return bail();
            };
            let Some(byte_len) = read_action.size.constant_bytes() else {
                return bail();
            };
            if read_action.signed {
                return bail();
            }
            match value {
                BitArrayMatchedValue::LiteralInt {
                    value: int_value, ..
                } => {
                    let Some(byte_len_u) = byte_len.to_u32() else {
                        return bail();
                    };
                    if byte_len_u == 0 || byte_len_u > 8 {
                        return bail();
                    }
                    let bytes = crate::javascript::bit_array_segment_int_value_to_bytes(
                        int_value.clone(),
                        BigInt::from(byte_len_u) * 8,
                        read_action.endianness,
                    );
                    if byte_len_u == 1 {
                        format!(
                            "gleam_bitarray_byte_at({subject}, (size_t){byte_offset}) == 0x{:02x}",
                            bytes[0],
                        )
                    } else {
                        let bytes_str = bytes
                            .iter()
                            .map(|b| format!("0x{b:02x}"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!(
                            "gleam_bitarray_bytes_match({subject}, (size_t){byte_offset}, \
                             (const uint8_t[]){{ {bytes_str} }}, (size_t){byte_len_u})"
                        )
                    }
                }
                BitArrayMatchedValue::LiteralString { bytes, .. } => {
                    if bytes.is_empty() {
                        return "true".into();
                    }
                    let bytes_str = bytes
                        .iter()
                        .map(|b| format!("0x{b:02x}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let len = bytes.len();
                    format!(
                        "gleam_bitarray_bytes_match({subject}, (size_t){byte_offset}, \
                         (const uint8_t[]){{ {bytes_str} }}, (size_t){len})"
                    )
                }
                BitArrayMatchedValue::LiteralFloat(_)
                | BitArrayMatchedValue::Variable(_)
                | BitArrayMatchedValue::Discard(_)
                | BitArrayMatchedValue::Assign { .. } => bail(),
            }
        }
        BitArrayTest::SegmentIsFiniteFloat { read_action } => {
            // Constant fast path: byte-aligned offset + 32/64-bit
            // constant size routes to the specific f32/f64 reader.
            if let (Some(byte_offset), Some(byte_len)) = (
                read_action.from.constant_bytes(),
                read_action.size.constant_bytes(),
            ) {
                if let Some(bytes) = byte_len.to_u32() {
                    let fast = match (bytes, read_action.endianness.is_big()) {
                        (4, true) => Some("gleam_bitarray_read_f32_be"),
                        (4, false) => Some("gleam_bitarray_read_f32_le"),
                        (8, true) => Some("gleam_bitarray_read_f64_be"),
                        (8, false) => Some("gleam_bitarray_read_f64_le"),
                        _ => None,
                    };
                    if let Some(fname) = fast {
                        return format!(
                            "isfinite({fname}({subject}, (size_t){byte_offset}))"
                        );
                    }
                }
            }
            // Variable offset / size — go through the bit-keyed
            // float reader (asserts alignment + 32/64 width at run
            // time).
            let Some(bit_offset_expr) = render_offset_expr(&read_action.from) else {
                return bail();
            };
            let Some(bit_size_expr) = render_read_size_expr(&read_action.size) else {
                return bail();
            };
            let fname = if read_action.endianness.is_big() {
                "gleam_bitarray_read_float_bits_be"
            } else {
                "gleam_bitarray_read_float_bits_le"
            };
            format!(
                "isfinite({fname}({subject}, (size_t)({bit_offset_expr}), (size_t)({bit_size_expr})))"
            )
        }
        BitArrayTest::ReadSizeIsNotNegative { size } => {
            match render_read_size_expr(size) {
                Some(expr) => format!("({expr}) >= 0"),
                None => bail(),
            }
        }
    }
}

/// Render an `Offset` (the symbolic bit-offset / bit-length value
/// the exhaustiveness pass attaches to bit-array tests) as a C
/// expression. Returns `None` only for offsets that can't be
/// expressed without a variable read action embedded in their
/// calculations (none currently — kept as an option for symmetry
/// with [`render_read_size_expr`]).
fn render_offset_expr(offset: &Offset) -> Option<String> {
    use crate::ast::IntOperator;
    if offset.is_zero() {
        return Some("((gleam_int_t)0LL)".into());
    }
    let mut pieces: Vec<String> = Vec::new();
    if offset.constant != BigInt::ZERO {
        pieces.push(format!("(gleam_int_t){}LL", offset.constant));
    }
    let mut sorted_vars: Vec<_> = offset.variables.iter().collect();
    sorted_vars.sort_by(|(a, _), (b, _)| a.name().cmp(b.name()));
    for (variable, times) in sorted_vars {
        let name = mangle_ident(variable.name());
        if *times == 1 {
            pieces.push(name);
        } else {
            pieces.push(format!("(({name}) * (gleam_int_t){}LL)", *times));
        }
    }
    for calc in &offset.calculations {
        let l = render_offset_expr(&calc.left)?;
        let r = render_offset_expr(&calc.right)?;
        let op = match calc.operator {
            IntOperator::Add => "+",
            IntOperator::Subtract => "-",
            IntOperator::Multiply => "*",
            IntOperator::Divide => "/",
            IntOperator::Remainder => "%",
        };
        pieces.push(format!("(({l}) {op} ({r}))"));
    }
    if pieces.len() == 1 {
        Some(pieces.into_iter().next().unwrap())
    } else {
        Some(format!("({})", pieces.join(" + ")))
    }
}

/// Render a `ReadSize` as a C expression evaluating to the size in
/// bits, or `None` if the size is a "remaining" form (which has no
/// fixed value at the point of the test). Variable references use
/// the mangled local name in scope at the call site — earlier
/// pattern segments emit `gleam_int_t <name> = …` so the variable
/// is bound by the time later size expressions evaluate.
fn render_read_size_expr(size: &ReadSize) -> Option<String> {
    use crate::ast::IntOperator;
    match size {
        ReadSize::ConstantBits(n) => Some(format!("((gleam_int_t){n}LL)")),
        ReadSize::VariableBits { variable, unit } => {
            let name = mangle_ident(variable.name());
            if *unit == 1 {
                Some(name)
            } else {
                Some(format!("(({name}) * (gleam_int_t){}LL)", *unit as i64))
            }
        }
        ReadSize::RemainingBits | ReadSize::RemainingBytes => None,
        ReadSize::BinaryOperator {
            left,
            right,
            operator,
        } => {
            let l = render_read_size_expr(left)?;
            let r = render_read_size_expr(right)?;
            let op = match operator {
                IntOperator::Add => "+",
                IntOperator::Subtract => "-",
                IntOperator::Multiply => "*",
                IntOperator::Divide => "/",
                IntOperator::Remainder => "%",
            };
            Some(format!("(({l}) {op} ({r}))"))
        }
    }
}

/// Render the C declaration + initializer for a `BoundValue::BitArraySlice`
/// binding. Returns `None` when the read action falls outside the
/// byte-aligned, constant-or-remaining subset v1 supports.
///
/// `bit_array_accessor` is a C expression yielding a `gleam_bitarray_t`
/// for the source bit array; `read_action` describes which slice to
/// extract.
fn render_bit_array_slice_binding(
    bit_array_accessor: &str,
    read_action: &ReadAction,
) -> Option<(String, String)> {
    match read_action.type_ {
        ReadType::Int => {
            // Fast path: byte-aligned constants for both offset
            // and size — use the byte-keyed helper directly.
            if let (Some(byte_offset), Some(byte_len)) = (
                read_action.from.constant_bytes(),
                read_action.size.constant_bytes(),
            ) {
                if let Some(bytes) = byte_len.to_u32() {
                    if bytes >= 1 && bytes <= 8 {
                        let fname =
                            match (read_action.signed, read_action.endianness.is_big()) {
                                (false, true) => "gleam_bitarray_read_uint_be",
                                (false, false) => "gleam_bitarray_read_uint_le",
                                (true, true) => "gleam_bitarray_read_int_be",
                                (true, false) => "gleam_bitarray_read_int_le",
                            };
                        return Some((
                            "gleam_int_t".into(),
                            format!(
                                "{fname}({bit_array_accessor}, (size_t){byte_offset}, (size_t){bytes})"
                            ),
                        ));
                    }
                }
            }
            // Slow path: variable offset / size. Delegate to the
            // bit-keyed helper which runtime-asserts byte alignment.
            let bit_offset_expr = render_offset_expr(&read_action.from)?;
            let bit_size_expr = render_read_size_expr(&read_action.size)?;
            let fname = match (read_action.signed, read_action.endianness.is_big()) {
                (false, true) => "gleam_bitarray_read_uint_bits_be",
                (false, false) => "gleam_bitarray_read_uint_bits_le",
                (true, true) => "gleam_bitarray_read_int_bits_be",
                (true, false) => "gleam_bitarray_read_int_bits_le",
            };
            Some((
                "gleam_int_t".into(),
                format!(
                    "{fname}({bit_array_accessor}, (size_t)({bit_offset_expr}), (size_t)({bit_size_expr}))"
                ),
            ))
        }
        ReadType::Float => {
            // Fast path: both offset and size are constant — pick a
            // specific f32/f64 reader.
            if let (Some(byte_offset), Some(byte_len)) = (
                read_action.from.constant_bytes(),
                read_action.size.constant_bytes(),
            ) {
                if let Some(bytes) = byte_len.to_u32() {
                    let fname = match (bytes, read_action.endianness.is_big()) {
                        (4, true) => Some("gleam_bitarray_read_f32_be"),
                        (4, false) => Some("gleam_bitarray_read_f32_le"),
                        (8, true) => Some("gleam_bitarray_read_f64_be"),
                        (8, false) => Some("gleam_bitarray_read_f64_le"),
                        _ => None,
                    };
                    if let Some(fname) = fname {
                        return Some((
                            "gleam_float_t".into(),
                            format!(
                                "{fname}({bit_array_accessor}, (size_t){byte_offset})"
                            ),
                        ));
                    }
                }
            }
            // Slow path: variable offset or size. Delegate to the
            // bit-keyed helper which runtime-asserts byte alignment
            // and a 32/64-bit size.
            let bit_offset_expr = render_offset_expr(&read_action.from)?;
            let bit_size_expr = render_read_size_expr(&read_action.size)?;
            let fname = if read_action.endianness.is_big() {
                "gleam_bitarray_read_float_bits_be"
            } else {
                "gleam_bitarray_read_float_bits_le"
            };
            Some((
                "gleam_float_t".into(),
                format!(
                    "{fname}({bit_array_accessor}, (size_t)({bit_offset_expr}), (size_t)({bit_size_expr}))"
                ),
            ))
        }
        ReadType::BitArray => {
            // Constant fast path.
            if let Some(byte_offset) = read_action.from.constant_bytes() {
                match &read_action.size {
                    ReadSize::RemainingBits | ReadSize::RemainingBytes => {
                        return Some((
                            "gleam_bitarray_t".into(),
                            format!(
                                "gleam_bitarray_rest({bit_array_accessor}, (size_t){byte_offset})",
                            ),
                        ));
                    }
                    _ => {
                        if let Some(bytes) = read_action.size.constant_bytes() {
                            return Some((
                                "gleam_bitarray_t".into(),
                                format!(
                                    "gleam_bitarray_take({bit_array_accessor}, (size_t){byte_offset}, (size_t){bytes})",
                                ),
                            ));
                        }
                    }
                }
            }
            // Variable offset / size — use the bit-keyed helpers.
            let bit_offset_expr = render_offset_expr(&read_action.from)?;
            let init = match &read_action.size {
                ReadSize::RemainingBits | ReadSize::RemainingBytes => format!(
                    "gleam_bitarray_rest_bits({bit_array_accessor}, (size_t)({bit_offset_expr}))",
                ),
                _ => {
                    let bit_size_expr = render_read_size_expr(&read_action.size)?;
                    format!(
                        "gleam_bitarray_take_bits({bit_array_accessor}, (size_t)({bit_offset_expr}), (size_t)({bit_size_expr}))",
                    )
                }
            };
            Some(("gleam_bitarray_t".into(), init))
        }
        ReadType::String => None,
        ReadType::UtfCodepoint(encoding) => {
            // Variable-width codepoint read. The runtime helper takes
            // a bit offset, a `size_t *consumed_bits` out-parameter,
            // and returns the codepoint. We emit a statement-
            // expression so the consumed-size scratch lives in scope
            // long enough for the helper call.
            // `segment.endianness()` upstream collapses `:native` into
            // `Big`, so by the time we see `read_action.endianness`
            // it's only Big/Little. The `_native` runtime helpers
            // stay declared anyway in case a future change preserves
            // the Native option through to here.
            let helper = match encoding {
                crate::exhaustiveness::UtfCodepointEncoding::Utf8 => {
                    "gleam_bitarray_read_utf8_codepoint"
                }
                crate::exhaustiveness::UtfCodepointEncoding::Utf16 => {
                    if read_action.endianness.is_big() {
                        "gleam_bitarray_read_utf16_codepoint_be"
                    } else {
                        "gleam_bitarray_read_utf16_codepoint_le"
                    }
                }
                crate::exhaustiveness::UtfCodepointEncoding::Utf32 => {
                    if read_action.endianness.is_big() {
                        "gleam_bitarray_read_utf32_codepoint_be"
                    } else {
                        "gleam_bitarray_read_utf32_codepoint_le"
                    }
                }
            };
            let bit_offset_expr = render_offset_expr(&read_action.from)?;
            // GCC/Clang statement-expression: a scratch `consumed`
            // discard captures the runtime's "bits consumed" report;
            // we don't surface it because the size of utf-codepoint
            // bindings is variable and downstream uses already use
            // `RemainingBits` for the rest of the pattern.
            let init = format!(
                "({{ size_t _utf_consumed; (void)_utf_consumed; \
                    {helper}({bit_array_accessor}, (size_t)({bit_offset_expr}), &_utf_consumed); }})",
            );
            Some(("gleam_utf_codepoint_t".into(), init))
        }
    }
}

/// Render an `f64` as a C double literal. Rust's `to_string` emits
/// `"1"` for whole-number floats; C parses that as an `int`, so we
/// pad to `"1.0"` when there's no decimal or exponent. Non-finite
/// values pass through (the C compiler turns out-of-range literals
/// into `inf` automatically).
fn float_literal_for_c(value: f64) -> String {
    let s = value.to_string();
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    }
}

/// Render a Gleam string literal as a `gleam_string_t` initialiser. The
/// payload is materialised as a C string literal (the prelude macro
/// `GLEAM_STRING_LITERAL` borrows the literal's storage at zero cost).
fn render_string_literal(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if (c as u32) < 0x20 || (c as u32) == 0x7f => {
                let _ = write!(escaped, "\\x{:02x}", c as u32);
            }
            c if (c as u32) < 0x80 => escaped.push(c),
            c => {
                // Emit UTF-8 byte-by-byte as hex escapes, ensuring the
                // resulting C string literal still carries the same
                // bytes as the original Gleam source.
                let mut buffer = [0u8; 4];
                let bytes = c.encode_utf8(&mut buffer).as_bytes();
                for byte in bytes {
                    let _ = write!(escaped, "\\x{byte:02x}");
                }
            }
        }
    }
    format!("GLEAM_STRING_LITERAL(\"{escaped}\")")
}

fn render_variable_reference(name: &str) -> String {
    // Gleam's prelude exposes `True`, `False`, `Nil` as nullary
    // constructors that the type checker treats as variables. They
    // map directly to C constants from the prelude.
    match name {
        "True" => "(gleam_bool_t)true".into(),
        "False" => "(gleam_bool_t)false".into(),
        "Nil" => "gleam_nil".into(),
        _ => mangle_ident(name),
    }
}

/// Render a typed constant for use inside a `case` guard expression.
/// Guards are constrained at the Gleam level — only primitive and
/// shallow composite constants reach this point — so we cover the
/// common cases inline and fall through to `0` for anything richer.
fn render_typed_constant_for_guard(
    constant: &crate::ast::Constant<Arc<Type>, EcoString>,
    current_module: &str,
) -> String {
    use crate::ast::Constant;
    match constant {
        Constant::Int { value, .. } => format!("((gleam_int_t){value}LL)"),
        Constant::Float { value, .. } => format!("((gleam_float_t){value})"),
        Constant::String { value, .. } => render_string_literal(value),
        Constant::Var { name, .. } => render_variable_reference(name),
        Constant::Record {
            module,
            name,
            arguments,
            ..
        } => {
            // Prelude singletons (`True` / `False` / `Nil`) are
            // exposed as runtime constants; non-prelude nullary
            // constructors and multi-arg constructors compile to
            // factory-function calls.
            let module_str = module.as_ref().map(|(m, _)| m.as_str()).unwrap_or("");
            let is_prelude_record = matches!(name.as_str(), "True" | "False" | "Nil")
                && (module_str.is_empty() || module_str == "gleam");
            if is_prelude_record {
                return render_variable_reference(name);
            }
            let owning_module = if module_str.is_empty() {
                current_module
            } else {
                module_str
            };
            let factory = format!(
                "{}__{}",
                mangle_module_name(owning_module),
                mangle_ident_unsuffixed(name),
            );
            let args: Vec<String> = arguments
                .iter()
                .map(|arg| render_typed_constant_for_guard(&arg.value, current_module))
                .collect();
            format!("{factory}({})", args.join(", "))
        }
        Constant::Tuple { elements, type_, .. } => {
            let type_c = render_type(type_, current_module);
            let inits: Vec<String> = elements
                .iter()
                .enumerate()
                .map(|(index, element)| {
                    format!(
                        "._{index} = {}",
                        render_typed_constant_for_guard(element, current_module),
                    )
                })
                .collect();
            if inits.is_empty() {
                format!("(({type_c}){{0}})")
            } else {
                format!("(({type_c}){{ {} }})", inits.join(", "))
            }
        }
        Constant::List {
            elements,
            type_,
            tail,
            ..
        } => {
            let resolved = resolve_type(type_);
            let element = match resolved.as_ref() {
                Type::Named {
                    module,
                    name,
                    arguments,
                    ..
                } if is_prelude(module) && name == "List" => arguments.first().cloned(),
                _ => None,
            };
            let Some(element) = element else {
                return "/* TODO(target-c): guard list constant */ 0".into();
            };
            let list_name = list_struct_name(&element);
            let mut expr = match tail.as_deref() {
                Some(tail) => render_typed_constant_for_guard(tail, current_module),
                None => format!("({list_name} *)0"),
            };
            for element in elements.iter().rev() {
                let head = render_typed_constant_for_guard(element, current_module);
                expr = format!("{list_name}_cons({head}, {expr})");
            }
            expr
        }
        Constant::BitArray { segments, .. } => {
            let mut bytes = Vec::new();
            for seg in segments {
                if !try_fold_constant_bit_array_segment(seg, &mut bytes) {
                    return "/* TODO(target-c): non-constant guard bit-array */ \
                            ((gleam_bitarray_t){0})"
                        .into();
                }
            }
            if bytes.is_empty() {
                "gleam_bitarray_new((const uint8_t[]){0}, 0)".into()
            } else {
                let bytes_str = bytes
                    .iter()
                    .map(|b| format!("0x{b:02x}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let len = bytes.len();
                format!(
                    "gleam_bitarray_new((const uint8_t[]){{ {bytes_str} }}, {len})"
                )
            }
        }
        Constant::StringConcatenation { left, right, .. } => {
            if let Some(folded) = try_fold_constant_string(constant) {
                render_string_literal(&folded)
            } else {
                let l = render_typed_constant_for_guard(left, current_module);
                let r = render_typed_constant_for_guard(right, current_module);
                format!("gleam_string_concat({l}, {r})")
            }
        }
        Constant::RecordUpdate { .. }
        | Constant::Invalid { .. }
        | Constant::Todo { .. } => "/* TODO(target-c): guard constant */ 0".into(),
    }
}

fn unimplemented_expr(label: &str, type_: &Arc<Type>, current_module: &str) -> String {
    let type_c = render_type(type_, current_module);
    format!("/* TODO(target-c): {label} */ ({type_c}){{0}}")
}

// Internal helpers exposed for the test module under `c/tests.rs`.
#[cfg(test)]
pub(crate) mod test_internals {
    pub(crate) fn mangle_ident(name: &str) -> String {
        super::mangle_ident(name)
    }
    pub(crate) fn mangle_ident_unsuffixed(name: &str) -> String {
        super::mangle_ident_unsuffixed(name)
    }
    pub(crate) fn mangle_module_name(name: &str) -> String {
        super::mangle_module_name(name)
    }
    pub(crate) fn render_string_literal(value: &str) -> String {
        super::render_string_literal(value)
    }
    pub(crate) fn render_variable_reference(name: &str) -> String {
        super::render_variable_reference(name)
    }
}
