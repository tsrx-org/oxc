//! The UTF-8 route: scan for TSRX syntax, then either hand the source straight to OXC or project
//! it, parse it, and reconstruct the authored tree from the result.

use oxc_adapter::{
    DYNAMIC_TAG_EXPRESSION_MESSAGE, DynamicTagContract, InvalidDynamicTag,
    parser::{
        ProjectedParseRecovery, ProjectedParseRequest, ProjectedParseResult, RejectionMetadata,
        RejectionModuleNames, parse_failed_tsrx_metadata, parse_to_projected_tape,
        parse_to_projected_tape_program_only, render_diagnostic_codeframes,
    },
};
use tsrx_syntax::{
    ComponentReadings, ImplicitClose, Overlay, OverlayView, PARSER_RECOVERY_DIAGNOSTIC,
    ProjectionError, ProjectionView, SyntheticAnchor, project_for_parser, recover_for_parser,
    scan_for_parser_with_readings,
};
use tsrx_tape_schema::{
    CommentTable, DiagnosticPhase, DiagnosticSeverity, DiagnosticTable, FlatTape, ModuleTable,
    TapeSpan,
};

use crate::{
    TsrxParseError, TsrxParseOptions, TsrxParseRecovery, TsrxParseResult,
    components::{
        ComponentText, ProjectedComponents, REREAD_LIMIT, Verdict, add_readings,
        allows_component_syntax, doubtful_word, errors_in_tree, first_error_offset, merge_errors,
        merge_failure, settle_readings,
    },
    grammar_result::{
        authored_grammar_result, grammar_result, grammar_result_with_rejection_module_names,
        projection_grammar_result,
    },
    lexical, projection,
    reconstruct::{
        RecoverableDiagnostic, collect_multiple_output_diagnostics, finalize_reachable_spans,
        reconstruct_components, reconstruct_projected, restore_jsx_text_gts,
    },
    recovery,
    results::{reconstruct_diagnostics, reconstruct_module},
    utf16_result::Utf16WorkObserver,
};

pub(super) fn parse_tsrx_utf8_source<W: Utf16WorkObserver>(
    source: &str,
    options: TsrxParseOptions<'_>,
    defer_compaction: bool,
    retain_rejection_module_names: bool,
    retain_module: bool,
    observer: &mut W,
) -> Result<TsrxParseResult, TsrxParseError> {
    let recovery_source = (options.recovery == TsrxParseRecovery::Editor)
        .then(|| recover_for_parser(source).map_err(TsrxParseError::from))
        .transpose()?
        .flatten();
    let Some(recovery_source) = recovery_source else {
        return parse_tsrx_utf8_source_once(
            source,
            options,
            defer_compaction,
            retain_rejection_module_names,
            retain_module,
            observer,
        );
    };
    let failure = grammar_result(
        source,
        options.filename,
        CommentTable::default(),
        PARSER_RECOVERY_DIAGNOSTIC,
        Some(TapeSpan::new(
            recovery_source.diagnostic_offset(),
            recovery_source.diagnostic_offset(),
        )),
    )?;
    let mut recovery_options = options;
    recovery_options.recovery = TsrxParseRecovery::None;
    recovery_options.show_semantic_errors = false;
    let Ok(recovered) = parse_tsrx_utf8_source_once(
        recovery_source.source(),
        recovery_options,
        defer_compaction,
        retain_rejection_module_names,
        retain_module,
        observer,
    ) else {
        return Ok(failure);
    };
    recovery::finish(recovered, failure, &recovery_source, source, options.filename)
}

/// Records the recoverable multiple-output grammar diagnostics on a result that keeps its
/// reconstructed `Program`, rendering their codeframes against the authored source.
pub(super) fn push_multiple_output_diagnostics(
    errors: &mut DiagnosticTable,
    diagnostics: &[RecoverableDiagnostic],
    filename: &str,
    source: &str,
) -> Result<(), TsrxParseError> {
    for diagnostic in diagnostics {
        let labels = errors.append_labels([(
            TapeSpan::new(diagnostic.span.start, diagnostic.span.end),
            None,
            true,
        )])?;
        errors.push_diagnostic(
            DiagnosticPhase::Grammar,
            DiagnosticSeverity::Error,
            diagnostic.message,
            labels,
            None,
            None,
            None,
            None,
            None,
            None,
        )?;
    }
    if !diagnostics.is_empty() {
        render_diagnostic_codeframes(filename, source, errors).map_err(TsrxParseError::from)?;
    }
    Ok(())
}

