//! Reading what stands for `component` declarations and `renders` types in a projection, before it
//! is linted or formatted and after it was formatted.
//!
//! Every place here is an offset in the text that was parsed. The caller knows what was authored
//! there.

use std::{collections::BTreeMap, ops::Range};

use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::{
    BindingPattern, FormalParameter, Function, TSConditionalType, TSInferType, TSMappedType,
    TSType, TSTypeAnnotation, TSTypeName, TSTypeOperator, TSTypeOperatorOperator, TSTypeParameter,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::{Parser, ParserReturn};
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;

use super::format::{FormatError, reject_parse_diagnostics};
use crate::{
    ComponentContract, ComponentReport, SourceKind, components::check_components,
    is_tsrx_compatible_grammar_diagnostic,
};

/// What a parsed projection says about its components.
#[derive(Debug)]
pub struct ComponentTree {
    pub report: ComponentReport,
    /// The function at each name of the contract.
    pub functions: Vec<Option<ComponentFunction>>,
    /// The operators of the contract that a condition's `extends` takes without parentheses.
    pub in_condition: Vec<usize>,
    /// Where the operands of these operators name a type parameter.
    pub type_parameters: Vec<u32>,
}

/// A function that stands for a component.
#[derive(Debug, Clone)]
pub struct ComponentFunction {
    /// Its parameters with their parentheses.
    pub parameter_list: Range<u32>,
    pub body: Option<Range<u32>>,
    /// In order, with a rest parameter as the last one.
    pub parameters: Vec<ComponentFunctionParameter>,
}

#[derive(Debug, Clone)]
pub struct ComponentFunctionParameter {
    /// What it binds, without its type, default, or `...`.
    pub binding: Range<u32>,
    /// Its type, from the `:`.
    pub annotation: Option<Range<u32>>,
    pub shape: ParameterShape,
}

/// The parameters that Oxfmt has a layout of their own for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParameterShape {
    Other,
    /// A name with an object type and no default.
    NameOfObjectType,
    /// An object pattern without a default that has another pattern in it.
    NestedPattern,
}

/// The first error of a projection that didn't parse.
#[derive(Debug, Clone)]
pub struct ComponentRejection {
    pub message: String,
    pub at: Option<Range<u32>>,
}

/// Parses a projection and reads the functions and operators of `contract` in it.
///
/// # Errors
///
/// Returns the first error that TSRX has too.
pub fn read_component_tree(
    projected: &str,
    contract: ComponentContract<'_>,
) -> Result<ComponentTree, ComponentRejection> {
    let allocator = Allocator::default();
    let ParserReturn { program, diagnostics, .. } =
        Parser::new(&allocator, projected, SourceKind::TypeScriptReact.source_type()).parse();
    let rejection = diagnostics
        .iter()
        .find(|diagnostic| !is_tsrx_compatible_grammar_diagnostic(projected, diagnostic));
    if let Some(diagnostic) = rejection {
        let labels = &diagnostic.labels;
        let label = labels.iter().find(|label| label.primary()).or_else(|| labels.first());
        return Err(ComponentRejection {
            message: diagnostic.message.to_string(),
            at: label.map(|label| label.offset()..label.offset().saturating_add(label.len())),
        });
    }
    let mut reader = TreeReader {
        contract,
        scope: Vec::new(),
        tree: ComponentTree {
            report: check_components(&program, contract),
            functions: vec![None; contract.names.len()],
            in_condition: Vec::new(),
            type_parameters: Vec::new(),
        },
    };
    reader.visit_program(&program);
    Ok(reader.tree)
}

struct TreeReader<'c> {
    contract: ComponentContract<'c>,
    /// The type parameters of the nodes around the visited one.
    scope: Vec<String>,
    tree: ComponentTree,
}

impl TreeReader<'_> {
    /// Records where `operand` names a type parameter.
    fn mark_type_parameters(&mut self, operand: &TSType<'_>) {
        match operand {
            TSType::TSParenthesizedType(inner) => self.mark_type_parameters(&inner.type_annotation),
            TSType::TSUnionType(union) => {
                for member in &union.types {
                    self.mark_type_parameters(member);
                }
            }
            TSType::TSTypeReference(reference) => {
                if let TSTypeName::IdentifierReference(name) = &reference.type_name
                    && self.scope.iter().any(|parameter| name.name == parameter.as_str())
                {
                    self.tree.type_parameters.push(name.span.start);
                }
            }
            _ => {}
        }
    }

    /// Records the operators that `constraint` takes without parentheses of their own.
    fn mark_condition(&mut self, constraint: &TSType<'_>) {
        match constraint {
            TSType::TSParenthesizedType(inner) => self.mark_condition(&inner.type_annotation),
            TSType::TSUnionType(union) => {
                for member in &union.types {
                    self.mark_condition(member);
                }
            }
            TSType::TSIntersectionType(intersection) => {
                for member in &intersection.types {
                    self.mark_condition(member);
                }
            }
            TSType::TSTypeOperatorType(operator) => {
                let index = self.contract.operators.binary_search(&operator.span.start);
                self.tree.in_condition.extend(index);
            }
            _ => {}
        }
    }
}

