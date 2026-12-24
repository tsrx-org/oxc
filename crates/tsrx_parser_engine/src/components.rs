//! Holding what the scan took for `component` declarations and `renders` types against what OXC
//! read there, and reporting their errors as `@tsrx/core` does.
//!
//! `component` and `renders` are also plain names, and the tokens around a `renders` don't always
//! say which one it is. The scan writes its best reading into the projection. Where OXC read
//! something else, or stopped at the word, the pipeline scans again with the other reading.

use oxc_adapter::{ComponentContract, ComponentReport, parser::render_diagnostic_codeframes};
use tsrx_syntax::{
    ComponentEdit, ComponentError, ComponentErrorKind, ComponentReadings, ComponentSyntax,
    OPTIONAL_PATTERN_MESSAGE, ParserProjection, ProjectionSegment, RendersOperator, RendersReading,
};
use tsrx_tape_schema::{
    DiagnosticPhase, DiagnosticRecord, DiagnosticSeverity, DiagnosticTable, TapeSpan,
};

use crate::{
    TsrxParseError,
    projection::{map_affine_span, map_endpoint, project_authored_start},
    results::append_diagnostics,
};

/// How many times one source is scanned again after OXC stopped at a `renders`. Each time settles
/// one word, so only a file with more misleading words than this keeps an earlier error.
pub(super) const REREAD_LIMIT: usize = 32;

/// Whether a file of this name can hold `component` declarations and `renders` types. TypeScript
/// and JavaScript files can't, as in `@tsrx/core`.
pub(super) fn allows_component_syntax(filename: &str) -> bool {
    let stem = filename.strip_suffix('x').unwrap_or(filename);
    let Some(stem) = stem.strip_suffix("ts").or_else(|| stem.strip_suffix("js")) else {
        // `.cts`, `.mjs` and the like have no `x` form, but core's pattern allows one.
        return true;
    };
    let stem = stem.strip_suffix(['c', 'm']).unwrap_or(stem);
    !stem.ends_with('.')
}

/// The projected offsets of the words the scan read as `component` or `renders` syntax.
pub(super) struct ProjectedComponents {
    names: Vec<u32>,
    operators: Vec<u32>,
    words: Vec<u32>,
}

impl ProjectedComponents {
    pub(super) fn new(
        components: &ComponentSyntax,
        projection: &ParserProjection,
    ) -> Result<Self, TsrxParseError> {
        let segments = projection.view().segments;
        let project = |offset| {
            project_authored_start(segments, offset)
                .ok_or(TsrxParseError::Unsupported("component word is outside the projection"))
        };
        let names = components
            .declarations
            .iter()
            .map(|declaration| project(declaration.name.start))
            .collect::<Result<Vec<_>, _>>()?;
        let operators = components
            .edits
            .iter()
            .zip(projection.component_edits())
            .filter_map(|(edit, &start)| Some(start + edit.kind.operator_offset()?))
            .collect::<Vec<_>>();
        let words = components
            .renders
            .iter()
            .filter(|renders| is_checked_name(renders))
            .map(|renders| project(renders.word))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { names, operators, words })
    }

    pub(super) fn contract(&self) -> ComponentContract<'_> {
        ComponentContract {
            names: &self.names,
            operators: &self.operators,
            type_names: &self.words,
        }
    }
}

/// Whether the scan read this `renders` as a name that can't be a type's name.
const fn is_checked_name(renders: &RendersOperator) -> bool {
    matches!(renders.reading, RendersReading::Name)
}

/// What a parse says about the scan's readings.
pub(super) enum Verdict {
    Confirmed,
    /// Readings to take the other way.
    Misread(ComponentReadings),
    /// OXC takes a word one way where it can be read the other way only.
    Contradicted,
}

/// Compares the scan's readings with OXC's, and keeps OXC's word on each `renders` operand.
pub(super) fn settle_readings(
    components: &mut ComponentSyntax,
    report: &ComponentReport,
    readings: &ComponentReadings,
    segments: &[ProjectionSegment],
) -> Result<Verdict, TsrxParseError> {
    let mut misread = ComponentReadings::default();
    let mut contradicted = false;
    for (declaration, declared) in components.declarations.iter().zip(&report.declared) {
        if !declared {
            misread.component_names.push(declaration.keyword);
        }
    }
    let mut operands = report.operands.iter();
    let mut type_names = report.type_names.iter();
    for renders in &mut components.renders {
        let wrong = if renders.reading.is_operator() {
            match operands.next().copied().flatten() {
                Some(operand) => {
                    renders.valid = operand.valid;
                    renders.operand.end = map_endpoint(segments, operand.end, false).ok_or(
                        TsrxParseError::Unsupported("`renders` operand ends in generated text"),
                    )?;
                    false
                }
                None => renders.reading != RendersReading::Clause,
            }
        } else {
            is_checked_name(renders) && type_names.next().copied().unwrap_or_default()
        };
        if wrong {
            if readings.flipped_renders.binary_search(&renders.word).is_ok() {
                contradicted = true;
            } else {
                misread.flipped_renders.push(renders.word);
            }
        }
    }
    Ok(if !misread.component_names.is_empty() || !misread.flipped_renders.is_empty() {
        Verdict::Misread(misread)
    } else if contradicted {
        Verdict::Contradicted
    } else {
        Verdict::Confirmed
    })
}