/// Records `@tsrx/core`'s recoverable `Unclosed tag` diagnostic for each element a `}` closed
/// before its closing tag, innermost first, at that `}`.
fn push_unclosed_tag_diagnostics(
    errors: &mut DiagnosticTable,
    closes: &[ImplicitClose],
    filename: &str,
    source: &str,
) -> Result<(), TsrxParseError> {
    for close in closes {
        let labels =
            errors.append_labels([(TapeSpan::new(close.offset, close.offset + 1), None, true)])?;
        errors.push_diagnostic(
            DiagnosticPhase::Grammar,
            DiagnosticSeverity::Error,
            &close.message(source),
            labels,
            None,
            None,
            None,
            None,
            None,
            None,
        )?;
    }
    render_diagnostic_codeframes(filename, source, errors).map_err(TsrxParseError::from)
}

/// Records one recoverable diagnostic per dynamic tag whose expression isn't an allowed form, as
/// `@tsrx/core` reports it: at the invalid part of the opening tag's expression, with its message.
///
/// The part's ends are authored tokens, so each maps back on its own even when the part spans a
/// nested template the projection rewrote. Should either end sit in generated text, the whole
/// authored expression stands in for it, without the whitespace around it, as core reports it.
fn push_invalid_dynamic_tag_diagnostics(
    source: &str,
    errors: &mut DiagnosticTable,
    invalid: &[InvalidDynamicTag],
    segments: &[tsrx_syntax::ProjectionSegment],
    overlay: OverlayView<'_>,
) -> Result<(), TsrxParseError> {
    for tag in invalid {
        let expression =
            overlay.dynamic_tags.get(tag.index).map(|dynamic| dynamic.expression).ok_or(
                TsrxParseError::Unsupported("invalid dynamic tag has no authored expression"),
            )?;
        let start = projection::map_endpoint(segments, tag.start, true);
        let end = projection::map_endpoint(segments, tag.end, false);
        let span = match (start, end) {
            (Some(start), Some(end)) if start <= end => TapeSpan::new(start, end),
            _ => {
                let text = &source[expression.start as usize..expression.end as usize];
                let width = |text: &str| {
                    u32::try_from(text.len())
                        .map_err(|_| TsrxParseError::Unsupported("source above 4 GiB"))
                };
                let start = expression.start + width(text)? - width(text.trim_start())?;
                TapeSpan::new(start, start + width(text.trim())?)
            }
        };
        let labels = errors.append_labels([(span, None, true)])?;
        errors.push_diagnostic(
            DiagnosticPhase::Grammar,
            DiagnosticSeverity::Error,
            DYNAMIC_TAG_EXPRESSION_MESSAGE,
            labels,
            None,
            None,
            None,
            None,
            None,
            None,
        )?;
    }
    Ok(())
}

/// How one scan reads the `component` and `renders` words of a source.
#[derive(Clone, Copy)]
struct Reading<'a> {
    /// `None` where neither word has a meaning of its own.
    words: Option<&'a ComponentReadings>,
    /// Whether the parse stopped with an earlier reading.
    after_rejection: bool,
}

/// What one scan and parse of a source came to.
enum Attempt {
    Finished(TsrxParseResult),
    /// OXC read a `component` or `renders` another way than the scan did.
    Misread(ComponentReadings),
    /// The parse stopped at this authored offset. It can be because of how the scan read the
    /// `renders` at the other one.
    Rejected(TsrxParseResult, u32, Option<u32>),
}

