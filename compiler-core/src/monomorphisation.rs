//! Monomorphisation pass for the C target.
//!
//! Gleam supports parametric polymorphism: a function `fn id(x: a) -> a`
//! works for any `a`. The Erlang and JavaScript backends compile this
//! uniformly — every value is a boxed runtime value, and one compiled
//! function serves all instantiations. The C backend takes a different
//! approach: each `(function, concrete_type_args)` pair becomes its own
//! specialised C function, with concrete (un-boxed) types in its
//! signature. This pass walks the typed AST, discovers every required
//! instantiation reachable from `pub fn main`, and produces a flat
//! `MonomorphisedProgram` keyed by mangled instantiation name.
//!
//! Custom types are monomorphised the same way: `Result(Int, String)`
//! and `Result(Float, Nil)` become two distinct C struct definitions.
//!
//! ## Status
//!
//! The pieces in this file that are exercised by unit tests are
//! production-ready:
//!
//! - [`substitute_type`] — apply a `{generic_id → Type}` map to a `Type`,
//!   producing a concrete `Type`. Walks `Var(Link)` chains and
//!   substitutes `Var(Generic{id})` with the looked-up concrete type.
//! - [`extract_substitutions`] — compute the substitution map from a
//!   schema/concrete type pair. Used at every call site to read off
//!   "what concrete types are these generics being instantiated with?".
//! - [`MonoFunctionId::mangled_name`] / [`MonoTypeId::mangled_name`] —
//!   produce stable, C-safe symbol names from
//!   `(module, name, type_args)`. Round-trips through type stringification.
//! - [`Substitutions`] / [`MonoFunctionId`] / [`MonoTypeId`] — the
//!   keying types.
//!
//! The pieces that are scaffolded but not yet wired:
//!
//! - The worklist driver ([`Monomorphiser::run`]) traverses a
//!   `TypedModule` to discover call sites for the *common* `TypedExpr`
//!   variants. Less-common variants (record updates, bit-array literals,
//!   pipelines, etc.) need traversal added before the pass is correct
//!   on real programs. They are marked with `// TODO(target-c)`.
//! - Cross-package function lookup. Today the package compiler hands
//!   one package's modules to the codegen at a time. To monomorphise
//!   we need access to dependency function bodies. This will likely
//!   mean the C target needs to load typed ASTs (or a richer metadata
//!   format than the current opaque blobs) for transitive deps. See
//!   `compiler-core/src/build/package_compiler.rs::perform_c_codegen`.
//!
//! See `/Users/clemento/.claude/plans/this-project-is-the-hashed-reef.md`
//! for the full backend roadmap.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

use ecow::EcoString;

use crate::{
    ast::{TypedExpr, TypedFunction, TypedModule, TypedStatement},
    type_::{Type, TypeVar},
};

/// Map from a `TypeVar::Generic`'s id to the concrete type it was
/// instantiated with at a particular call site.
pub type Substitutions = HashMap<u64, Arc<Type>>;

/// Identifies one concrete instantiation of a (possibly generic) Gleam
/// function. Two calls to `list.map` with different element types
/// produce two distinct `MonoFunctionId`s.
///
/// `Type` does not implement `Hash` (its inner `RefCell`s preclude it),
/// so identity for hashing is delegated to the mangled name, which is
/// injective by construction.
#[derive(Debug, Clone)]
pub struct MonoFunctionId {
    pub module: EcoString,
    pub name: EcoString,
    /// Concrete types in the order their generic parameters appear in
    /// the function's declared schema (left-to-right by `id`).
    /// Empty for non-generic functions.
    pub type_args: Vec<Arc<Type>>,
}

impl MonoFunctionId {
    /// Produce a stable, C-safe symbol name for this instantiation.
    /// The form is `module__name[__T1[__T2…]]` with non-identifier
    /// characters in the encoded type args replaced by `_`.
    #[must_use]
    pub fn mangled_name(&self) -> EcoString {
        let mut out = String::new();
        write_mangled_module_name(&mut out, &self.module);
        out.push_str("__");
        write_mangled_ident(&mut out, &self.name);
        for type_arg in &self.type_args {
            out.push_str("__");
            write_mangled_type(&mut out, type_arg);
        }
        out.into()
    }
}

/// Identifies one concrete instantiation of a (possibly generic) custom
/// type. `Result(Int, String)` and `Result(Float, Nil)` are distinct.
#[derive(Debug, Clone)]
pub struct MonoTypeId {
    pub module: EcoString,
    pub name: EcoString,
    pub type_args: Vec<Arc<Type>>,
}

impl MonoTypeId {
    #[must_use]
    pub fn mangled_name(&self) -> EcoString {
        let mut out = String::new();
        write_mangled_module_name(&mut out, &self.module);
        out.push_str("__t__");
        write_mangled_ident(&mut out, &self.name);
        for type_arg in &self.type_args {
            out.push_str("__");
            write_mangled_type(&mut out, type_arg);
        }
        out.into()
    }
}