/// The `renders` whose reading can be why the parse stopped at the authored offset `at`.
pub(super) fn doubtful_word(
    components: &ComponentSyntax,
    readings: &ComponentReadings,
    at: u32,
) -> Option<u32> {
    components
        .renders
        .iter()
        .rfind(|renders| {
            renders.word <= at
                && at < renders.doubtful_end
                && renders.reading != RendersReading::Clause
                && readings.flipped_renders.binary_search(&renders.word).is_err()
        })
        .map(|renders| renders.word)
}

pub(super) fn add_readings(readings: &mut ComponentReadings, more: ComponentReadings) {
    for (words, more) in [
        (&mut readings.component_names, more.component_names),
        (&mut readings.flipped_renders, more.flipped_renders),
    ] {
        words.extend(more);
        words.sort_unstable();
        words.dedup();
    }
}

/// Where the text written for `component` and `renders` came from. No segment covers it, so an
/// error at it would otherwise have no authored place.
#[derive(Clone, Copy, Default)]
pub(super) struct ComponentText<'a> {
    edits: &'a [ComponentEdit],
    starts: &'a [u32],
}

impl<'a> ComponentText<'a> {
    pub(super) fn new(components: &'a ComponentSyntax, projection: &'a ParserProjection) -> Self {
        Self { edits: &components.edits, starts: projection.component_edits() }
    }

    fn endpoint(self, segments: &[ProjectionSegment], point: u32, is_start: bool) -> Option<u32> {
        map_endpoint(segments, point, is_start).or_else(|| {
            let index = self.starts.partition_point(|start| *start <= point).checked_sub(1)?;
            let (start, edit) = (*self.starts.get(index)?, self.edits.get(index)?);
            (point <= start + edit.kind.projected_len()).then_some(if is_start || point == start {
                edit.span.start
            } else {
                edit.span.end
            })
        })
    }

    /// The authored span of the exported declaration at `span`, when it is a component.
    pub(super) fn declaration_span(
        self,
        segments: &[ProjectionSegment],
        span: TapeSpan,
    ) -> Option<TapeSpan> {
        self.starts.binary_search(&span.start).ok()?;
        self.authored_span(segments, span)
    }

    /// The authored span of a projected one, whose ends can be in different segments or in the
    /// text of an edit.
    pub(super) fn authored_span(
        self,
        segments: &[ProjectionSegment],
        span: TapeSpan,
    ) -> Option<TapeSpan> {
        map_affine_span(segments, span).or_else(|| {
            if self.edits.is_empty() {
                return None;
            }
            let start = self
                .endpoint(segments, span.start, true)
                .or_else(|| map_endpoint(segments, span.start, false))?;
            let end = if span.start == span.end {
                start
            } else {
                self.endpoint(segments, span.end, false)?
            };
            (start <= end).then(|| TapeSpan::new(start, end))
        })
    }
}

/// The authored offset of the first error in `projected`, or the end of the source when it has no
/// authored place.
pub(super) fn first_error_offset(
    projected: &DiagnosticTable,
    segments: &[ProjectionSegment],
    text: ComponentText<'_>,
) -> u32 {
    projected
        .records()
        .first()
        .and_then(|record| projected.labels(record.labels))
        .and_then(|labels| labels.iter().find(|label| label.primary).or_else(|| labels.first()))
        .and_then(|label| text.authored_span(segments, label.span))
        .map_or(u32::MAX, |span| span.start)
}

/// Drops the errors about parameters that the tree doesn't have, and those about a token after a
/// parameter that OXC read past. The scan lost track of the header there.
pub(super) fn errors_in_tree(
    components: &ComponentSyntax,
    parameters: &[bool],
) -> Vec<ComponentError> {
    components.errors_in_reading_order(|error| {
        error.parameter.is_none_or(|parameter| {
            error.kind != ComponentErrorKind::UnexpectedToken
                && parameters.get(parameter as usize).copied().unwrap_or_default()
        })
    })
}

/// Adds the errors of a header or a `renders` type to the errors of a parse that kept its tree, in
/// source order. Returns whether core's parser stops at the last one.
pub(super) fn merge_errors(
    errors: &mut DiagnosticTable,
    components: &[ComponentError],
    filename: &str,
    source: &str,
) -> Result<bool, TsrxParseError> {
    if components.is_empty() {
        return Ok(false);
    }
    let fatal = components.last().filter(|error| error.kind.is_fatal());
    let mut others = std::mem::take(errors);
    let mut starts = others
        .records()
        .iter()
        .map(|record| {
            others
                .labels(record.labels)
                .and_then(|labels| labels.iter().map(|label| label.span.start).min())
                .unwrap_or(u32::MAX)
        })
        .collect::<Vec<_>>()
        .into_iter();
    let mut next = starts.next();
    let mut merged = DiagnosticTable::default();
    let mut take = 0;
    let mut placed = Vec::with_capacity(components.len());
    for error in components {
        while let Some(start) = next
            && start < error.span.start
        {
            take += 1;
            next = starts.next();
        }
        placed.push((take, *error));
    }
    let kept = if fatal.is_some() { take } else { others.len() };
    append_diagnostics(&mut merged, &mut others, kept, |merged, index| {
        for (_, error) in placed.iter().filter(|(at, _)| *at == index) {
            push_component_error(merged, *error, source)?;
        }
        Ok(())
    })?;
    render_diagnostic_codeframes(filename, source, &mut merged).map_err(TsrxParseError::from)?;
    *errors = merged;
    Ok(fatal.is_some())
}