/// Parses `source`, again where the scan read a `component` or `renders` the wrong way. A source
/// without either word is always scanned and parsed once.
fn parse_tsrx_utf8_source_once<W: Utf16WorkObserver>(
    source: &str,
    options: TsrxParseOptions<'_>,
    defer_compaction: bool,
    retain_rejection_module_names: bool,
    retain_module: bool,
    observer: &mut W,
) -> Result<TsrxParseResult, TsrxParseError> {
    let component_syntax = allows_component_syntax(options.filename);
    let mut readings = ComponentReadings::default();
    let mut rejected: Option<(TsrxParseResult, u32)> = None;
    let mut rereads = 0;
    loop {
        let attempt = parse_with_readings(
            source,
            options,
            Reading {
                words: component_syntax.then_some(&readings),
                after_rejection: rejected.is_some(),
            },
            defer_compaction,
            retain_rejection_module_names,
            retain_module,
            observer,
        )?;
        match (attempt, rejected.take()) {
            (Attempt::Finished(result), _) => return Ok(result),
            (Attempt::Misread(more), earlier) => {
                if more == ComponentReadings::default() {
                    let (earlier, _) = earlier.ok_or(TsrxParseError::Unsupported(
                        "a `renders` type has two contradicting readings",
                    ))?;
                    return Ok(earlier);
                }
                add_readings(&mut readings, more);
                rejected = earlier;
            }
            (Attempt::Rejected(result, at, word), earlier) => {
                // A reading is better when the parse gets further with it.
                let (best, stopped) = match earlier {
                    Some((earlier, stopped)) if at <= stopped => (earlier, stopped),
                    _ => (result, at),
                };
                rereads += 1;
                let Some(word) = word.filter(|_| at >= stopped && rereads <= REREAD_LIMIT) else {
                    return Ok(best);
                };
                add_readings(
                    &mut readings,
                    ComponentReadings { flipped_renders: vec![word], ..Default::default() },
                );
                rejected = Some((best, stopped));
            }
        }
    }
}

fn parse_with_readings<W: Utf16WorkObserver>(
    source: &str,
    options: TsrxParseOptions<'_>,
    reading: Reading<'_>,
    defer_compaction: bool,
    retain_rejection_module_names: bool,
    retain_module: bool,
    observer: &mut W,
) -> Result<Attempt, TsrxParseError> {
    observer.record_scan();
    let overlay = match scan_for_parser_with_readings(source, reading.words) {
        Ok(overlay) => overlay,
        Err(failure) => {
            let mut result = projection_grammar_result(
                source,
                options.filename,
                &failure.error,
                retain_rejection_module_names,
            )?;
            // An element or a block without an end is reported at its start, once everything in it
            // has been read.
            let at = match failure.error {
                ProjectionError::UnsupportedSyntax { offset, .. }
                | ProjectionError::MalformedSyntax { offset, .. } => offset,
                _ => u32::MAX,
            };
            merge_failure(&mut result.errors, &failure.components, at, options.filename, source)?;
            return Ok(Attempt::Rejected(result, at, None));
        }
    };
    let overlay_view = overlay.view();
    projection::validate_overlay(overlay_view)?;
    if overlay_view.tokens.is_empty()
        && overlay_view.dynamic_tags.is_empty()
        && overlay_view.style_blocks.is_empty()
        && overlay_view.script_blocks.is_empty()
        && overlay_view.jsx_text_comments.is_empty()
        && overlay_view.jsx_text_gts.is_empty()
        && overlay_view.parser_shorthand_attributes.is_empty()
        && overlay_view.components.is_empty()
    {
        return parse_direct(
            source,
            options,
            retain_rejection_module_names,
            retain_module,
            observer,
        )
        .map(Attempt::Finished);
    }
    parse_projected(
        source,
        options,
        overlay,
        reading,
        defer_compaction,
        retain_rejection_module_names,
        retain_module,
        observer,
    )
}