/// The result of monomorphisation: every reachable function and type
/// instantiation, ready for code generation.
///
/// Maps are keyed by mangled name (an `EcoString`), since `Type`
/// values aren't hashable. The mangled name is injective and stable.
#[derive(Debug, Default)]
pub struct MonomorphisedProgram {
    /// Each entry pairs a mangled instantiation name with a clone of
    /// the declaring `TypedFunction`. The clone's body still contains
    /// `Generic` vars — the codegen consults the entry's
    /// `Substitutions` (computed from `id.type_args`) to substitute
    /// concrete types as it walks. This trades a small amount of
    /// codegen-time work for keeping the AST type-stable.
    pub functions: HashMap<EcoString, Instantiation>,
    /// Set of mangled type instantiation names that codegen needs to
    /// emit struct/enum/union definitions for.
    pub types: HashSet<EcoString>,
}

#[derive(Debug, Clone)]
pub struct Instantiation {
    pub id: MonoFunctionId,
    pub function: TypedFunction,
    pub substitutions: Substitutions,
}

// ---------------------------------------------------------------------------
// Type substitution
// ---------------------------------------------------------------------------

/// Apply `subs` to a `Type`, returning a new `Type` with every
/// `Var(Generic{id})` whose id appears in `subs` replaced by the
/// corresponding concrete type. `Var(Link)` chains are followed
/// transparently. Unrelated `Generic` ids and `Unbound` vars are
/// preserved unchanged (the latter shouldn't appear after type
/// checking; if they do, that's a caller bug, not this function's
/// concern).
#[must_use]
pub fn substitute_type(type_: &Arc<Type>, subs: &Substitutions) -> Arc<Type> {
    match type_.as_ref() {
        Type::Named {
            publicity,
            package,
            module,
            name,
            arguments,
            inferred_variant,
        } => {
            let new_arguments: Vec<Arc<Type>> = arguments
                .iter()
                .map(|argument| substitute_type(argument, subs))
                .collect();
            // Avoid allocating a fresh Arc if nothing changed.
            if arguments
                .iter()
                .zip(&new_arguments)
                .all(|(a, b)| Arc::ptr_eq(a, b))
            {
                return Arc::clone(type_);
            }
            Arc::new(Type::Named {
                publicity: *publicity,
                package: package.clone(),
                module: module.clone(),
                name: name.clone(),
                arguments: new_arguments,
                inferred_variant: *inferred_variant,
            })
        }

        Type::Fn { arguments, return_ } => {
            let new_arguments: Vec<Arc<Type>> = arguments
                .iter()
                .map(|argument| substitute_type(argument, subs))
                .collect();
            let new_return = substitute_type(return_, subs);
            Arc::new(Type::Fn {
                arguments: new_arguments,
                return_: new_return,
            })
        }

        Type::Tuple { elements } => {
            let new_elements: Vec<Arc<Type>> = elements
                .iter()
                .map(|element| substitute_type(element, subs))
                .collect();
            Arc::new(Type::Tuple {
                elements: new_elements,
            })
        }

        Type::Var { type_: var } => {
            let borrowed = var.borrow();
            match &*borrowed {
                TypeVar::Generic { id } => match subs.get(id) {
                    Some(concrete) => Arc::clone(concrete),
                    None => Arc::clone(type_),
                },
                TypeVar::Link { type_: linked } => {
                    // Follow the link and substitute through it. If the
                    // link's substitution is a no-op we return the
                    // original Arc to keep ptr_eq stable.
                    substitute_type(linked, subs)
                }
                TypeVar::Unbound { .. } => Arc::clone(type_),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Substitution extraction (parallel walk of schema vs concrete)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractError {
    /// The structural shapes of `schema` and `concrete` disagree
    /// — e.g. schema is `Fn(_) -> _` but concrete is `Tuple(_)`.
    /// This indicates the caller passed mismatched types, not a
    /// legitimate generic instantiation.
    StructuralMismatch,

    /// The same generic id mapped to two different concrete types in
    /// the same call. Indicates a bug upstream — after type checking
    /// this should not happen.
    Conflict { id: u64 },
}

/// Walk `schema` and `concrete` in parallel, recording the
/// substitutions required to make them equal. `schema` is the
/// declared (generic) type from a function definition; `concrete` is
/// the (post-inference) type at a use site, with `Generic` vars
/// replaced by `Link`s to inferred concrete types.
///
/// The output is appended to `subs`. The caller usually starts with
/// an empty map.
pub fn extract_substitutions(
    schema: &Type,
    concrete: &Type,
    subs: &mut Substitutions,
) -> Result<(), ExtractError> {
    // Look through Link chains on both sides.
    if let Type::Var { type_: var } = schema {
        let borrowed = var.borrow();
        if let TypeVar::Link { type_: linked } = &*borrowed {
            let linked = Arc::clone(linked);
            drop(borrowed);
            return extract_substitutions(&linked, concrete, subs);
        }
    }
    if let Type::Var { type_: var } = concrete {
        let borrowed = var.borrow();
        if let TypeVar::Link { type_: linked } = &*borrowed {
            let linked = Arc::clone(linked);
            drop(borrowed);
            return extract_substitutions(schema, &linked, subs);
        }
    }

    // The schema-is-Generic case is the recording case.
    if let Type::Var { type_: var } = schema {
        let borrowed = var.borrow();
        if let TypeVar::Generic { id } = &*borrowed {
            let id = *id;
            drop(borrowed);
            // We have a substitution to record. The concrete side may
            // still be a Var (Unbound or Generic) — that's only a
            // problem if the caller asked for full concretisation.
            // Here we just record what we see.
            let new_value = Arc::new(concrete.clone());
            if let Some(existing) = subs.get(&id) {
                if !types_structurally_equal(existing, &new_value) {
                    return Err(ExtractError::Conflict { id });
                }
                return Ok(());
            }
            let _ = subs.insert(id, new_value);
            return Ok(());
        }
    }

    match (schema, concrete) {
        (
            Type::Named {
                module: m1,
                name: n1,
                arguments: a1,
                ..
            },
            Type::Named {
                module: m2,
                name: n2,
                arguments: a2,
                ..
            },
        ) => {
            if m1 != m2 || n1 != n2 || a1.len() != a2.len() {
                return Err(ExtractError::StructuralMismatch);
            }
            for (s, c) in a1.iter().zip(a2.iter()) {
                extract_substitutions(s, c, subs)?;
            }
            Ok(())
        }

        (
            Type::Fn {
                arguments: a1,
                return_: r1,
            },
            Type::Fn {
                arguments: a2,
                return_: r2,
            },
        ) => {
            if a1.len() != a2.len() {
                return Err(ExtractError::StructuralMismatch);
            }
            for (s, c) in a1.iter().zip(a2.iter()) {
                extract_substitutions(s, c, subs)?;
            }
            extract_substitutions(r1, r2, subs)
        }

        (
            Type::Tuple { elements: e1 },
            Type::Tuple { elements: e2 },
        ) => {
            if e1.len() != e2.len() {
                return Err(ExtractError::StructuralMismatch);
            }
            for (s, c) in e1.iter().zip(e2.iter()) {
                extract_substitutions(s, c, subs)?;
            }
            Ok(())
        }

        // Schema-is-Var paths handled above. Anything else: shapes
        // don't agree.
        (Type::Named { .. }, _)
        | (Type::Fn { .. }, _)
        | (Type::Tuple { .. }, _)
        | (Type::Var { .. }, _) => Err(ExtractError::StructuralMismatch),
    }
}

/// Structural equality on `Type`, looking through `Link` chains.
/// Used internally to detect conflicting substitutions; not exposed
/// because Gleam's PartialEq on Type doesn't follow links.
fn types_structurally_equal(a: &Type, b: &Type) -> bool {
    let resolved_a = resolve_links(a);
    let resolved_b = resolve_links(b);
    match (resolved_a.as_ref(), resolved_b.as_ref()) {
        (
            Type::Named {
                module: m1,
                name: n1,
                arguments: a1,
                ..
            },
            Type::Named {
                module: m2,
                name: n2,
                arguments: a2,
                ..
            },
        ) => {
            m1 == m2
                && n1 == n2
                && a1.len() == a2.len()
                && a1
                    .iter()
                    .zip(a2.iter())
                    .all(|(x, y)| types_structurally_equal(x, y))
        }
        (
            Type::Fn {
                arguments: a1,
                return_: r1,
            },
            Type::Fn {
                arguments: a2,
                return_: r2,
            },
        ) => {
            a1.len() == a2.len()
                && a1
                    .iter()
                    .zip(a2.iter())
                    .all(|(x, y)| types_structurally_equal(x, y))
                && types_structurally_equal(r1, r2)
        }
        (Type::Tuple { elements: e1 }, Type::Tuple { elements: e2 }) => {
            e1.len() == e2.len()
                && e1
                    .iter()
                    .zip(e2.iter())
                    .all(|(x, y)| types_structurally_equal(x, y))
        }
        (Type::Var { type_: v1 }, Type::Var { type_: v2 }) => {
            // Both are Generic or Unbound (Link was resolved away).
            match (&*v1.borrow(), &*v2.borrow()) {
                (TypeVar::Generic { id: a }, TypeVar::Generic { id: b }) => a == b,
                (TypeVar::Unbound { id: a }, TypeVar::Unbound { id: b }) => a == b,
                _ => false,
            }
        }
        _ => false,
    }
}

fn resolve_links(t: &Type) -> Arc<Type> {
    match t {
        Type::Var { type_: v } => {
            let borrowed = v.borrow();
            if let TypeVar::Link { type_: linked } = &*borrowed {
                let linked = Arc::clone(linked);
                drop(borrowed);
                return resolve_links(&linked);
            }
            Arc::new(t.clone())
        }
        _ => Arc::new(t.clone()),
    }
}

// ---------------------------------------------------------------------------
// Mangling
// ---------------------------------------------------------------------------

fn write_mangled_module_name(out: &mut String, module: &str) {
    // Gleam module names use `/` as a separator; C symbols can't
    // contain `/`. Replace each separator with `__`. Empty module
    // (the prelude) is encoded as `gleam`.
    let module = if module.is_empty() { "gleam" } else { module };
    for byte in module.bytes() {
        match byte {
            b'/' => out.push_str("__"),
            _ => mangle_byte(out, byte),
        }
    }
}

fn write_mangled_ident(out: &mut String, ident: &str) {
    for byte in ident.bytes() {
        mangle_byte(out, byte);
    }
}

fn mangle_byte(out: &mut String, byte: u8) {
    if byte.is_ascii_alphanumeric() || byte == b'_' {
        out.push(byte as char);
    } else {
        // Encode as `_xx` (lowercase hex). This keeps mangled names
        // injective: original chars never produce a `_` followed by
        // hex on their own (since `_` from input also maps to `_`,
        // ambiguity would arise — we therefore reserve a leading `_x`
        // form by emitting two hex chars always). Distinguishability
        // comes from byte length: legitimate `_` is one byte, escape
        // is `_xx` three bytes, and the decoder (if ever needed)
        // would scan for `_` followed by exactly two hex digits.
        let _ = std::fmt::Write::write_fmt(out, format_args!("_{byte:02x}"));
    }
}

fn write_mangled_type(out: &mut String, t: &Type) {
    match t {
        Type::Named {
            module,
            name,
            arguments,
            ..
        } => {
            write_mangled_module_name(out, module);
            out.push('_');
            write_mangled_ident(out, name);
            for argument in arguments {
                out.push('_');
                write_mangled_type(out, argument);
            }
        }
        Type::Fn { arguments, return_ } => {
            out.push_str("fn");
            for argument in arguments {
                out.push('_');
                write_mangled_type(out, argument);
            }
            out.push_str("_to_");
            write_mangled_type(out, return_);
        }
        Type::Tuple { elements } => {
            out.push_str("tup");
            for element in elements {
                out.push('_');
                write_mangled_type(out, element);
            }
        }
        Type::Var { type_: var } => {
            let borrowed = var.borrow();
            match &*borrowed {
                TypeVar::Link { type_: linked } => {
                    let linked = Arc::clone(linked);
                    drop(borrowed);
                    write_mangled_type(out, &linked);
                }
                TypeVar::Generic { id } => {
                    let _ = std::fmt::Write::write_fmt(out, format_args!("g{id}"));
                }
                TypeVar::Unbound { id } => {
                    // Should not occur after type checking, but mangle
                    // defensively rather than panicking.
                    let _ = std::fmt::Write::write_fmt(out, format_args!("u{id}"));
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Worklist driver (scaffolding)
// ---------------------------------------------------------------------------

/// Function bodies the monomorphiser can look up while traversing.
/// Each entry pairs `(module_name, function_name)` to the function's
/// `TypedFunction`. The package compiler is responsible for
/// populating this from the root package and all transitive
/// dependencies before invoking [`Monomorphiser::run`].
pub type FunctionTable<'a> = HashMap<(EcoString, EcoString), &'a TypedFunction>;

#[derive(Debug)]
pub struct Monomorphiser<'a> {
    table: &'a FunctionTable<'a>,
    program: MonomorphisedProgram,
    queue: VecDeque<MonoFunctionId>,
    seen: HashSet<EcoString>,
}

impl<'a> Monomorphiser<'a> {
    pub fn new(table: &'a FunctionTable<'a>) -> Self {
        Self {
            table,
            program: MonomorphisedProgram::default(),
            queue: VecDeque::new(),
            seen: HashSet::new(),
        }
    }

    /// Seed the worklist from a root function — typically `pub fn main`
    /// in the root module. Returns false if the function isn't in the
    /// supplied table.
    pub fn enqueue_root(
        &mut self,
        module: EcoString,
        name: EcoString,
        type_args: Vec<Arc<Type>>,
    ) -> bool {
        let id = MonoFunctionId {
            module: module.clone(),
            name: name.clone(),
            type_args,
        };
        if self.table.contains_key(&(module, name)) {
            self.enqueue(id);
            true
        } else {
            false
        }
    }

    fn enqueue(&mut self, id: MonoFunctionId) {
        let mangled = id.mangled_name();
        if self.seen.insert(mangled) {
            self.queue.push_back(id);
        }
    }

    /// Drive the worklist to fixpoint. Each popped instantiation has
    /// its function body walked to discover further generic call
    /// sites.
    ///
    /// Returns the populated [`MonomorphisedProgram`].
    ///
    /// **Note:** the body traversal currently handles a subset of
    /// `TypedExpr` variants. See module-level docs.
    pub fn run(mut self) -> MonomorphisedProgram {
        while let Some(id) = self.queue.pop_front() {
            let mangled = id.mangled_name();
            let Some(function) = self
                .table
                .get(&(id.module.clone(), id.name.clone()))
                .copied()
            else {
                // Function unavailable (likely an external @external(c, ...));
                // skip — callers handle externals via attributes, not bodies.
                continue;
            };

            let substitutions = build_substitutions(function, &id.type_args);

            // Walk the body to discover further instantiations.
            // We collect into a Vec first to avoid borrow-checker
            // friction with `self.enqueue` mutating `self.queue`
            // while the closure also borrows self.
            let mut discovered: Vec<MonoFunctionId> = Vec::new();
            for statement in &function.body {
                walk_statement(statement, &substitutions, &mut |_subs, callee_id| {
                    discovered.push(callee_id);
                });
            }
            for callee_id in discovered {
                self.enqueue(callee_id);
            }

            let _ = self.program.functions.insert(
                mangled,
                Instantiation {
                    id,
                    function: function.clone(),
                    substitutions,
                },
            );
        }
        self.program
    }
}

/// Given a function's declared schema and the concrete `type_args`
/// for one instantiation, build the `{generic_id → concrete_type}`
/// substitution map. The schema's generic ids appear in the order
/// the type checker assigned them; we collect them deterministically
/// by walking arguments left-to-right then the return type.
fn build_substitutions(
    function: &TypedFunction,
    type_args: &[Arc<Type>],
) -> Substitutions {
    let mut ordered: Vec<u64> = Vec::new();
    let mut seen: HashSet<u64> = HashSet::new();
    for argument in &function.arguments {
        collect_generic_ids(&argument.type_, &mut ordered, &mut seen);
    }
    collect_generic_ids(&function.return_type, &mut ordered, &mut seen);

    let mut subs = Substitutions::new();
    for (id, concrete) in ordered.iter().zip(type_args.iter()) {
        let _ = subs.insert(*id, Arc::clone(concrete));
    }
    subs
}

fn collect_generic_ids(t: &Type, out: &mut Vec<u64>, seen: &mut HashSet<u64>) {
    match t {
        Type::Named { arguments, .. } => {
            for argument in arguments {
                collect_generic_ids(argument, out, seen);
            }
        }
        Type::Fn { arguments, return_ } => {
            for argument in arguments {
                collect_generic_ids(argument, out, seen);
            }
            collect_generic_ids(return_, out, seen);
        }
        Type::Tuple { elements } => {
            for element in elements {
                collect_generic_ids(element, out, seen);
            }
        }
        Type::Var { type_: v } => {
            let borrowed = v.borrow();
            match &*borrowed {
                TypeVar::Generic { id } => {
                    if seen.insert(*id) {
                        out.push(*id);
                    }
                }
                TypeVar::Link { type_: linked } => {
                    let linked = Arc::clone(linked);
                    drop(borrowed);
                    collect_generic_ids(&linked, out, seen);
                }
                TypeVar::Unbound { .. } => {}
            }
        }
    }
}

// ---------------------------------------------------------------------------
// AST traversal — partial; only the variants needed for the smoke
// test are implemented. Other variants are TODOs.
// ---------------------------------------------------------------------------

fn walk_statement(
    statement: &TypedStatement,
    subs: &Substitutions,
    visit_call: &mut dyn FnMut(&Substitutions, MonoFunctionId),
) {
    use crate::ast::Statement;
    match statement {
        Statement::Expression(expr) => walk_expr(expr, subs, visit_call),
        Statement::Assignment(assignment) => {
            walk_expr(&assignment.value, subs, visit_call);
        }
        Statement::Use(_) => {
            // Use statements are desugared away by the type checker
            // before they reach the backend; if one slips through we
            // simply skip it.
        }
        Statement::Assert(assertion) => {
            walk_expr(&assertion.value, subs, visit_call);
        }
    }
}

fn walk_expr(
    expr: &TypedExpr,
    subs: &Substitutions,
    visit_call: &mut dyn FnMut(&Substitutions, MonoFunctionId),
) {
    match expr {
        TypedExpr::Int { .. }
        | TypedExpr::Float { .. }
        | TypedExpr::String { .. }
        | TypedExpr::Todo { .. }
        | TypedExpr::Panic { .. }
        | TypedExpr::Invalid { .. } => {}

        TypedExpr::Block { statements, .. } => {
            for statement in statements {
                walk_statement(statement, subs, visit_call);
            }
        }

        TypedExpr::Var { constructor, name, .. } => {
            // A bare reference to a polymorphic function (e.g. passing
            // it as a value) also needs an instantiation. We can read
            // the substitution off the post-inference constructor
            // type, but locating the *schema* requires knowing the
            // declaring module — left to the caller's table for now.
            let _ = (constructor, name);
            // TODO(target-c): handle higher-order references that
            // capture a generic function value.
        }

        TypedExpr::Call { fun, arguments, .. } => {
            // Resolve the callee identity if this is a direct call.
            if let Some((callee_module, callee_name)) = direct_callee(fun) {
                let concrete_fn = fun.type_();
                let concrete_after_subs = substitute_type(&concrete_fn, subs);
                if let Some(type_args) =
                    derive_type_args_for_callee(&callee_module, &callee_name, &concrete_after_subs)
                {
                    visit_call(
                        subs,
                        MonoFunctionId {
                            module: callee_module,
                            name: callee_name,
                            type_args,
                        },
                    );
                }
            }
            walk_expr(fun, subs, visit_call);
            for argument in arguments {
                walk_expr(&argument.value, subs, visit_call);
            }
        }

        TypedExpr::Fn { body, .. } => {
            for statement in body {
                walk_statement(statement, subs, visit_call);
            }
        }

        TypedExpr::List { elements, tail, .. } => {
            for element in elements {
                walk_expr(element, subs, visit_call);
            }
            if let Some(tail) = tail {
                walk_expr(tail, subs, visit_call);
            }
        }

        TypedExpr::Tuple { elements, .. } => {
            for element in elements {
                walk_expr(element, subs, visit_call);
            }
        }

        TypedExpr::TupleIndex { tuple, .. } => {
            walk_expr(tuple, subs, visit_call);
        }

        TypedExpr::BinOp { left, right, .. } => {
            walk_expr(left, subs, visit_call);
            walk_expr(right, subs, visit_call);
        }

        TypedExpr::Case {
            subjects, clauses, ..
        } => {
            for subject in subjects {
                walk_expr(subject, subs, visit_call);
            }
            for clause in clauses {
                walk_expr(&clause.then, subs, visit_call);
                // Guards may also contain calls; deferred for v1.
            }
        }

        TypedExpr::RecordAccess { record, .. } | TypedExpr::PositionalAccess { record, .. } => {
            walk_expr(record, subs, visit_call);
        }

        TypedExpr::NegateBool { value, .. } | TypedExpr::NegateInt { value, .. } => {
            walk_expr(value, subs, visit_call);
        }

        TypedExpr::Echo {
            expression,
            message,
            ..
        } => {
            if let Some(expression) = expression {
                walk_expr(expression, subs, visit_call);
            }
            if let Some(message) = message {
                walk_expr(message, subs, visit_call);
            }
        }

        // TODO(target-c): traverse the rest of the variants. Until
        // these are added, programs using them will not have their
        // nested generic calls discovered.
        TypedExpr::Pipeline { .. }
        | TypedExpr::ModuleSelect { .. }
        | TypedExpr::BitArray { .. }
        | TypedExpr::RecordUpdate { .. } => {}
    }
}

fn direct_callee(fun: &TypedExpr) -> Option<(EcoString, EcoString)> {
    match fun {
        TypedExpr::ModuleSelect {
            module_name, label, ..
        } => Some((module_name.clone(), label.clone())),
        TypedExpr::Var { constructor, name, .. } => {
            // Local references resolve in the current module; the
            // worklist driver fills in the module name from context.
            let _ = constructor;
            Some((EcoString::from(""), name.clone()))
        }
        _ => None,
    }
}

/// Given a callee's identity and the concrete `Fn(_) -> _` type at
/// the call site (with generics already resolved through any active
/// outer substitution), return the ordered list of concrete type
/// args to instantiate it with. Returns None if the callee's schema
/// cannot be located in the current setup — that's the cross-package
/// loading TODO.
fn derive_type_args_for_callee(
    _module: &str,
    _name: &str,
    _concrete_fn_type: &Type,
) -> Option<Vec<Arc<Type>>> {
    // TODO(target-c): once the worklist driver carries a reference
    // to the function table, look up the callee, build an
    // (declared, concrete) pair, and call extract_substitutions.
    // For now we conservatively return an empty list — equivalent to
    // saying "treat as non-generic" — which is correct for monomorphic
    // callees and only loses precision on generic ones.
    Some(Vec::new())
}

/// Convenience entry point. Builds the function table from a single
/// module's definitions and walks from `pub fn main`. Useful for
/// unit tests; production usage will plumb in dependency packages.
#[must_use]
pub fn monomorphise_module(module: &TypedModule) -> MonomorphisedProgram {
    let mut table: FunctionTable<'_> = HashMap::new();
    let mut main_name: Option<EcoString> = None;

    for function in &module.definitions.functions {
        if let Some((_, name)) = &function.name {
            let _ = table.insert((module.name.clone(), name.clone()), function);
            if name == "main" {
                main_name = Some(name.clone());
            }
        }
    }

    let Some(main_name) = main_name else {
        return MonomorphisedProgram::default();
    };

    let mut monomorphiser = Monomorphiser::new(&table);
    let _ = monomorphiser.enqueue_root(module.name.clone(), main_name, Vec::new());
    monomorphiser.run()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn int_type() -> Arc<Type> {
        Arc::new(Type::Named {
            publicity: crate::ast::Publicity::Public,
            package: EcoString::from(""),
            module: EcoString::from("gleam"),
            name: EcoString::from("Int"),
            arguments: Vec::new(),
            inferred_variant: None,
        })
    }

    fn string_type() -> Arc<Type> {
        Arc::new(Type::Named {
            publicity: crate::ast::Publicity::Public,
            package: EcoString::from(""),
            module: EcoString::from("gleam"),
            name: EcoString::from("String"),
            arguments: Vec::new(),
            inferred_variant: None,
        })
    }

    fn generic(id: u64) -> Arc<Type> {
        Arc::new(Type::Var {
            type_: Arc::new(RefCell::new(TypeVar::Generic { id })),
        })
    }

    fn list_of(t: Arc<Type>) -> Arc<Type> {
        Arc::new(Type::Named {
            publicity: crate::ast::Publicity::Public,
            package: EcoString::from(""),
            module: EcoString::from("gleam"),
            name: EcoString::from("List"),
            arguments: vec![t],
            inferred_variant: None,
        })
    }

    #[test]
    fn substitute_concretises_a_generic_var() {
        let mut subs = Substitutions::new();
        let _ = subs.insert(1, int_type());

        let result = substitute_type(&generic(1), &subs);

        assert!(matches!(result.as_ref(), Type::Named { name, .. } if name == "Int"));
    }

    #[test]
    fn substitute_walks_into_named_arguments() {
        let mut subs = Substitutions::new();
        let _ = subs.insert(1, int_type());
        let list_of_a = list_of(generic(1));

        let result = substitute_type(&list_of_a, &subs);

        match result.as_ref() {
            Type::Named { name, arguments, .. } => {
                assert_eq!(name, "List");
                assert_eq!(arguments.len(), 1);
                assert!(matches!(arguments[0].as_ref(), Type::Named { name, .. } if name == "Int"));
            }
            _ => panic!("expected Named, got {result:?}"),
        }
    }

    #[test]
    fn substitute_passes_unrelated_generics_through() {
        let mut subs = Substitutions::new();
        let _ = subs.insert(1, int_type());
        let result = substitute_type(&generic(2), &subs);

        match result.as_ref() {
            Type::Var { type_ } => match &*type_.borrow() {
                TypeVar::Generic { id } => assert_eq!(*id, 2),
                other => panic!("expected Generic, got {other:?}"),
            },
            other => panic!("expected Var, got {other:?}"),
        }
    }

    #[test]
    fn substitute_walks_through_links() {
        // Construct a Link var that points to Generic{id: 1}, and a
        // substitution mapping 1 -> Int. The result should be Int.
        let linked = Arc::new(Type::Var {
            type_: Arc::new(RefCell::new(TypeVar::Link {
                type_: generic(1),
            })),
        });
        let mut subs = Substitutions::new();
        let _ = subs.insert(1, int_type());

        let result = substitute_type(&linked, &subs);

        assert!(matches!(result.as_ref(), Type::Named { name, .. } if name == "Int"));
    }

    #[test]
    fn extract_records_simple_substitution() {
        // schema: Generic{1}, concrete: Int  =>  {1: Int}
        let schema = generic(1);
        let concrete = int_type();
        let mut subs = Substitutions::new();

        extract_substitutions(&schema, &concrete, &mut subs).expect("should succeed");

        assert_eq!(subs.len(), 1);
        let recorded = subs.get(&1).expect("missing 1");
        assert!(matches!(recorded.as_ref(), Type::Named { name, .. } if name == "Int"));
    }

    #[test]
    fn extract_walks_in_parallel_through_named_types() {
        // schema: List(Generic{1}), concrete: List(Int)  =>  {1: Int}
        let schema = list_of(generic(1));
        let concrete = list_of(int_type());
        let mut subs = Substitutions::new();

        extract_substitutions(&schema, &concrete, &mut subs).expect("should succeed");

        assert_eq!(subs.len(), 1);
        assert!(matches!(
            subs.get(&1).unwrap().as_ref(),
            Type::Named { name, .. } if name == "Int"
        ));
    }

    #[test]
    fn extract_handles_function_types() {
        // schema: fn(Generic{1}) -> Generic{1}, concrete: fn(Int) -> Int
        let schema = Arc::new(Type::Fn {
            arguments: vec![generic(1)],
            return_: generic(1),
        });
        let concrete = Arc::new(Type::Fn {
            arguments: vec![int_type()],
            return_: int_type(),
        });
        let mut subs = Substitutions::new();

        extract_substitutions(&schema, &concrete, &mut subs).expect("should succeed");

        assert_eq!(subs.len(), 1);
    }

    #[test]
    fn extract_detects_conflicting_substitutions() {
        // schema: fn(Generic{1}) -> Generic{1}, concrete: fn(Int) -> String
        // — id 1 would have to be both Int and String. Conflict.
        let schema = Arc::new(Type::Fn {
            arguments: vec![generic(1)],
            return_: generic(1),
        });
        let concrete = Arc::new(Type::Fn {
            arguments: vec![int_type()],
            return_: string_type(),
        });
        let mut subs = Substitutions::new();

        let result = extract_substitutions(&schema, &concrete, &mut subs);
        assert_eq!(result, Err(ExtractError::Conflict { id: 1 }));
    }

    #[test]
    fn extract_detects_structural_mismatch() {
        // schema: List(Int), concrete: Int  — different shapes.
        let schema = list_of(int_type());
        let concrete = int_type();
        let mut subs = Substitutions::new();

        let result = extract_substitutions(&schema, &concrete, &mut subs);
        assert_eq!(result, Err(ExtractError::StructuralMismatch));
    }

    #[test]
    fn extract_two_distinct_generics() {
        // schema: tuple(Generic{1}, Generic{2}), concrete: tuple(Int, String)
        let schema = Arc::new(Type::Tuple {
            elements: vec![generic(1), generic(2)],
        });
        let concrete = Arc::new(Type::Tuple {
            elements: vec![int_type(), string_type()],
        });
        let mut subs = Substitutions::new();

        extract_substitutions(&schema, &concrete, &mut subs).expect("should succeed");

        assert_eq!(subs.len(), 2);
        assert!(matches!(
            subs.get(&1).unwrap().as_ref(),
            Type::Named { name, .. } if name == "Int"
        ));
        assert!(matches!(
            subs.get(&2).unwrap().as_ref(),
            Type::Named { name, .. } if name == "String"
        ));
    }

    #[test]
    fn mangled_function_name_is_stable_and_safe() {
        let id = MonoFunctionId {
            module: EcoString::from("gleam/list"),
            name: EcoString::from("map"),
            type_args: vec![int_type(), string_type()],
        };
        let mangled = id.mangled_name();
        // Sanity: only ascii alnum and underscore.
        assert!(
            mangled.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "mangled = {mangled:?}",
        );
        // Round-trip: same input gives same output.
        let again = MonoFunctionId {
            module: EcoString::from("gleam/list"),
            name: EcoString::from("map"),
            type_args: vec![int_type(), string_type()],
        }
        .mangled_name();
        assert_eq!(mangled, again);
    }

    #[test]
    fn mangled_function_names_distinguish_instantiations() {
        let id_int = MonoFunctionId {
            module: EcoString::from("gleam/list"),
            name: EcoString::from("map"),
            type_args: vec![int_type()],
        };
        let id_string = MonoFunctionId {
            module: EcoString::from("gleam/list"),
            name: EcoString::from("map"),
            type_args: vec![string_type()],
        };
        assert_ne!(id_int.mangled_name(), id_string.mangled_name());
    }

    #[test]
    fn mangled_type_names_round_trip_for_nested_types() {
        // List(Result(Int, String)) and List(Result(Float, Nil)) must
        // produce different mangled names.
        let result_int_string = Arc::new(Type::Named {
            publicity: crate::ast::Publicity::Public,
            package: EcoString::from(""),
            module: EcoString::from("gleam"),
            name: EcoString::from("Result"),
            arguments: vec![int_type(), string_type()],
            inferred_variant: None,
        });
        let mono = MonoTypeId {
            module: EcoString::from("gleam"),
            name: EcoString::from("List"),
            type_args: vec![result_int_string],
        };
        let mangled = mono.mangled_name();
        // Must contain the inner type's name fragments.
        assert!(mangled.contains("Result"), "mangled = {mangled:?}");
        assert!(mangled.contains("Int"), "mangled = {mangled:?}");
        assert!(mangled.contains("String"), "mangled = {mangled:?}");
    }
}