/// Adds what core's parser reports before `at`, where the parse stopped, to the errors of a parse
/// without a tree. Core can stop at one of these first.
///
/// Without a tree, nothing says whether a doubtful `renders` is an operator, so what follows one
/// isn't reported: it may be the argument of a call.
pub(super) fn merge_failure(
    errors: &mut DiagnosticTable,
    components: &ComponentSyntax,
    at: u32,
    filename: &str,
    source: &str,
) -> Result<(), TsrxParseError> {
    let doubtful = |error: &ComponentError| {
        error.kind == ComponentErrorKind::RendersOperand
            && components
                .renders
                .iter()
                .any(|renders| !renders.certain && renders.operand.start == error.span.start)
    };
    let reported =
        components.errors_in_reading_order(|error| error.read_to <= at && !doubtful(error));
    if reported.is_empty() {
        return Ok(());
    }
    let fatal = reported.last().is_some_and(|error| error.kind.is_fatal());
    let mut others = std::mem::take(errors);
    let kept = if fatal { 0 } else { others.len() };
    append_diagnostics(errors, &mut others, kept, |errors, index| {
        if index == 0 {
            for error in &reported {
                push_component_error(errors, *error, source)?;
            }
        }
        Ok(())
    })?;
    render_diagnostic_codeframes(filename, source, errors).map_err(TsrxParseError::from)
}

/// Whether a diagnostic is one of those [`merge_errors`] adds. The ones that come with a tree are
/// those core's parser reads on after.
pub(super) fn is_component_error(errors: &DiagnosticTable, record: &DiagnosticRecord) -> bool {
    errors.optional_string(record.code_scope) == Some("TSRX")
        && errors
            .optional_string(record.code_number)
            .is_some_and(|number| number.starts_with("400"))
        || errors.string(record.message) == Some(OPTIONAL_PATTERN_MESSAGE)
}

/// Adds the `component` and `renders` errors of the repaired source of an editor snapshot, at the
/// spans that `map_span` gives for them in the authored one.
pub(super) fn carry_component_errors(
    errors: &mut DiagnosticTable,
    repaired: &DiagnosticTable,
    map_span: impl Fn(TapeSpan) -> Result<TapeSpan, TsrxParseError>,
    filename: &str,
    source: &str,
) -> Result<(), TsrxParseError> {
    for record in repaired.records() {
        if !is_component_error(repaired, record) {
            continue;
        }
        let missing = || TsrxParseError::Unsupported("`component` diagnostic is incomplete");
        let label =
            repaired.labels(record.labels).and_then(|labels| labels.first()).ok_or_else(missing)?;
        push_error(
            errors,
            map_span(label.span)?,
            repaired.string(record.message).ok_or_else(missing)?,
            (
                repaired.optional_string(record.code_scope).ok_or_else(missing)?,
                repaired.optional_string(record.code_number).ok_or_else(missing)?,
            ),
        )?;
    }
    render_diagnostic_codeframes(filename, source, errors).map_err(TsrxParseError::from)
}

fn push_component_error(
    errors: &mut DiagnosticTable,
    error: ComponentError,
    source: &str,
) -> Result<(), TsrxParseError> {
    let span = TapeSpan::new(error.span.start, error.span.end);
    push_error(errors, span, &error.message(source), error.kind.code())
}

fn push_error(
    errors: &mut DiagnosticTable,
    span: TapeSpan,
    message: &str,
    (scope, number): (&str, &str),
) -> Result<(), TsrxParseError> {
    let labels = errors.append_labels([(span, None, true)])?;
    errors.push_diagnostic(
        DiagnosticPhase::Grammar,
        DiagnosticSeverity::Error,
        message,
        labels,
        None,
        None,
        Some(scope),
        Some(number),
        None,
        None,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::allows_component_syntax;

    #[test]
    fn component_syntax_is_for_files_other_than_typescript_and_javascript() {
        for name in ["App.tsrx", "App", "", "a.ts.tsrx", "ts", "events", "a.vue"] {
            assert!(allows_component_syntax(name), "{name}");
        }
        for name in ["a.ts", "a.tsx", "a.js", "a.jsx", "a.cts", "a.mts", "a.cjs", "a.mjs", "a.d.ts"]
        {
            assert!(!allows_component_syntax(name), "{name}");
        }
    }
}