fn parse_direct<W: Utf16WorkObserver>(
    source: &str,
    options: TsrxParseOptions<'_>,
    retain_rejection_module_names: bool,
    retain_module: bool,
    observer: &mut W,
) -> Result<TsrxParseResult, TsrxParseError> {
    let request = ProjectedParseRequest {
        filename: options.filename,
        source,
        source_type: options.source_type,
        include_ts_fields: options.include_ts_fields,
        ranges: options.ranges,
        preserve_parens: options.preserve_parens,
        show_semantic_errors: options.show_semantic_errors,
        recovery: if options.recovery == TsrxParseRecovery::Editor {
            ProjectedParseRecovery::Editor
        } else {
            ProjectedParseRecovery::None
        },
        rejection_metadata: rejection_metadata(retain_rejection_module_names),
        dynamic_tags: None,
        synthetic_callee_spans: &[],
        components: None,
    };
    let parsed = if retain_module {
        parse_to_projected_tape(request)
    } else {
        parse_to_projected_tape_program_only(request)
    }
    .map_err(TsrxParseError::from)?;
    if let Some(tape) = parsed.program.as_ref() {
        observer.record_tape(tape);
    }
    require_one_oxc_parse(parsed.parse_count)?;
    let mut errors = parsed.errors;
    let suppressed_diagnostics = parsed.suppressed_diagnostics;
    render_diagnostic_codeframes(options.filename, source, &mut errors)
        .map_err(TsrxParseError::from)?;
    if parsed.syntax_failed && parsed.program.is_none() {
        return TsrxParseResult::failed_with_rejection_module_names(
            parsed.comments,
            errors,
            suppressed_diagnostics,
            parsed.rejection_module_names,
        );
    }
    let program = parsed.program.ok_or(TsrxParseError::Unsupported("missing direct Program"))?;
    let module = if retain_module {
        Some(parsed.module.ok_or(TsrxParseError::Unsupported("missing direct module record"))?)
    } else {
        None
    };
    let build_result =
        if parsed.syntax_failed { TsrxParseResult::recovered } else { TsrxParseResult::complete };
    Ok(build_result(
        program,
        module,
        parsed.comments,
        errors,
        suppressed_diagnostics,
        false,
        parsed.rejection_module_names,
    ))
}

