//! Types as TypeScript prints them.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/typecheck/src/type_parameter_emitter.ts` and
//! `translator/src/type_emitter.ts`, which walk the nodes, and `ts.Printer`. Writing them is
//! [`TypeText::emit`](crate::record::TypeText::emit).
//!
//! Comments in a type are not printed. TypeScript prints some of them.

use oxc_angular_compiler::component::metadata_reader::{number_to_string, string_literal};
use oxc_ast::ast::{
    BindingPattern, Expression, FormalParameters, PropertyKey, TSImportType, TSImportTypeQualifier,
    TSLiteral, TSMappedType, TSMappedTypeModifierOperator, TSMethodSignatureKind, TSSignature,
    TSThisParameter, TSTupleElement, TSType, TSTypeAnnotation, TSTypeName, TSTypeOperatorOperator,
    TSTypeParameter, TSTypeParameterDeclaration, TSTypeParameterInstantiation, TSTypePredicateName,
    TSTypeQueryExprName,
};
use oxc_span::{GetSpan, Span};

use super::names::{Names, ScopeId};
use crate::record::{Name, Root, SymbolRef, TypeHole, TypeParameter, TypeText};

/// Where a type is written.
#[derive(Clone, Copy)]
pub struct TypeScope<'n, 'a> {
    /// The scope of the names.
    pub scope: ScopeId,
    /// The type parameters of the class around the type.
    pub parameters: Option<&'n TSTypeParameterDeclaration<'a>>,
}

/// The type parameters of a class.
pub fn type_parameters<'a>(
    names: &Names<'_, 'a>,
    scope: ScopeId,
    parameters: Option<&'a TSTypeParameterDeclaration<'a>>,
) -> Box<[TypeParameter]> {
    let scope = TypeScope { scope, parameters };
    let parameters = parameters.iter().flat_map(|parameters| &parameters.params);
    parameters
        .map(|parameter| {
            let print =
                |ty: &Option<TSType<'a>>| ty.as_ref().map(|ty| print_type(names, scope, ty));
            TypeParameter {
                name: Name::from(parameter.name.name.as_str()),
                modifiers: Name::from(modifiers(parameter)),
                constraint: print(&parameter.constraint),
                default: print(&parameter.default),
            }
        })
        .collect()
}

/// Prints a type.
pub fn print_type<'a>(
    names: &Names<'_, 'a>,
    scope: TypeScope<'_, 'a>,
    ty: &TSType<'a>,
) -> TypeText {
    let mut printer = Printer {
        names,
        scope,
        locals: Vec::new(),
        text: String::new(),
        holes: Vec::new(),
        is_ineligible: false,
        indentation: 0,
    };
    printer.ty(ty);
    TypeText {
        text: printer.text.into_boxed_str(),
        holes: printer.holes.into_boxed_slice(),
        is_ineligible: printer.is_ineligible,
    }
}

