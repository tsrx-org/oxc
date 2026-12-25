//! Settling a source with `component` declarations or `renders` types before it is linted or
//! formatted, and finding them again in formatted text.
//!
//! The parser's own projection is parsed first. OXC then says which `renders` words are types, and
//! any error in the new syntax is found here, at its authored place, before a tool sees a
//! projection of it. The tree also tells what the scan can't: where each binding and type ends, and
//! which layout a parameter needs.
//!
//! This is a crate of its own because it needs both the scan and OXC, and `oxc_adapter` can't
//! depend on `tsrx_syntax`.

use std::ops::Range;

use oxc_adapter::{
    ComponentContract, ComponentFunction, ComponentRejection, ComponentTree, FormatError,
    ParameterShape, RendersOperand, find_formatted_components, read_component_tree,
};
use tsrx_syntax::{
    ByteSpan, ComponentAttempt, ComponentDeclaration, ComponentParameterKind, ComponentReadings,
    ComponentSites, ComponentSyntax, FunctionSite, OperatorSite, Overlay, ParameterBinding,
    ParameterLayout, ParameterSite, ParsedComponents, ParserProjection, ProjectedComponents,
    ProjectionError, ProjectionSegment, ReadingVerdict, compare_readings, map_endpoint,
    project_for_parser, scan_for_parser_with_readings,
};

/// The overlay of `source` with every `component` and `renders` read as OXC reads it. A source
/// without either word comes back as it is, without a parse.
///
/// # Errors
///
/// Returns the first error in a source with one of these words, or a refusal of a word that has no
/// reading OXC agrees with.
pub fn settle_components(source: &str, overlay: Overlay) -> Result<Overlay, ProjectionError> {
    if overlay.components().is_empty() || overlay.components().settled {
        return Ok(overlay);
    }
    let first_word = overlay.components().renders.first().map_or(0, |renders| renders.word);
    let mut scanned = Some(overlay);
    ComponentReadings::settle(|readings, after_rejection| {
        let overlay = match scanned.take() {
            Some(overlay) => overlay,
            None => match scan_for_parser_with_readings(source, Some(readings)) {
                Ok(overlay) => overlay,
                Err(failure) => {
                    let at = failure.error.byte_offset().unwrap_or(u32::MAX);
                    let error = first_error(&failure.components, at, source);
                    let result = Err(error.unwrap_or(failure.error));
                    return Ok(ComponentAttempt::Rejected { result, at, word: None });
                }
            },
        };
        read(source, overlay, readings, after_rejection)
    })?
    .unwrap_or(Err(contradicted(first_word)))
}

const fn contradicted(word: u32) -> ProjectionError {
    ProjectionError::UnsupportedSyntax { offset: word, construct: "`renders` type" }
}

fn first_error(components: &ComponentSyntax, at: u32, source: &str) -> Option<ProjectionError> {
    let error = *components.errors_before(at).first()?;
    Some(ProjectionError::InvalidSyntax { span: error.span, message: error.message(source) })
}

type Settled = Result<Overlay, ProjectionError>;

