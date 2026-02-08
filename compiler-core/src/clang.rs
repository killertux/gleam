use std::{borrow::Cow, sync::Arc};

use camino::Utf8Path;
use ecow::{EcoString, eco_format};
use itertools::Itertools;

use crate::{
    ast::{
        Constant, Function, ModuleConstant, RecordConstructor, TypedConstant, TypedCustomType,
        TypedExpr, TypedModule, TypedModuleConstant,
    },
    build::package_compiler::StdlibPackage,
    docvec,
    line_numbers::LineNumbers,
    pretty::{Document, Documentable, nil},
    type_::Type,
};

pub const PRELUDE_H: &str = include_str!("../templates/clang/prelude.h");
pub const PRELUDE_C: &str = include_str!("../templates/clang/prelude.c");

#[derive(Debug)]
pub struct ModuleConfig<'a> {
    pub module: &'a TypedModule,
    pub line_numbers: &'a LineNumbers,
    pub src: &'a EcoString,
    pub stdlib_package: StdlibPackage,
    pub path: &'a Utf8Path,
    pub project_root: &'a Utf8Path,
}

#[derive(Debug)]
pub struct Generator<'a> {
    config: ModuleConfig<'a>,
}

impl<'a> Generator<'a> {
    pub fn new(config: ModuleConfig<'a>) -> Self {
        Self { config }
    }

    pub fn compile(&mut self) -> (Document<'a>, Document<'a>) {
        let (header, implementation) = self.definitions();

        (header, implementation)
    }

    fn definitions(&mut self) -> (Document<'a>, Document<'a>) {
        let mut module_name = self.config.module.name.to_uppercase().replace("/", "_");
        module_name.push_str("_H");
        let ifndef = eco_format!("#ifndef {}", module_name);
        let define = eco_format!("#define {}", module_name);
        let include_prelude = eco_format!("#include \"prelude.h\"");
        let mut header = docvec![
            ifndef,
            Document::Line(1),
            define,
            Document::Line(1),
            include_prelude,
            Document::Line(1)
        ];
        let header_file = self.config.module.name.clone() + ".h";
        let import = eco_format!("#include \"{}\"", header_file);
        let mut implementation = docvec![import, Document::Line(1)];

        for custom_type in &self.config.module.definitions.custom_types {
            (header, implementation) = self.module_custom_type(header, implementation, custom_type)
        }
        for constant in &self.config.module.definitions.constants {
            (header, implementation) = self.module_constant(header, implementation, constant)
        }
        for function in &self.config.module.definitions.functions {
            (header, implementation) = self.module_function(header, implementation, function)
        }

        (
            header.append(docvec![Document::Line(1), "#endif"]),
            implementation,
        )
    }

    fn module_constant(
        &self,
        mut header: Document<'a>,
        mut implementation: Document<'a>,
        constant: &'a ModuleConstant<Arc<Type>, EcoString>,
    ) -> (Document<'a>, Document<'a>) {
        let TypedModuleConstant {
            documentation,
            location,
            publicity,
            name,
            value,
            ..
        } = constant;

        if self
            .config
            .module
            .unused_definition_positions
            .contains(&location.start)
        {
            return (header, implementation);
        }

        let doc = if let Some((_, documentation)) = documentation {
            c_comment(documentation)
        } else {
            nil()
        };

        let visibility_prefix = if publicity.is_private() { "_" } else { "" };
        let c_name = eco_format!("{}{}{}", visibility_prefix, self.module_prefix(), name);
        let value = CLangValue::from_typed_constant(value);

        header = header.append(docvec![
            doc,
            Document::Line(1),
            eco_format!("extern const {} {};", value.type_str(), c_name),
            Document::Line(1),
        ]);
        implementation = implementation.append(docvec![
            eco_format!(
                "const {} {} = {};",
                value.type_str(),
                c_name,
                value.to_string()
            ),
            Document::Line(1),
        ]);
        (header, implementation)
    }

    fn module_function(
        &self,
        header: Document<'a>,
        implementation: Document<'a>,
        _function: &Function<Arc<Type>, TypedExpr>,
    ) -> (Document<'a>, Document<'a>) {
        (header, implementation)
    }

    fn module_prefix(&self) -> EcoString {
        self.config.module.name.replace("/", "_") + "_"
    }