fn modifiers(parameter: &TSTypeParameter<'_>) -> String {
    [(parameter.r#const, "const "), (parameter.r#in, "in "), (parameter.out, "out ")]
        .into_iter()
        .filter_map(|(is_there, modifier)| is_there.then_some(modifier))
        .collect()
}

struct Printer<'n, 'f, 'a> {
    names: &'n Names<'f, 'a>,
    scope: TypeScope<'n, 'a>,
    /// The type parameters that the type itself declares: `K` of a mapped type, `U` of `infer U`.
    locals: Vec<Name>,
    text: String,
    holes: Vec<TypeHole>,
    is_ineligible: bool,
    indentation: usize,
}

impl<'a> Printer<'_, '_, 'a> {
    fn write(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn source(&self, span: Span) -> &'a str {
        let text = self.names.file.text;
        text.get(span.start as usize..span.end as usize).unwrap_or_default()
    }

    /// Writes something that is written differently in another file.
    fn hole(&mut self, text: &str, hole: impl FnOnce(Span) -> TypeHole) {
        let start = self.text.len();
        self.write(text);
        // A type is shorter than its file.
        if let (Ok(start), Ok(end)) = (u32::try_from(start), u32::try_from(self.text.len())) {
            self.holes.push(hole(Span::new(start, end)));
        }
    }

    fn literal(&mut self, span: Span, emitted: String) {
        let text = self.source(span);
        if text == emitted {
            self.write(text);
        } else {
            self.hole(text, |at| TypeHole::Literal { at, text: Name::from(emitted) });
        }
    }

    fn lines<T>(&mut self, items: &[T], after: &str, mut write: impl FnMut(&mut Self, &T)) {
        self.indentation += 1;
        for (index, item) in items.iter().enumerate() {
            self.new_line();
            write(self, item);
            if after == ";" || index + 1 < items.len() {
                self.write(after);
            }
        }
        self.indentation -= 1;
        self.new_line();
    }

    fn new_line(&mut self) {
        self.write("\n");
        for _ in 0..self.indentation {
            self.write("    ");
        }
    }

    fn list<T>(&mut self, items: &[T], separator: &str, mut write: impl FnMut(&mut Self, &T)) {
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                self.write(separator);
            }
            write(self, item);
        }
    }

    fn ty(&mut self, ty: &TSType<'a>) {
        match ty {
            TSType::TSAnyKeyword(_) => self.write("any"),
            TSType::TSBigIntKeyword(_) => self.write("bigint"),
            TSType::TSBooleanKeyword(_) => self.write("boolean"),
            TSType::TSIntrinsicKeyword(_) => self.write("intrinsic"),
            TSType::TSNeverKeyword(_) => self.write("never"),
            TSType::TSNullKeyword(_) => self.write("null"),
            TSType::TSNumberKeyword(_) => self.write("number"),
            TSType::TSObjectKeyword(_) => self.write("object"),
            TSType::TSStringKeyword(_) => self.write("string"),
            TSType::TSSymbolKeyword(_) => self.write("symbol"),
            TSType::TSUndefinedKeyword(_) => self.write("undefined"),
            TSType::TSUnknownKeyword(_) => self.write("unknown"),
            TSType::TSVoidKeyword(_) => self.write("void"),
            TSType::TSThisType(_) => self.write("this"),
            TSType::TSArrayType(array) => {
                self.ty(&array.element_type);
                self.write("[]");
            }
            TSType::TSConditionalType(conditional) => {
                let locals = self.locals.len();
                self.ty(&conditional.check_type);
                self.write(" extends ");
                self.ty(&conditional.extends_type);
                self.write(" ? ");
                self.ty(&conditional.true_type);
                self.locals.truncate(locals);
                self.write(" : ");
                self.ty(&conditional.false_type);
            }
            TSType::TSConstructorType(constructor) => {
                let locals = self.locals.len();
                self.write(if constructor.r#abstract { "abstract new " } else { "new " });
                self.type_parameters(constructor.type_parameters.as_deref());
                self.parameters(None, &constructor.params);
                self.write(" => ");
                self.ty(&constructor.return_type.type_annotation);
                self.locals.truncate(locals);
            }
            TSType::TSFunctionType(function) => {
                let locals = self.locals.len();
                self.type_parameters(function.type_parameters.as_deref());
                self.parameters(function.this_param.as_deref(), &function.params);
                self.write(" => ");
                self.ty(&function.return_type.type_annotation);
                self.locals.truncate(locals);
            }
            TSType::TSImportType(import) => {
                self.is_ineligible = true;
                self.import_type(import);
            }
            TSType::TSIndexedAccessType(access) => {
                self.ty(&access.object_type);
                self.write("[");
                self.ty(&access.index_type);
                self.write("]");
            }
            TSType::TSInferType(infer) => {
                self.write("infer ");
                self.locals.push(Name::from(infer.type_parameter.name.name.as_str()));
                self.type_parameter(&infer.type_parameter);
            }
            TSType::TSIntersectionType(intersection) => {
                self.list(&intersection.types, " & ", Self::ty);
            }
            TSType::TSUnionType(union) => self.list(&union.types, " | ", Self::ty),
            TSType::TSLiteralType(literal) => self.literal_type(&literal.literal),
            TSType::TSMappedType(mapped) => self.mapped_type(mapped),
            TSType::TSNamedTupleMember(member) => {
                self.named_tuple_member(&member.label.name, &member.element_type, member.optional);
            }
            TSType::TSTemplateLiteralType(template) => {
                self.write("`");
                for (index, quasi) in template.quasis.iter().enumerate() {
                    self.write(quasi.value.raw.as_str());
                    if let Some(ty) = template.types.get(index) {
                        self.write("${");
                        self.ty(ty);
                        self.write("}");
                    }
                }
                self.write("`");
            }
            TSType::TSTupleType(tuple) if tuple.element_types.is_empty() => self.write("[]"),
            TSType::TSTupleType(tuple) => {
                self.write("[");
                self.lines(&tuple.element_types, ",", Self::tuple_element);
                self.write("]");
            }
            TSType::TSTypeLiteral(literal) if literal.members.is_empty() => self.write("{}"),
            TSType::TSTypeLiteral(literal) => {
                self.write("{");
                self.lines(&literal.members, ";", Self::signature);
                self.write("}");
            }
            TSType::TSTypeOperatorType(operator) => {
                self.write(match operator.operator {
                    TSTypeOperatorOperator::Keyof => "keyof ",
                    TSTypeOperatorOperator::Unique => "unique ",
                    TSTypeOperatorOperator::Readonly => "readonly ",
                });
                self.ty(&operator.type_annotation);
            }
            TSType::TSTypePredicate(predicate) => {
                if predicate.asserts {
                    self.write("asserts ");
                }
                match &predicate.parameter_name {
                    TSTypePredicateName::Identifier(name) => self.write(name.name.as_str()),
                    TSTypePredicateName::This(_) => self.write("this"),
                }
                if let Some(annotation) = &predicate.type_annotation {
                    self.write(" is ");
                    self.ty(&annotation.type_annotation);
                }
            }
            TSType::TSTypeQuery(query) => {
                self.write("typeof ");
                match &query.expr_name {
                    TSTypeQueryExprName::TSImportType(import) => {
                        self.is_ineligible = true;
                        self.import_type(import);
                    }
                    name => {
                        if let Some(name) = name.as_ts_type_name() {
                            self.write(&entity_name(name));
                        }
                    }
                }
                self.type_arguments(query.type_arguments.as_deref());
            }
            TSType::TSTypeReference(reference) => {
                let name = entity_name(&reference.type_name);
                match self.symbol(&reference.type_name) {
                    Some(symbol) => self.hole(&name, |at| TypeHole::Name { at, symbol }),
                    None => self.write(&name),
                }
                self.type_arguments(reference.type_arguments.as_deref());
            }
            TSType::TSParenthesizedType(parenthesized) => {
                self.write("(");
                self.ty(&parenthesized.type_annotation);
                self.write(")");
            }
            TSType::JSDocNullableType(_)
            | TSType::JSDocNonNullableType(_)
            | TSType::JSDocUnknownType(_) => {
                self.is_ineligible = true;
                self.write(self.source(ty.span()));
            }
        }
    }

    /// What the name of a type reference is.
    fn symbol(&self, name: &TSTypeName<'a>) -> Option<SymbolRef> {
        let mut path = Vec::new();
        let mut first = name;
        while let TSTypeName::QualifiedName(name) = first {
            path.push(Name::from(name.right.name.as_str()));
            first = &name.left;
        }
        path.reverse();
        let TSTypeName::IdentifierReference(id) = first else { return None };
        let name = id.name.as_str();
        let is_parameter = |parameters: &TSTypeParameterDeclaration<'_>| {
            parameters.params.iter().any(|parameter| parameter.name.name == name)
        };
        let root = if self.locals.iter().any(|local| local == name) {
            Root::Global(Name::from(name))
        } else if self.scope.parameters.is_some_and(is_parameter) {
            Root::TypeParameter(Name::from(name))
        } else {
            self.names.type_root(self.scope.scope, name)
        };
        Some(SymbolRef { root, path: path.into_boxed_slice() })
    }

    fn type_arguments(&mut self, arguments: Option<&TSTypeParameterInstantiation<'a>>) {
        if let Some(arguments) = arguments {
            self.write("<");
            self.list(&arguments.params, ", ", Self::ty);
            self.write(">");
        }
    }

    fn type_parameters(&mut self, parameters: Option<&TSTypeParameterDeclaration<'a>>) {
        if let Some(parameters) = parameters {
            let names = parameters.params.iter().map(|p| Name::from(p.name.name.as_str()));
            self.locals.extend(names);
            self.write("<");
            self.list(&parameters.params, ", ", Self::type_parameter);
            self.write(">");
        }
    }

    fn type_parameter(&mut self, parameter: &TSTypeParameter<'a>) {
        self.write(&modifiers(parameter));
        self.write(parameter.name.name.as_str());
        for (keyword, ty) in [(" extends ", &parameter.constraint), (" = ", &parameter.default)] {
            if let Some(ty) = ty {
                self.write(keyword);
                self.ty(ty);
            }
        }
    }

    fn annotation(&mut self, annotation: Option<&TSTypeAnnotation<'a>>) {
        if let Some(annotation) = annotation {
            self.write(": ");
            self.ty(&annotation.type_annotation);
        }
    }

    fn parameters(
        &mut self,
        this: Option<&TSThisParameter<'a>>,
        parameters: &FormalParameters<'a>,
    ) {
        self.write("(");
        let mut separator = "";
        if let Some(this) = this {
            self.write("this");
            self.annotation(this.type_annotation.as_deref());
            separator = ", ";
        }
        for parameter in &parameters.items {
            self.write(separator);
            self.pattern(&parameter.pattern);
            self.write(if parameter.optional { "?" } else { "" });
            self.annotation(parameter.type_annotation.as_deref());
            separator = ", ";
        }
        if let Some(rest) = &parameters.rest {
            self.write(separator);
            self.write("...");
            self.pattern(&rest.rest.argument);
            self.annotation(rest.type_annotation.as_deref());
        }
        self.write(")");
    }

    fn pattern(&mut self, pattern: &BindingPattern<'a>) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => self.write(id.name.as_str()),
            // TypeScript also takes the spaces out of these.
            _ => self.write(self.source(pattern.span())),
        }
    }

    fn import_type(&mut self, import: &TSImportType<'a>) {
        self.write("import(");
        self.write(self.source(import.source.span));
        if let Some(options) = &import.options {
            self.write(", ");
            self.write(self.source(options.span));
        }
        self.write(")");
        if let Some(qualifier) = &import.qualifier {
            self.write(".");
            self.qualifier(qualifier);
        }
        self.type_arguments(import.type_arguments.as_deref());
    }

    fn qualifier(&mut self, qualifier: &TSImportTypeQualifier<'a>) {
        match qualifier {
            TSImportTypeQualifier::Identifier(name) => self.write(name.name.as_str()),
            TSImportTypeQualifier::QualifiedName(name) => {
                self.qualifier(&name.left);
                self.write(".");
                self.write(name.right.name.as_str());
            }
        }
    }

    fn literal_type(&mut self, literal: &TSLiteral<'a>) {
        match literal {
            TSLiteral::BooleanLiteral(literal) => {
                self.write(if literal.value { "true" } else { "false" });
            }
            TSLiteral::StringLiteral(literal) => {
                self.literal(literal.span, string_literal(literal));
            }
            TSLiteral::NumericLiteral(literal) => {
                self.literal(literal.span, number_to_string(literal.value));
            }
            TSLiteral::BigIntLiteral(literal) => {
                self.literal(literal.span, format!("{}n", literal.value));
            }
            TSLiteral::TemplateLiteral(literal) => self.write(self.source(literal.span)),
            TSLiteral::UnaryExpression(unary) => {
                self.write("-");
                match &unary.argument {
                    Expression::NumericLiteral(literal) => {
                        self.literal(literal.span, number_to_string(literal.value));
                    }
                    Expression::BigIntLiteral(literal) => {
                        self.literal(literal.span, format!("{}n", literal.value));
                    }
                    other => self.write(self.source(other.span())),
                }
            }
        }
    }

    fn mapped_type(&mut self, mapped: &TSMappedType<'a>) {
        let modifier = |modifier: Option<TSMappedTypeModifierOperator>, name: &str| {
            modifier.map_or(String::new(), |modifier| {
                let sign = match modifier {
                    TSMappedTypeModifierOperator::True => "",
                    TSMappedTypeModifierOperator::Plus => "+",
                    TSMappedTypeModifierOperator::Minus => "-",
                };
                format!("{sign}{name}")
            })
        };
        let key = mapped.key.name.as_str();
        self.write("{");
        self.indentation += 1;
        self.new_line();
        self.write(&modifier(mapped.readonly, "readonly "));
        self.write("[");
        self.write(key);
        self.write(" in ");
        self.ty(&mapped.constraint);
        self.locals.push(Name::from(key));
        if let Some(name) = &mapped.name_type {
            self.write(" as ");
            self.ty(name);
        }
        self.write("]");
        self.write(&modifier(mapped.optional, "?"));
        if let Some(ty) = &mapped.type_annotation {
            self.write(": ");
            self.ty(ty);
        }
        self.locals.pop();
        self.write(";");
        self.indentation -= 1;
        self.new_line();
        self.write("}");
    }

    fn named_tuple_member(&mut self, label: &str, element: &TSTupleElement<'a>, optional: bool) {
        let (prefix, element) = match element {
            TSTupleElement::TSRestType(rest) => ("...", Some(&rest.type_annotation)),
            element => ("", element.as_ts_type()),
        };
        self.write(prefix);
        self.write(label);
        self.write(if optional { "?: " } else { ": " });
        if let Some(element) = element {
            self.ty(element);
        }
    }

    fn tuple_element(&mut self, element: &TSTupleElement<'a>) {
        match element {
            TSTupleElement::TSOptionalType(optional) => {
                self.ty(&optional.type_annotation);
                self.write("?");
            }
            TSTupleElement::TSRestType(rest) => {
                // `...rest: T[]` is a named member in a rest type.
                self.write("...");
                self.ty(&rest.type_annotation);
            }
            element => {
                if let Some(ty) = element.as_ts_type() {
                    self.ty(ty);
                }
            }
        }
    }

    fn signature(&mut self, signature: &TSSignature<'a>) {
        let locals = self.locals.len();
        match signature {
            TSSignature::TSPropertySignature(property) => {
                self.write(if property.readonly { "readonly " } else { "" });
                self.key(&property.key);
                self.write(if property.optional { "?" } else { "" });
                self.annotation(property.type_annotation.as_deref());
            }
            TSSignature::TSIndexSignature(index) => {
                self.write(if index.r#static { "static " } else { "" });
                self.write(if index.readonly { "readonly " } else { "" });
                self.write("[");
                self.write(index.parameter.name.as_str());
                self.annotation(Some(&index.parameter.type_annotation));
                self.write("]");
                self.annotation(Some(&index.type_annotation));
            }
            TSSignature::TSCallSignatureDeclaration(call) => {
                self.type_parameters(call.type_parameters.as_deref());
                self.parameters(call.this_param.as_deref(), &call.params);
                self.annotation(call.return_type.as_deref());
            }
            TSSignature::TSConstructSignatureDeclaration(construct) => {
                self.write("new ");
                self.type_parameters(construct.type_parameters.as_deref());
                self.parameters(None, &construct.params);
                self.annotation(construct.return_type.as_deref());
            }
            TSSignature::TSMethodSignature(method) => {
                self.write(match method.kind {
                    TSMethodSignatureKind::Method => "",
                    TSMethodSignatureKind::Get => "get ",
                    TSMethodSignatureKind::Set => "set ",
                });
                self.key(&method.key);
                self.write(if method.optional { "?" } else { "" });
                self.type_parameters(method.type_parameters.as_deref());
                self.parameters(method.this_param.as_deref(), &method.params);
                self.annotation(method.return_type.as_deref());
            }
        }
        self.locals.truncate(locals);
    }

    fn key(&mut self, key: &PropertyKey<'a>) {
        match key {
            PropertyKey::StaticIdentifier(id) => self.write(id.name.as_str()),
            PropertyKey::StaticStringLiteral(literal) => {
                self.literal(literal.span, string_literal(literal));
            }
            PropertyKey::StaticNumericLiteral(literal) => {
                self.literal(literal.span, number_to_string(literal.value));
            }
            PropertyKey::StaticBigIntLiteral(literal) => {
                self.literal(literal.span, format!("{}n", literal.value));
            }
            PropertyKey::PrivateIdentifier(id) => self.write(self.source(id.span)),
            // An expression.
            _ => {
                self.write("[");
                self.write(self.source(key.span()));
                self.write("]");
            }
        }
    }
}

/// A name with its qualifiers.
pub fn entity_name(name: &TSTypeName<'_>) -> String {
    match name {
        TSTypeName::IdentifierReference(id) => id.name.to_string(),
        TSTypeName::QualifiedName(name) => {
            format!("{}.{}", entity_name(&name.left), name.right.name)
        }
        TSTypeName::ThisExpression(_) => "this".to_owned(),
    }
}