/// Parses one reading of `source`.
fn read(
    source: &str,
    mut overlay: Overlay,
    readings: &ComponentReadings,
    after_rejection: bool,
) -> Result<ComponentAttempt<Settled>, ProjectionError> {
    let projection = project_for_parser(source, &overlay)?;
    let projected = ProjectedComponents::new(overlay.components(), &projection)?;
    let contract = ComponentContract {
        names: &projected.names,
        operators: &projected.operators,
        type_names: &projected.words,
    };
    let tree = match read_component_tree(projection.source(), contract) {
        Ok(tree) => tree,
        Err(ComponentRejection { message, at }) => {
            let span = at.and_then(|at| authored_error(&at, overlay.components(), &projection));
            let at = span.map_or(u32::MAX, |span| span.start);
            let error = first_error(overlay.components(), at, source).unwrap_or_else(|| {
                let end = overlay.view().source_len;
                let span = span.unwrap_or(ByteSpan::new(end, end));
                ProjectionError::InvalidSyntax { span, message }
            });
            let word = readings.doubtful_word(overlay.components(), at);
            return Ok(ComponentAttempt::Rejected { result: Err(error), at, word });
        }
    };

    let segments = projection.view().segments;
    let operand = |operand: &Option<RendersOperand>| operand.map(|it| (it.valid, it.end));
    let operands = tree.report.operands.iter().map(operand).collect::<Vec<_>>();
    let parsed = ParsedComponents {
        declared: &tree.report.declared,
        operands: &operands,
        type_names: &tree.report.type_names,
    };
    match compare_readings(overlay.components_mut(), parsed, readings, segments)? {
        ReadingVerdict::Misread(more) => return Ok(ComponentAttempt::Misread(more)),
        ReadingVerdict::Contradicted if after_rejection => {
            return Ok(ComponentAttempt::Contradicted);
        }
        ReadingVerdict::Contradicted => {
            let word = readings.flipped_renders.first().copied().unwrap_or_default();
            return Ok(ComponentAttempt::Finished(Err(contradicted(word))));
        }
        ReadingVerdict::Confirmed => {}
    }
    let settled = record_tree(source, overlay.components_mut(), &tree, segments);
    Ok(ComponentAttempt::Finished(settled.map(|()| overlay)))
}

/// Keeps what only the tree says about each component and `renders` type.
fn record_tree(
    source: &str,
    components: &mut ComponentSyntax,
    tree: &ComponentTree,
    segments: &[ProjectionSegment],
) -> Result<(), ProjectionError> {
    let operators = (0..components.renders.len())
        .filter(|&index| components.renders[index].reading.is_operator())
        .collect::<Vec<_>>();
    for &operator in &tree.in_condition {
        components.renders[operators[operator]].in_condition = true;
    }
    let names = tree.type_parameters.iter();
    components.type_parameters =
        names.filter_map(|&name| map_endpoint(segments, name, true)).collect();
    components.type_parameters.sort_unstable();

    let mut bindings = vec![None; components.parameters.len()];
    for (declaration, function) in tree.functions.iter().enumerate() {
        if let Some(function) = function {
            bind_parameters(components, declaration, function, segments, &mut bindings);
        }
    }
    let found = bindings.iter().map(Option::is_some).collect::<Vec<_>>();
    if let Some(error) = components.errors_in_tree(&found).first() {
        let message = error.message(source);
        return Err(ProjectionError::InvalidSyntax { span: error.span, message });
    }

    let counts = parameter_counts(components);
    for ((declaration, function), count) in
        components.declarations.iter_mut().zip(&tree.functions).zip(counts)
    {
        let header = function.as_ref().filter(|function| function.parameters.len() == count);
        let (parameters, body) = header
            .and_then(|function| {
                let parameters = authored_span(&function.parameter_list, segments)?;
                Some((parameters, authored_span(function.body.as_ref()?, segments)?))
            })
            .ok_or_else(|| unread_header(declaration))?;
        declaration.parameters = parameters;
        declaration.body = body;
    }
    for (parameter, binding) in components.parameters.iter_mut().zip(bindings) {
        let declaration = &components.declarations[parameter.component as usize];
        parameter.binding = binding.ok_or_else(|| unread_header(declaration))?;
    }
    components.settled = true;
    Ok(())
}