// Keeping the parse, authored-coordinate repair, and fail-closed exits together makes the exact
// one-OXC-parse invariant auditable; splitting this pipeline would obscure its ordered ownership.
#[expect(
    clippy::too_many_lines,
    reason = "the projected parse is one linear pipeline; splitting it would hide the stage order rather than clarify it"
)]
#[expect(clippy::too_many_arguments, reason = "the options of a parse and its scan")]
fn parse_projected<W: Utf16WorkObserver>(
    source: &str,
    options: TsrxParseOptions<'_>,
    mut overlay: Overlay,
    reading: Reading<'_>,
    defer_compaction: bool,
    retain_rejection_module_names: bool,
    retain_module: bool,
    observer: &mut W,
) -> Result<Attempt, TsrxParseError> {
    let projected = project_for_parser(source, &overlay).map_err(TsrxParseError::from)?;
    let projection_view = projected.view();
    observer.record_projection(
        projection_view.source.len(),
        std::mem::size_of_val(projection_view.segments),
    );
    if let Some(result) = projected_validation_failure(
        source,
        options.filename,
        projection_view,
        overlay.view(),
        retain_rejection_module_names,
    )? {
        return Ok(Attempt::Finished(result));
    }
    let projected_components = ProjectedComponents::new(overlay.components(), &projected)?;

    let dynamic_contract = projected.dynamic_contract().map(|(prefix, count, original_offsets)| {
        DynamicTagContract { prefix, count, original_offsets }
    });

    let request = ProjectedParseRequest {
        filename: options.filename,
        source: projection_view.source,
        source_type: options.source_type,
        include_ts_fields: options.include_ts_fields,
        ranges: options.ranges,
        preserve_parens: options.preserve_parens,
        show_semantic_errors: options.show_semantic_errors,
        recovery: if options.recovery == TsrxParseRecovery::Editor {
            ProjectedParseRecovery::Editor
        } else {
            ProjectedParseRecovery::None
        },
        rejection_metadata: rejection_metadata(retain_rejection_module_names),
        dynamic_tags: dynamic_contract,
        synthetic_callee_spans: projected.synthetic_callee_spans(),
        components: (!overlay.components().is_empty()).then(|| projected_components.contract()),
    };
    let parsed = if retain_module {
        parse_to_projected_tape(request)
    } else {
        parse_to_projected_tape_program_only(request)
    }
    .map_err(TsrxParseError::from)?;
    if let Some(tape) = parsed.program.as_ref() {
        observer.record_tape(tape);
    }
    let ProjectedParseResult {
        parse_count,
        program,
        module,
        mut rejection_module_names,
        comments: projected_comments,
        errors: projected_errors,
        suppressed_diagnostics: parser_suppressed_diagnostics,
        invalid_dynamic_tags,
        components: component_report,
        syntax_failed,
        panicked: _,
    } = parsed;
    require_one_oxc_parse(parse_count)?;
    // A tree that OXC repaired can have dropped a word, which says nothing about its reading.
    if let Some(report) = component_report.filter(|_| !syntax_failed)
        && let Some(readings) = reading.words
    {
        match settle_readings(
            overlay.components_mut(),
            &report,
            readings,
            projection_view.segments,
        )? {
            Verdict::Misread(more) => return Ok(Attempt::Misread(more)),
            Verdict::Contradicted if reading.after_rejection => {
                return Ok(Attempt::Misread(ComponentReadings::default()));
            }
            Verdict::Contradicted | Verdict::Confirmed => {}
        }
    }
    let overlay_view = overlay.view();
    let component_text = ComponentText::new(overlay_view.components, &projected);
    let stopped_at =
        first_error_offset(&projected_errors, projection_view.segments, component_text);
    rejection_module_names.try_map_spans(|span| {
        projection::map_affine_span(projection_view.segments, span).ok_or_else(|| {
            TsrxParseError::Adapter(
                "private rejection module name is outside authored projection".to_string(),
            )
        })
    })?;
    let (prefix, comments) = projection::reconstruct_comments(
        source,
        projection_view.source,
        projection_view.segments,
        projected_comments,
        overlay_view,
        projected.parser_marker_prefix(),
        !syntax_failed,
    )?;
    let (mut errors, projection_suppressed_diagnostics) = reconstruct_diagnostics(
        projected_errors,
        projection_view.segments,
        component_text,
        options.recovery == TsrxParseRecovery::Editor || !overlay_view.components.is_empty(),
    )?;
    push_invalid_dynamic_tag_diagnostics(
        source,
        &mut errors,
        &invalid_dynamic_tags,
        projection_view.segments,
        overlay_view,
    )?;
    let suppressed_diagnostics = parser_suppressed_diagnostics
        .checked_add(projection_suppressed_diagnostics)
        .ok_or(TsrxParseError::Unsupported("suppressed diagnostic count exceeds 4 GiB"))?;
    render_diagnostic_codeframes(options.filename, source, &mut errors)
        .map_err(TsrxParseError::from)?;
    if syntax_failed && program.is_none() {
        let components = overlay_view.components;
        merge_failure(&mut errors, components, stopped_at, options.filename, source)?;
        let result = TsrxParseResult::failed_with_rejection_module_names(
            comments,
            errors,
            suppressed_diagnostics,
            rejection_module_names,
        )?;
        let doubtful =
            reading.words.and_then(|readings| doubtful_word(components, readings, stopped_at));
        return Ok(Attempt::Rejected(result, stopped_at, doubtful));
    }
    let prefix = prefix.ok_or(TsrxParseError::Unsupported("missing marker namespace"))?;
    let tape = program.ok_or(TsrxParseError::Unsupported("missing projected Program"))?;
    let projected_module = if retain_module {
        Some(module.ok_or(TsrxParseError::Unsupported("missing projected module record"))?)
    } else {
        None
    };
    ProjectedCompletion {
        source,
        filename: options.filename,
        overlay: overlay_view,
        projection: projection_view,
        component_text,
        anchors: projected.anchors(),
        prefix,
        tape,
        projected_module,
        comments,
        errors,
        suppressed_diagnostics,
        recovered: syntax_failed,
        defer_compaction,
        rejection_module_names,
    }
    .finish()
    .map(Attempt::Finished)
}

fn projected_validation_failure(
    source: &str,
    filename: &str,
    projection_view: ProjectionView<'_>,
    overlay_view: OverlayView<'_>,
    retain_rejection_module_names: bool,
) -> Result<Option<TsrxParseResult>, TsrxParseError> {
    match projection::validate_projection(source, projection_view, overlay_view) {
        Ok(()) => Ok(None),
        Err(TsrxParseError::AuthoredGrammar(message)) => {
            let metadata = parse_failed_tsrx_metadata(
                source,
                rejection_metadata(retain_rejection_module_names),
            )
            .map_err(TsrxParseError::from)?;
            require_one_oxc_parse(metadata.parse_count)?;
            grammar_result_with_rejection_module_names(
                source,
                filename,
                metadata.comments,
                &message,
                None,
                metadata.rejection_module_names,
            )
            .map(Some)
        }
        Err(error) => Err(error),
    }
}

