//! What happens to one file between being loaded and being reported: projection, the syntax lane,
//! the optional type lane, and the timings each of them records.

use std::{
    ffi::OsString,
    path::{Component, Path, PathBuf},
    time::Instant,
};

use oxc_adapter::{
    DynamicTagContract, EngineDiagnostic, EngineSpan, LintError as EngineLintError, LintRequest,
    LintResult, OXC_REVISION, SourceKind, TypeBatchFile, TypeBatchOverlay,
};
use tsrx_syntax::{
    MappedProjection, SCRIPT_END_TAG_IN_BODY_CODE, TypeProjection, project_for_lint,
    project_for_types, scan_for_parser, script_end_tags_in_body,
};

use crate::{
    component_comments::ComponentComments,
    error::{LintError, UnparsedFile},
    fixes::{AppliedFixes, apply_safe_fixes},
    imports::{ImportedProjection, Importer, imported_projections},
    report::{
        FileCounts, FixOutput, Metadata, Output, TimingOutput, map_diagnostics,
        parse_failure_output, projection_failure_output,
    },
    session::LintSession,
    translate::{TranslatedDiagnostics, translate_diagnostics, translate_type_diagnostics},
};

pub(crate) struct PreparedSource {
    pub(crate) projection: Option<MappedProjection>,
    pub(crate) type_projection: Option<TypeProjection>,
    pub(crate) source_kind: SourceKind,
    pub(crate) is_tsrx: bool,
    /// `@tsrx/core`'s recoverable reports that only the authored source can show, already in
    /// authored bytes: a `</script` a `<script>` body keeps as text.
    authored_diagnostics: Vec<EngineDiagnostic>,
    timings: TimingOutput,
}

pub(crate) struct PendingBatchFile {
    pub(crate) slot: usize,
    pub(crate) path: PathBuf,
    pub(crate) source: String,
    pub(crate) prepared: PreparedSource,
    pub(crate) syntax: LintResult,
}

impl PreparedSource {
    fn parse_source<'a>(&'a self, original: &'a str) -> &'a str {
        self.projection.as_ref().map_or(original, MappedProjection::source)
    }

    fn projection_bytes(&self) -> usize {
        self.projection.as_ref().map_or(0, |projection| projection.source().len())
    }
}

/// Lint one loaded file, reporting an unprojectable TSRX source as that file's own diagnostic.
///
/// This is the filesystem CLI boundary. A syntax error in the user's source is their defect, not
/// the linter's, so it is answered with a positioned error diagnostic and the caller's exit code
/// falls out of the usual error count.
pub(crate) fn lint_loaded_file(
    session: &LintSession,
    path: &Path,
    source: &str,
    allow_writes: bool,
) -> Result<Output, LintError> {
    match lint_loaded_source(session, path, source, allow_writes) {
        Err(LintError::Projection(error)) => Ok(projection_failure_output(session, path, &error)),
        Err(LintError::Unparsed(unparsed)) => Ok(parse_failure_output(session, &unparsed)),
        result => result,
    }
}

pub(crate) fn lint_loaded_source(
    session: &LintSession,
    path: &Path,
    source: &str,
    allow_writes: bool,
) -> Result<Output, LintError> {
    let (prepared, syntax) = run_syntax_lint(session, path, source)?;
    let (diagnostics, type_aware_ns, type_aware_processes) =
        run_type_lint(session, path, source, &prepared)?;
    finish_lint(
        session,
        path,
        source,
        prepared,
        syntax,
        diagnostics,
        allow_writes,
        type_aware_ns,
        type_aware_processes,
    )
}

pub(crate) fn run_type_lint(
    session: &LintSession,
    path: &Path,
    source: &str,
    prepared: &PreparedSource,
) -> Result<(Vec<EngineDiagnostic>, u64, u32), LintError> {
    if !session.engine.type_aware_enabled() {
        return Ok((Vec::new(), 0, 0));
    }
    let virtual_path = type_lane_path(path, prepared.is_tsrx);
    let projected_source = prepared.type_projection.as_ref().map_or(source, TypeProjection::source);
    let imported = imported_projections(&[Importer {
        path,
        source: projected_source,
        kind: prepared.source_kind,
    }]);
    let batch = session.engine.lint_type_batch(
        &[TypeBatchFile { authored_path: path, virtual_path: &virtual_path, projected_source }],
        &type_overlays(&imported),
        session.fix,
    )?;
    let diagnostics = batch
        .diagnostics
        .into_iter()
        .filter(|diagnostic| {
            diagnostic.virtual_path.as_ref().is_none_or(|candidate| candidate == &virtual_path)
        })
        .map(|diagnostic| diagnostic.diagnostic)
        .collect();
    Ok((diagnostics, batch.elapsed_ns, batch.process_count))
}

