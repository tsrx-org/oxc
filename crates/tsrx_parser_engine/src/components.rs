//! Reporting the errors of `component` declarations and `renders` types as `@tsrx/core` does, at
//! their authored places.

use oxc_adapter::parser::render_diagnostic_codeframes;
use tsrx_syntax::{
    ComponentEdit, ComponentError, ComponentSyntax, OPTIONAL_PATTERN_MESSAGE, ParserProjection,
    ProjectionSegment,
};
use tsrx_tape_schema::{
    DiagnosticPhase, DiagnosticRecord, DiagnosticSeverity, DiagnosticTable, TapeSpan,
};

use crate::{
    TsrxParseError,
    projection::{map_affine_span, map_endpoint},
    results::append_diagnostics,
};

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
pub(super) fn merge_failure(
    errors: &mut DiagnosticTable,
    components: &ComponentSyntax,
    at: u32,
    filename: &str,
    source: &str,
) -> Result<(), TsrxParseError> {
    let reported = components.errors_before(at);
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