/// The names that `infer` declares in the `extends` of one condition.
struct InferredNames<'s> {
    names: &'s mut Vec<String>,
}

impl<'a> Visit<'a> for InferredNames<'_> {
    fn visit_ts_infer_type(&mut self, infer: &TSInferType<'a>) {
        self.names.push(infer.type_parameter.name.name.to_string());
        walk::walk_ts_infer_type(self, infer);
    }

    fn visit_ts_conditional_type(&mut self, conditional: &TSConditionalType<'a>) {
        // A name in the `extends` of another condition belongs to that one.
        self.visit_ts_type(&conditional.check_type);
        self.visit_ts_type(&conditional.true_type);
        self.visit_ts_type(&conditional.false_type);
    }
}

/// The type parameters that `node` declares for everything in it.
fn type_parameters_of<'a, 'n>(node: &'n AstKind<'a>) -> &'n [TSTypeParameter<'a>] {
    let declaration = match node {
        AstKind::Function(node) => &node.type_parameters,
        AstKind::ArrowFunctionExpression(node) => &node.type_parameters,
        AstKind::Class(node) => &node.type_parameters,
        AstKind::TSTypeAliasDeclaration(node) => &node.type_parameters,
        AstKind::TSInterfaceDeclaration(node) => &node.type_parameters,
        AstKind::TSMethodSignature(node) => &node.type_parameters,
        AstKind::TSCallSignatureDeclaration(node) => &node.type_parameters,
        AstKind::TSConstructSignatureDeclaration(node) => &node.type_parameters,
        AstKind::TSFunctionType(node) => &node.type_parameters,
        AstKind::TSConstructorType(node) => &node.type_parameters,
        _ => return &[],
    };
    declaration.as_ref().map_or(&[], |declaration| &declaration.params)
}

impl<'a> Visit<'a> for TreeReader<'_> {
    fn enter_node(&mut self, node: AstKind<'a>) {
        let parameters = type_parameters_of(&node);
        self.scope.extend(parameters.iter().map(|parameter| parameter.name.name.to_string()));
    }

    fn leave_node(&mut self, node: AstKind<'a>) {
        self.scope.truncate(self.scope.len() - type_parameters_of(&node).len());
    }

    fn visit_ts_type_operator(&mut self, operator: &TSTypeOperator<'a>) {
        if self.contract.operators.binary_search(&operator.span.start).is_ok() {
            self.mark_type_parameters(&operator.type_annotation);
        }
        walk::walk_ts_type_operator(self, operator);
    }

    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        if let Some(name) = &function.id
            && let Ok(index) = self.contract.names.binary_search(&name.span.start)
        {
            self.tree.functions[index] = Some(ComponentFunction::read(function));
        }
        walk::walk_function(self, function, flags);
    }

    fn visit_ts_conditional_type(&mut self, conditional: &TSConditionalType<'a>) {
        self.mark_condition(&conditional.extends_type);
        self.visit_ts_type(&conditional.check_type);
        self.visit_ts_type(&conditional.extends_type);
        let outer = self.scope.len();
        InferredNames { names: &mut self.scope }.visit_ts_type(&conditional.extends_type);
        self.visit_ts_type(&conditional.true_type);
        self.scope.truncate(outer);
        self.visit_ts_type(&conditional.false_type);
    }

    fn visit_ts_mapped_type(&mut self, mapped: &TSMappedType<'a>) {
        self.scope.push(mapped.key.name.to_string());
        walk::walk_ts_mapped_type(self, mapped);
        self.scope.pop();
    }

    fn visit_ts_infer_type(&mut self, infer: &TSInferType<'a>) {
        if let Some(constraint) = &infer.type_parameter.constraint {
            self.mark_condition(constraint);
        }
        walk::walk_ts_infer_type(self, infer);
    }
}