/// The read-only overlays for the `.tsrx` modules a batch imports but does not lint.
pub(crate) fn type_overlays(imported: &[ImportedProjection]) -> Vec<TypeBatchOverlay<'_>> {
    imported
        .iter()
        .map(|file| TypeBatchOverlay {
            virtual_path: &file.virtual_path,
            projected_source: file.projection.source(),
        })
        .collect()
}

pub(crate) fn run_syntax_lint(
    session: &LintSession,
    path: &Path,
    source: &str,
) -> Result<(PreparedSource, LintResult), LintError> {
    let prepared = prepare_source(path, source, session.engine.type_aware_enabled())?;
    let parse_source = prepared.parse_source(source);
    let request = LintRequest {
        path,
        original_source: source,
        parse_source,
        source_kind: prepared.source_kind,
        rules: &[],
        collect_fixes: session.fix,
        dynamic_tags: prepared.projection.as_ref().and_then(|projection| {
            projection.dynamic_contract().map(|(prefix, count, original_offsets)| {
                DynamicTagContract { prefix, count, original_offsets }
            })
        }),
    };
    let syntax = session.engine.lint(&request);
    let syntax = match syntax {
        Ok(syntax) => syntax,
        // The projection is still in hand here, which is the only place the parser's spans can
        // be mapped back to what the user wrote. A span the projection cannot map is dropped
        // rather than invented; the file is still named, and the batch still continues.
        Err(EngineLintError::Parse { detail, diagnostics }) => {
            return Err(unparsed(path, "OXC parse failed", detail, diagnostics, &prepared));
        }
        Err(EngineLintError::Semantic { detail, diagnostics }) => {
            let headline = "OXC semantic analysis failed";
            return Err(unparsed(path, headline, detail, diagnostics, &prepared));
        }
        Err(error) => return Err(error.into()),
    };
    Ok((prepared, syntax))
}

fn unparsed(
    path: &Path,
    headline: &str,
    detail: String,
    diagnostics: Vec<EngineDiagnostic>,
    prepared: &PreparedSource,
) -> LintError {
    let translated = translate_diagnostics(diagnostics, prepared.projection.as_ref());
    LintError::Unparsed(Box::new(UnparsedFile {
        path: path.to_path_buf(),
        headline: headline.to_string(),
        detail,
        diagnostics: translated.diagnostics,
    }))
}

/// The reports of both lanes, on the authored source.
pub(crate) fn translate_lanes(
    session: &LintSession,
    path: &Path,
    source: &str,
    prepared: &PreparedSource,
    mut syntax: LintResult,
    types: Vec<EngineDiagnostic>,
) -> TranslatedDiagnostics {
    let mut translated = translate_diagnostics(
        std::mem::take(&mut syntax.diagnostics),
        prepared.projection.as_ref(),
    );
    let mut types = translate_type_diagnostics(types, prepared.type_projection.as_ref());
    if let Some(comments) = ComponentComments::new(session, path, source, prepared) {
        comments.retain_syntax(&mut translated.diagnostics);
        comments.retain_types(&mut types.diagnostics);
    } else {
        types.diagnostics.retain(|diagnostic| !turned_off(prepared, &syntax, diagnostic));
    }
    translated.diagnostics.append(&mut types.diagnostics);
    translated.suppressed = translated.suppressed.saturating_add(types.suppressed);
    translated.rejected_fixes = translated.rejected_fixes.saturating_add(types.rejected_fixes);
    translated
}

/// Whether a comment turns a translated report of the type lane off.
///
/// The syntax lane read the comments in its own projection. The type lane's writes more code, such
/// as the `return` that ends a `@{` body, so the report's authored range is looked up in the former.
fn turned_off(
    prepared: &PreparedSource,
    syntax: &LintResult,
    diagnostic: &EngineDiagnostic,
) -> bool {
    // Its own range is a rule's last label.
    let (Some(rule), Some(label)) = (&diagnostic.rule, diagnostic.labels.last()) else {
        return false;
    };
    let authored = label.offset..label.offset.saturating_add(label.length);
    prepared
        .projection
        .as_ref()
        .map_or_else(|| Some(authored.clone()), |projection| projection.project_range(&authored))
        .is_some_and(|range| syntax.disables(rule, range))
}