    fn module_custom_type(
        &self,
        mut header: Document<'a>,
        mut implementation: Document<'a>,
        custom_type: &'a TypedCustomType,
    ) -> (Document<'a>, Document<'a>) {
        if self
            .config
            .module
            .unused_definition_positions
            .contains(&custom_type.location.start)
        {
            return (header, implementation);
        }

        let TypedCustomType {
            name,
            publicity,
            constructors,
            opaque,
            documentation,
            ..
        } = custom_type;

        if constructors.is_empty() {
            return (header, implementation);
        }

        let is_private = *opaque || publicity.is_private();
        let c_type_name = eco_format!("{}{}", self.module_prefix(), name);

        let doc = if let Some((_, documentation)) = documentation {
            c_comment(documentation)
        } else {
            nil()
        };

        let mut constructor_structs = nil();
        for constructor in constructors.iter() {
            let constructor_struct = self.constructor_struct_definition(&c_type_name, constructor);
            constructor_structs = constructor_structs.append(constructor_struct);
        }

        let main_type = self.tagged_union_definition(&c_type_name, constructors);

        header = header.append(docvec![
            doc,
            Document::Line(1),
            constructor_structs,
            main_type,
            Document::Line(1),
        ]);

        let num_constructors = constructors.len();
        for (index, constructor) in constructors.iter().enumerate() {
            let (decl, impl_doc) = self.constructor_functions(
                &c_type_name,
                constructor,
                index,
                num_constructors,
                is_private,
            );
            header = header.append(decl);
            implementation = implementation.append(impl_doc);
        }

        (header, implementation)
    }

    fn constructor_struct_definition(
        &self,
        type_name: &EcoString,
        constructor: &'a RecordConstructor<Arc<Type>>,
    ) -> Document<'a> {
        let constructor_type_name = eco_format!("{}_{}", type_name, constructor.name);

        let doc = if let Some((_, documentation)) = &constructor.documentation {
            c_comment(documentation)
        } else {
            nil()
        };

        if constructor.arguments.is_empty() {
            return docvec![
                doc,
                eco_format!("typedef struct {{}} {}_{};", type_name, constructor.name),
                Document::Line(1)
            ];
        }

        let fields = constructor
            .arguments
            .iter()
            .enumerate()
            .map(|(i, arg)| {
                let field_name = arg
                    .label
                    .as_ref()
                    .map(|(_, name)| name.clone())
                    .unwrap_or_else(|| eco_format!("_{}", i));
                let c_type = self.gleam_type_to_c(&arg.type_);
                eco_format!("{} {};", c_type, field_name)
            })
            .collect_vec();