impl ComponentFunction {
    fn read(function: &Function<'_>) -> Self {
        let list = &function.params;
        let parameter = |binding: Span, annotation: Option<&TSTypeAnnotation<'_>>, shape| {
            let annotation = annotation.map(|annotation| range(annotation.span));
            ComponentFunctionParameter { binding: range(binding), annotation, shape }
        };
        let items = list.items.iter().map(|item| {
            parameter(item.pattern.span(), item.type_annotation.as_deref(), parameter_shape(item))
        });
        let rest = list.rest.iter().map(|rest| {
            parameter(rest.rest.span, rest.type_annotation.as_deref(), ParameterShape::Other)
        });
        Self {
            parameter_list: range(list.span),
            body: function.body.as_ref().map(|body| range(body.span)),
            parameters: items.chain(rest).collect(),
        }
    }
}

fn parameter_shape(parameter: &FormalParameter<'_>) -> ParameterShape {
    if parameter.initializer.is_some() {
        return ParameterShape::Other;
    }
    match &parameter.pattern {
        BindingPattern::BindingIdentifier(_)
            if parameter
                .type_annotation
                .as_ref()
                .is_some_and(|annotation| is_object_type(&annotation.type_annotation)) =>
        {
            ParameterShape::NameOfObjectType
        }
        BindingPattern::ObjectPattern(pattern)
            if pattern.properties.iter().any(|property| {
                matches!(
                    property.value,
                    BindingPattern::ObjectPattern(_) | BindingPattern::ArrayPattern(_)
                )
            }) =>
        {
            ParameterShape::NestedPattern
        }
        _ => ParameterShape::Other,
    }
}

fn is_object_type(annotation: &TSType<'_>) -> bool {
    match annotation {
        TSType::TSParenthesizedType(inner) => is_object_type(&inner.type_annotation),
        TSType::TSTypeLiteral(_) | TSType::TSMappedType(_) => true,
        _ => false,
    }
}

/// Where a formatted projection has what stands for its components, in ascending order.
#[derive(Debug, Clone, Default)]
pub struct FormattedComponents {
    pub functions: Vec<FormattedFunction>,
    pub operators: Vec<FormattedOperator>,
}

#[derive(Debug, Clone)]
pub struct FormattedFunction {
    /// The `function` keyword.
    pub start: u32,
    pub name: Range<u32>,
    pub function: ComponentFunction,
    pub end: u32,
}

#[derive(Debug, Clone)]
pub struct FormattedOperator {
    /// The `:` before the return type of a [`FormattedFunction`].
    pub colon: Option<u32>,
    pub start: u32,
    pub operand: Range<u32>,
}

/// Finds what stands for components in a formatted projection.
///
/// `marker` ends the name of each function that does, and is in the operand of each `unique` that
/// does, except in the return type of such a function.
///
/// # Errors
///
/// Returns [`FormatError::Parse`] when `formatted` isn't valid TSX.
pub fn find_formatted_components(
    formatted: &str,
    marker: char,
) -> Result<FormattedComponents, FormatError> {
    let allocator = Allocator::default();
    let parsed =
        Parser::new(&allocator, formatted, SourceKind::TypeScriptReact.source_type()).parse();
    reject_parse_diagnostics(formatted, &parsed.diagnostics, true)?;
    let mut finder = SiteFinder {
        formatted,
        marker,
        clauses: BTreeMap::new(),
        found: FormattedComponents::default(),
    };
    finder.visit_program(&parsed.program);
    let mut found = finder.found;
    found.functions.sort_unstable_by_key(|site| site.start);
    found.operators.sort_unstable_by_key(|site| site.start);
    Ok(found)
}

struct SiteFinder<'s> {
    formatted: &'s str,
    marker: char,
    /// The `:` of each clause so far, by where its type starts.
    clauses: BTreeMap<u32, u32>,
    found: FormattedComponents,
}

impl<'a> Visit<'a> for SiteFinder<'_> {
    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        if let Some(name) = &function.id
            && name.span.source_text(self.formatted).ends_with(self.marker)
        {
            self.found.functions.push(FormattedFunction {
                start: function.span.start,
                name: range(name.span),
                function: ComponentFunction::read(function),
                end: function.span.end,
            });
            if let Some(clause) = &function.return_type {
                self.clauses.insert(clause.type_annotation.span().start, clause.span.start);
            }
        }
        walk::walk_function(self, function, flags);
    }

    fn visit_ts_type_operator(&mut self, operator: &TSTypeOperator<'a>) {
        let start = operator.span.start;
        let colon = self.clauses.get(&start).copied();
        let operand = operator.type_annotation.span();
        if operator.operator == TSTypeOperatorOperator::Unique
            && (colon.is_some() || operand.source_text(self.formatted).contains(self.marker))
        {
            let operand = range(operand);
            self.found.operators.push(FormattedOperator { colon, start, operand });
        }
        walk::walk_ts_type_operator(self, operator);
    }
}

const fn range(span: Span) -> Range<u32> {
    span.start..span.end
}