#[expect(
    clippy::too_many_arguments,
    reason = "the run's inputs and timings are threaded in explicitly; a parameter struct would relocate these fields, not remove them"
)]
pub(crate) fn finish_lint(
    session: &LintSession,
    path: &Path,
    source: &str,
    mut prepared: PreparedSource,
    syntax: LintResult,
    type_diagnostics: Vec<EngineDiagnostic>,
    allow_writes: bool,
    type_aware_ns: u64,
    type_aware_processes: u32,
) -> Result<Output, LintError> {
    prepared.timings.parse_ns = syntax.timings.parse_ns;
    prepared.timings.semantic_ns = syntax.timings.semantic_ns;
    prepared.timings.lint_ns = syntax.timings.lint_ns;
    prepared.timings.type_aware_ns = type_aware_ns;
    let authored_diagnostics = std::mem::take(&mut prepared.authored_diagnostics);
    let parse_count = syntax.parse_count;
    let mut translated =
        translate_lanes(session, path, source, &prepared, syntax, type_diagnostics);
    translated.diagnostics.splice(0..0, authored_diagnostics);
    let fixes = if session.fix && allow_writes {
        apply_safe_fixes(
            session,
            path,
            source,
            &prepared,
            &translated.diagnostics,
            translated.rejected_fixes,
        )?
    } else {
        AppliedFixes { rejected: translated.rejected_fixes, ..AppliedFixes::default() }
    };
    let diagnostics = map_diagnostics(path, translated.diagnostics, &fixes.rules);

    let projection_bytes = prepared.projection_bytes();
    Ok(Output {
        diagnostics,
        number_of_files: 1,
        number_of_rules: session.engine.number_of_rules(),
        // One file is read, projected, linted, and finished on a single thread, so this half of
        // the report is always 1. The batch-wide figure is the count of the DISTINCT threads that
        // reached here, folded by `aggregate_outputs`; recording the thread rather than writing a
        // number is what keeps that figure measured instead of assumed.
        threads_count: 1,
        lint_thread: std::thread::current().id(),
        metadata: Metadata {
            native: true,
            engine: "oxc_linter",
            oxc_revision: OXC_REVISION,
            mode: if prepared.is_tsrx { "mapped_projection" } else { "direct" },
            config_loads: 0,
            config_path: None,
            parse_count,
            reparse_count: fixes.reparse_count,
            files: FileCounts {
                tsrx: u32::from(prepared.is_tsrx),
                standard: u32::from(!prepared.is_tsrx),
            },
            timings: prepared.timings,
            projection_bytes,
            diagnostics_suppressed: translated.suppressed,
            fixes: FixOutput { applied: fixes.applied, rejected: fixes.rejected },
            type_aware: session.engine.type_aware_enabled(),
            type_check: session.engine.type_check_enabled(),
            type_aware_files: u32::from(session.engine.type_aware_enabled()),
            type_aware_processes,
        },
    })
}

fn prepare_source(
    path: &Path,
    source: &str,
    type_aware: bool,
) -> Result<PreparedSource, LintError> {
    let is_tsrx = path.extension().is_some_and(|extension| extension == "tsrx");
    let mut timings = TimingOutput::default();
    if !is_tsrx {
        return Ok(PreparedSource {
            projection: None,
            type_projection: None,
            source_kind: SourceKind::from_path(path)?,
            is_tsrx,
            authored_diagnostics: Vec::new(),
            timings,
        });
    }
    let started = Instant::now();
    let overlay = tsrx_components::settle_components(source, scan_for_parser(source)?)?;
    timings.scan_ns = elapsed_ns(started);
    let started = Instant::now();
    let projection = project_for_lint(source, &overlay)?;
    let type_projection = type_aware.then(|| project_for_types(source, &overlay)).transpose()?;
    timings.projection_ns = elapsed_ns(started);
    let authored_diagnostics = script_end_tags_in_body(source, overlay.view())
        .into_iter()
        .map(|report| EngineDiagnostic {
            rule: Some(SCRIPT_END_TAG_IN_BODY_CODE.to_string()),
            plugin: None,
            code: SCRIPT_END_TAG_IN_BODY_CODE.to_string(),
            severity: "error".to_string(),
            message: report.message(source),
            labels: vec![EngineSpan {
                offset: report.span.start,
                length: report.span.end - report.span.start,
                message: None,
            }],
            fixes: Vec::new(),
        })
        .collect();
    Ok(PreparedSource {
        projection: Some(projection),
        type_projection,
        source_kind: SourceKind::TypeScriptReact,
        is_tsrx,
        authored_diagnostics,
        timings,
    })
}

/// The path the type lane sends tsgolint for one file: `View.tsrx.tsx` for a projection, the file
/// itself otherwise. `.` and `..` are resolved here, because tsgolint panics on a config path it
/// derives from an unnormalized one (`./src/View.tsrx` from the command line), and the diagnostics
/// it answers with carry the normalized form this is matched against.
pub(crate) fn type_lane_path(path: &Path, is_tsrx: bool) -> PathBuf {
    let normalized = normalize_path(path);
    if !is_tsrx {
        return normalized;
    }
    let mut virtual_path = OsString::from(normalized.as_os_str());
    virtual_path.push(".tsx");
    PathBuf::from(virtual_path)
}

/// `path` with `.` dropped and each `..` folded into the directory before it, lexically. A `..`
/// that leads a relative path is kept, and one above the root is dropped, as the OS does.
pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match normalized.components().next_back() {
                Some(Component::Normal(_)) => {
                    normalized.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => normalized.push(".."),
            },
            other => normalized.push(other),
        }
    }
    normalized
}

fn elapsed_ns(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX)
}