/// Pairs the parameters of `function` with those the scan found for `declaration`.
fn bind_parameters(
    components: &ComponentSyntax,
    declaration: usize,
    function: &ComponentFunction,
    segments: &[ProjectionSegment],
    bindings: &mut [Option<ParameterBinding>],
) {
    let is_alone = function.parameters.len() == 1;
    for parameter in &function.parameters {
        let Some(binding) = authored_span(&parameter.binding, segments) else {
            continue;
        };
        let records = &components.parameters;
        let Ok(index) = records.binary_search_by_key(&binding.start, |record| record.local) else {
            continue;
        };
        let record = &records[index];
        if record.component as usize != declaration {
            continue;
        }
        let layout = match parameter.shape {
            ParameterShape::NameOfObjectType
                if is_alone && record.kind == ComponentParameterKind::Shorthand =>
            {
                ParameterLayout::LoneObjectType
            }
            ParameterShape::NestedPattern => ParameterLayout::NestedPattern,
            _ => ParameterLayout::Same,
        };
        // A missing type is an error of its own.
        let annotation = parameter.annotation.as_ref();
        let annotation = annotation.and_then(|annotation| authored_span(annotation, segments));
        let annotation = annotation.unwrap_or_default();
        bindings[index] = Some(ParameterBinding { end: binding.end, annotation, layout });
    }
}

/// A header in which the scan and OXC disagree about the parameters.
const fn unread_header(declaration: &ComponentDeclaration) -> ProjectionError {
    ProjectionError::UnsupportedSyntax {
        offset: declaration.keyword,
        construct: "`component` declaration",
    }
}

fn parameter_counts(components: &ComponentSyntax) -> Vec<usize> {
    let mut counts = vec![0; components.declarations.len()];
    for parameter in &components.parameters {
        counts[parameter.component as usize] += 1;
    }
    counts
}

fn authored_span(projected: &Range<u32>, segments: &[ProjectionSegment]) -> Option<ByteSpan> {
    let start = map_endpoint(segments, projected.start, true)?;
    let end = map_endpoint(segments, projected.end, false)?;
    (start <= end).then(|| ByteSpan::new(start, end))
}

/// The authored place of an error, or `None` where it is about generated text only.
fn authored_error(
    projected: &Range<u32>,
    components: &ComponentSyntax,
    projection: &ParserProjection,
) -> Option<ByteSpan> {
    let start = authored_point(projected.start, components, projection)?;
    let end = map_endpoint(projection.view().segments, projected.end, false);
    Some(ByteSpan::new(start, end.filter(|&end| end > start).unwrap_or(start)))
}

/// The authored offset of a projected one. The text written for `component` and `renders` stands
/// for these words.
fn authored_point(
    point: u32,
    components: &ComponentSyntax,
    projection: &ParserProjection,
) -> Option<u32> {
    let segments = projection.view().segments;
    map_endpoint(segments, point, true)
        .or_else(|| {
            let edits = projection.component_edits();
            let index = edits.partition_point(|start| *start <= point).checked_sub(1)?;
            let edit = components.edits.get(index)?;
            (point <= edits[index] + edit.kind.projected_len()).then_some(edit.span.start)
        })
        .or_else(|| map_endpoint(segments, point, false))
}

/// Finds what stands for components in a formatted projection with this
/// [`component_marker`](tsrx_syntax::FormatProjection::component_marker).
///
/// # Errors
///
/// Returns [`FormatError::Parse`] when `formatted` isn't valid TSX.
pub fn find_component_sites(formatted: &str, marker: char) -> Result<ComponentSites, FormatError> {
    let found = find_formatted_components(formatted, marker)?;
    let span = |range: Range<u32>| ByteSpan::new(range.start, range.end);
    let functions = found.functions.into_iter().map(|site| {
        let parameters = site.function.parameters.into_iter().map(|parameter| ParameterSite {
            annotation: parameter.annotation.map_or(parameter.binding.end, |it| it.start),
            binding: span(parameter.binding),
        });
        FunctionSite {
            start: site.start,
            name: span(site.name),
            parameters: parameters.collect(),
            body: site.function.body.map_or(site.end, |body| body.start),
        }
    });
    let operators = found.operators.into_iter().map(|site| OperatorSite {
        colon: site.colon,
        start: site.start,
        operand: span(site.operand),
    });
    Ok(ComponentSites { functions: functions.collect(), operators: operators.collect() })
}