struct ProjectedCompletion<'source, 'filename, 'overlay, 'projection> {
    source: &'source str,
    filename: &'filename str,
    overlay: OverlayView<'overlay>,
    projection: ProjectionView<'projection>,
    component_text: ComponentText<'projection>,
    anchors: &'projection [SyntheticAnchor],
    prefix: &'projection str,
    tape: FlatTape,
    projected_module: Option<ModuleTable>,
    comments: CommentTable,
    errors: DiagnosticTable,
    suppressed_diagnostics: u32,
    recovered: bool,
    defer_compaction: bool,
    rejection_module_names: RejectionModuleNames,
}

impl ProjectedCompletion<'_, '_, '_, '_> {
    fn finish(mut self) -> Result<TsrxParseResult, TsrxParseError> {
        let module = self
            .projected_module
            .take()
            .map(|projected| {
                reconstruct_module(
                    projected,
                    self.projection.segments,
                    self.overlay,
                    self.component_text,
                )
            })
            .transpose()?
            .map(|(module, _suppressed_module_records)| module);
        let authored_starts = match reconstruct_projected(
            &mut self.tape,
            self.source,
            self.overlay,
            self.projection.segments,
            self.prefix,
        ) {
            Ok(authored_starts) => authored_starts,
            Err(error) => {
                return authored_grammar_result(
                    self.source,
                    self.filename,
                    self.comments,
                    error,
                    self.rejection_module_names,
                );
            }
        };
        let finalization_index = match lexical::validate_authored_contexts(&mut self.tape) {
            Ok(index) => index,
            Err(error) => {
                return authored_grammar_result(
                    self.source,
                    self.filename,
                    self.comments,
                    error,
                    self.rejection_module_names,
                );
            }
        };
        finalize_reachable_spans(
            &mut self.tape,
            self.projection.segments,
            self.anchors,
            &authored_starts,
            &finalization_index,
        )?;
        restore_jsx_text_gts(
            &mut self.tape,
            self.source,
            self.overlay.jsx_text_gts,
            &finalization_index,
            self.recovered,
        )?;
        let parameters = reconstruct_components(
            &mut self.tape,
            self.source,
            self.overlay.components,
            &finalization_index,
        )?;
        self.report_recovered_grammar()?;
        let components = errors_in_tree(self.overlay.components, &parameters);
        if !components.is_empty() {
            self.recovered = true;
            if merge_errors(&mut self.errors, &components, self.filename, self.source)? {
                return TsrxParseResult::failed_with_rejection_module_names(
                    self.comments,
                    self.errors,
                    self.suppressed_diagnostics,
                    self.rejection_module_names,
                );
            }
        }
        if !self.defer_compaction {
            self.tape.compact_reachable()?;
        }
        let build_result =
            if self.recovered { TsrxParseResult::recovered } else { TsrxParseResult::complete };
        Ok(build_result(
            self.tape,
            module,
            self.comments,
            self.errors,
            self.suppressed_diagnostics,
            self.defer_compaction,
            self.rejection_module_names,
        ))
    }

    /// Records the authored grammar errors that leave a whole tree.
    fn report_recovered_grammar(&mut self) -> Result<(), TsrxParseError> {
        // A comment swallowed a closing tag, and the projection closed the element at the `}`
        // that ends it. `@tsrx/core` reports each such element and keeps the tree.
        if !self.overlay.implicit_closes.is_empty() {
            self.recovered = true;
            push_unclosed_tag_diagnostics(
                &mut self.errors,
                self.overlay.implicit_closes,
                self.filename,
                self.source,
            )?;
        }
        // A later output node is authored grammar the reconstruction recovered from, so the
        // result keeps its Program but is never reported as a complete parse.
        let multiple_outputs = collect_multiple_output_diagnostics(&self.tape)?;
        if !multiple_outputs.is_empty() {
            self.recovered = true;
            push_multiple_output_diagnostics(
                &mut self.errors,
                &multiple_outputs,
                self.filename,
                self.source,
            )?;
        }
        Ok(())
    }
}

pub(super) fn require_one_oxc_parse(parse_count: u32) -> Result<(), TsrxParseError> {
    if parse_count == 1 {
        Ok(())
    } else {
        Err(TsrxParseError::Adapter(format!(
            "TSRX route performed {parse_count} public OXC parses instead of exactly one"
        )))
    }
}

pub(super) const fn rejection_metadata(retain_module_names: bool) -> RejectionMetadata {
    if retain_module_names { RejectionMetadata::ModuleNames } else { RejectionMetadata::None }
}