        docvec![
            doc,
            eco_format!(
                "typedef struct {{\n  {}\n}} {};\n",
                fields.join("\n  "),
                constructor_type_name
            ),
        ]
    }

    fn tagged_union_definition(
        &self,
        type_name: &EcoString,
        constructors: &'a [RecordConstructor<Arc<Type>>],
    ) -> Document<'a> {
        let union_members = constructors
            .iter()
            .map(|c| eco_format!("{}_{} {};", type_name, c.name, c.name.to_ascii_lowercase()))
            .collect_vec();

        if constructors.len() == 1 {
            let constructor = &constructors[0];

            docvec![
                eco_format!("typedef struct {{\n"),
                eco_format!("  RefCount ref_count;\n"),
                eco_format!(
                    "  {}\n",
                    eco_format!(
                        "{}_{} {};",
                        type_name,
                        constructor.name,
                        constructor.name.to_ascii_lowercase()
                    )
                ),
                eco_format!("}} {};\n", type_name),
            ]
        } else {
            docvec![
                eco_format!("typedef struct {{\n"),
                eco_format!("  RefCount ref_count;\n"),
                eco_format!("  int tag;\n"),
                eco_format!(
                    "  {}\n",
                    eco_format!("union {{\n    {}\n  }} data;", union_members.join("\n    "))
                ),
                eco_format!("}} {};\n", type_name),
            ]
        }
    }

    fn constructor_functions(
        &self,
        type_name: &EcoString,
        constructor: &'a RecordConstructor<Arc<Type>>,
        index: usize,
        num_constructors: usize,
        is_private: bool,
    ) -> (Document<'a>, Document<'a>) {
        let constructor_name = &constructor.name;
        let constructor_lower = constructor_name.to_ascii_lowercase();

        let visibility_prefix = if is_private { "_" } else { "" };
        let func_name = eco_format!(
            "{}{}_{}_new",
            visibility_prefix,
            type_name,
            constructor_name
        );

        let params = constructor
            .arguments
            .iter()
            .enumerate()
            .map(|(i, arg)| {
                let param_name = arg
                    .label
                    .as_ref()
                    .map(|(_, name)| name.clone())
                    .unwrap_or_else(|| eco_format!("_{}", i));
                let c_type = self.gleam_type_to_c(&arg.type_);
                eco_format!("{} {}", c_type, param_name)
            })
            .collect_vec();

        let param_list = if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        };

        let decl = if is_private {
            nil()
        } else {
            eco_format!("{}* {}({});\n", type_name, func_name, param_list).to_doc()
        };

        let mut impl_body = eco_format!(
            "{}* self = ({}*)ref_alloc(sizeof({}), NULL);\n",
            type_name,
            type_name,
            type_name
        );

        if num_constructors > 1 {
            impl_body.push_str(&eco_format!("  self->tag = {};\n", index));
        }

        let data_prefix = if num_constructors > 1 { "data." } else { "" };

        for (i, arg) in constructor.arguments.iter().enumerate() {
            let field_name = arg
                .label
                .as_ref()
                .map(|(_, name)| name.clone())
                .unwrap_or_else(|| eco_format!("_{}", i));
            let param_name = arg
                .label
                .as_ref()
                .map(|(_, name)| name.clone())
                .unwrap_or_else(|| eco_format!("_{}", i));

            impl_body.push_str(&eco_format!(
                "  self->{}{}.{} = {};\n",
                data_prefix,
                constructor_lower,
                field_name,
                param_name
            ));
        }

        impl_body.push_str("  return self;\n");

        let full_impl = eco_format!(
            "{}* {}({}) {{\n  {}\n}}\n",
            type_name,
            func_name,
            param_list,
            impl_body
        );

        (decl, full_impl.to_doc())
    }

    fn gleam_type_to_c(&self, type_: &Arc<Type>) -> EcoString {
        match type_.as_ref() {
            Type::Named { module, name, .. } => {
                if module == "gleam" {
                    match name.as_str() {
                        "Int" => "long".into(),
                        "Float" => "double".into(),
                        "Bool" => "int".into(),
                        "String" => "String*".into(),
                        "Nil" => "struct {}".into(),
                        _ => eco_format!("{}*", name),
                    }
                } else {
                    eco_format!("{}_{}*", module.replace("/", "_"), name)
                }
            }
            Type::Fn { .. } => "void*".into(),
            Type::Var { type_: _ } => "void*".into(),
            Type::Tuple { elements: _ } => "void*".into(),
        }
    }
}

fn c_comment(documentation: &str) -> Document<'_> {
    let doc_lines = documentation
        .trim_end()
        .split('\n')
        .map(|line| eco_format!("\\ {line}", line = line).to_doc())
        .collect_vec();
    docvec![doc_lines]
}

pub fn module(config: ModuleConfig<'_>) -> (String, String) {
    let (header, implementation) = Generator::new(config).compile();
    (
        header.to_pretty_string(80),
        implementation.to_pretty_string(80),
    )
}

#[derive(Debug)]
enum CLangValue<'a> {
    Long(&'a EcoString),
    Double(&'a EcoString),
    String(&'a EcoString),
    VoidStar(),
    Struct(&'a EcoString),
}

impl<'a> CLangValue<'a> {
    fn from_typed_constant(value: &'a TypedConstant) -> Self {
        match value {
            Constant::Int { value, .. } => CLangValue::Long(value),
            Constant::Float { value, .. } => CLangValue::Double(value),
            Constant::String { value, .. } => CLangValue::String(value),
            other => todo!("Implement for {other:?}"),
        }
    }

    fn type_str(&self) -> &str {
        match self {
            CLangValue::Long(_) => "long",
            CLangValue::Double(_) => "double",
            CLangValue::String(_) => "String*",
            CLangValue::VoidStar() => "void*",
            CLangValue::Struct(name) => name.as_str(),
        }
    }

    fn to_string(&self) -> Cow<'a, EcoString> {
        match self {
            CLangValue::Long(value) => Cow::Borrowed(value),
            CLangValue::Double(value) => Cow::Borrowed(value),
            CLangValue::String(value) => Cow::Owned(eco_format!(
                "&(String){{.ref_count = {{.ref_count = 1, .deallocate = NULL}}, .data = \"{value}\"}}"
            )),
            CLangValue::VoidStar() => Cow::Owned("NULL".into()),
            CLangValue::Struct(name) => Cow::Borrowed(name),
        }
    }
}
