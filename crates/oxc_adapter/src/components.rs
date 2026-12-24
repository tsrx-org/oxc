//! Checking that OXC read a projection's stand-ins for `component` declarations and `renders`
//! types as the declarations and types they stand for.
//!
//! The scanner that wrote them goes by the tokens around each word. Where one of them is only a
//! name, such as the `renders` of `renders(value)`, the stand-in can still be valid TSX with
//! another meaning, so the caller learns here which ones to read again.

use oxc_ast::ast::{
    Declaration, ExportDefaultDeclarationKind, Function, Program, Statement, TSLiteral, TSType,
    TSTypeOperator, TSTypeOperatorOperator, TSTypeReference,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::GetSpan;

/// Where a projection wrote its stand-ins, in projected-source bytes and ascending order.
#[derive(Debug, Clone, Copy, Default)]
pub struct ComponentContract<'a> {
    /// The name of each function that stands for a component.
    pub names: &'a [u32],
    /// Each `keyof` that stands for a `renders` operator.
    pub operators: &'a [u32],
    /// Each `renders` written as it is, because it is a name that isn't a type's.
    pub type_names: &'a [u32],
}

impl ComponentContract<'_> {
    const fn is_empty(&self) -> bool {
        self.names.is_empty() && self.operators.is_empty() && self.type_names.is_empty()
    }
}

/// The type a `renders` operator takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RendersOperand {
    /// Whether it is a type's name, `'svg'`, or a union of these in parentheses.
    pub valid: bool,
    /// Its projected-source end, any parentheses included.
    pub end: u32,
}

/// What OXC read at each entry of a [`ComponentContract`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComponentReport {
    /// Whether each name is a function's, declared where a component can be: directly in a
    /// module, a block, or a `case`, or exported from the module.
    pub declared: Vec<bool>,
    /// The operand of each `keyof` that is a type operator.
    pub operands: Vec<Option<RendersOperand>>,
    /// Whether each name is a type's after all.
    pub type_names: Vec<bool>,
}

/// Looks up every entry of `contract` in `program`.
pub(crate) fn check_components(
    program: &Program<'_>,
    contract: ComponentContract<'_>,
) -> ComponentReport {
    let mut check = ComponentCheck {
        contract,
        report: ComponentReport {
            declared: vec![false; contract.names.len()],
            operands: vec![None; contract.operators.len()],
            type_names: vec![false; contract.type_names.len()],
        },
    };
    if !contract.is_empty() {
        check.visit_program(program);
    }
    check.report
}

struct ComponentCheck<'c> {
    contract: ComponentContract<'c>,
    report: ComponentReport,
}

impl ComponentCheck<'_> {
    fn declare(&mut self, function: &Function<'_>) {
        if let Some(name) = &function.id
            && let Ok(index) = self.contract.names.binary_search(&name.span.start)
        {
            self.report.declared[index] = true;
        }
    }
}

impl<'a> Visit<'a> for ComponentCheck<'_> {
    fn visit_statements(&mut self, statements: &oxc_allocator::Vec<'a, Statement<'a>>) {
        for statement in statements {
            match statement {
                Statement::FunctionDeclaration(function) => self.declare(function),
                Statement::ExportDeclaration(export) => {
                    if let Declaration::FunctionDeclaration(function) = &export.declaration {
                        self.declare(function);
                    }
                }
                Statement::ExportDefaultDeclaration(export) => {
                    if let ExportDefaultDeclarationKind::FunctionDeclaration(function) =
                        &export.declaration
                    {
                        self.declare(function);
                    }
                }
                _ => {}
            }
        }
        walk::walk_statements(self, statements);
    }

    fn visit_ts_type_reference(&mut self, reference: &TSTypeReference<'a>) {
        if let Ok(index) = self.contract.type_names.binary_search(&reference.span.start) {
            self.report.type_names[index] = true;
        }
        walk::walk_ts_type_reference(self, reference);
    }

    fn visit_ts_type_operator(&mut self, operator: &TSTypeOperator<'a>) {
        if operator.operator == TSTypeOperatorOperator::Keyof
            && let Ok(index) = self.contract.operators.binary_search(&operator.span.start)
        {
            self.report.operands[index] = Some(RendersOperand {
                valid: can_follow_renders(&operator.type_annotation),
                end: operator.span.end.max(operator.type_annotation.span().end),
            });
        }
        walk::walk_ts_type_operator(self, operator);
    }
}

/// Whether a type can follow `renders`. A union has parentheses there, whether or not the parse
/// kept them, because the operator binds more tightly.
fn can_follow_renders(operand: &TSType<'_>) -> bool {
    match operand {
        TSType::TSTypeReference(reference) => reference.type_arguments.is_none(),
        TSType::TSLiteralType(literal) => {
            matches!(&literal.literal, TSLiteral::StringLiteral(value) if value.value == "svg")
        }
        TSType::TSParenthesizedType(parenthesized) => {
            can_follow_renders(&parenthesized.type_annotation)
        }
        TSType::TSUnionType(union) => union.types.iter().all(can_follow_renders),
        _ => false,
    }
}
