//! Lossless, allocation-light TSRX recognition and legal-TSX projection.

mod component_readings;
mod component_syntax;
mod diagnostics;
mod model;
mod parser_projection;
mod parser_recovery;
mod parser_scanner;
mod projection;
mod projection_view;
mod scanner;
mod script_end_tags;
mod trivia;

pub use component_readings::{
    ComponentAttempt, ComponentReadings, ParsedComponents, ProjectedComponents, ReadingVerdict,
    compare_readings,
};
pub use component_syntax::{
    ComponentDeclaration, ComponentEdit, ComponentEditKind, ComponentError, ComponentErrorKind,
    ComponentParameter, ComponentParameterKind, ComponentSyntax, OPTIONAL_PATTERN_MESSAGE,
    ParameterBinding, ParameterLayout, RendersOperator, RendersReading, RendersSign, authored_name,
    same_component_syntax,
};
pub use diagnostics::ProjectionError;
pub use model::{
    ByteSpan, ClauseRole, ControlContext, ControlKind, EmbeddedKind, ForHeader, ImplicitClose,
    NONE_INDEX, Overlay, OverlayClause, OverlayDynamicTag, OverlayEmbedded, OverlayNode,
    OverlayStyleBlock, OverlayToken, OverlayView, PARSER_EXPRESSION_CODE_BLOCK_PREFIX,
    PARSER_JSX_TEXT_GT_STAND_IN, ParserCodeBlock, ParserCodeBlockKind, ParserDynamicKind,
    ParserDynamicToken, ParserShorthandAttribute, SHORTHAND_RESERVED_NAME_STAND_IN, ScriptBlock,
    StructuralKind, StructuralToken, shorthand_name_is_reserved, unclosed_tag_message,
};
pub use parser_projection::{
    MappedProjection as ParserProjection, SyntheticAnchor, project_for_parser,
};
pub use parser_recovery::{PARSER_RECOVERY_DIAGNOSTIC, ParserRecovery, recover_for_parser};
pub use parser_scanner::{OpaqueSurrogateContext, ParserScanFailure};
pub use projection::{
    ComponentSites, FormatProjection, FormatProjectionOptions, FunctionSite, MappedProjection,
    OperatorSite, ParameterSite, TypeProjection, lift_components, lift_formatted, project,
    project_for_format, project_for_format_with_options, project_for_lint, project_for_types,
    readable_types,
};
pub use projection_view::{
    ProjectionSegment, ProjectionView, map_endpoint, project_authored_start,
};
pub use script_end_tags::{
    SCRIPT_END_TAG_IN_BODY_CODE, ScriptEndTagInBody, script_end_tags_in_body,
};

use scanner::Scanner;

/// Full result of the WTF-8 lexical proof, including any earlier authored grammar failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wtf8SurrogateClassification {
    pub contexts: Vec<Option<OpaqueSurrogateContext>>,
    pub earlier_error: Option<ProjectionError>,
}

/// Classifies pre-recorded three-byte WTF-8 lone-surrogate positions without passing them to OXC.
#[must_use]
pub fn classify_wtf8_surrogates(
    source: &[u8],
    byte_offsets: &[u32],
) -> Vec<Option<OpaqueSurrogateContext>> {
    parser_scanner::Scanner::new_for_surrogate_classification(source, byte_offsets)
        .classify_surrogates()
}

/// Classifies WTF-8 surrogate probes while retaining an earlier structural scanner failure.
#[must_use]
pub fn classify_wtf8_surrogates_detailed(
    source: &[u8],
    byte_offsets: &[u32],
) -> Wtf8SurrogateClassification {
    let (contexts, earlier_error) =
        parser_scanner::Scanner::new_for_surrogate_classification(source, byte_offsets)
            .classify_surrogates_detailed();
    Wtf8SurrogateClassification { contexts, earlier_error }
}

/// Performs one byte-oriented structural scan and returns a compact overlay over `source`.
///
/// # Errors
///
/// Returns an error for malformed or unsupported TSRX, unterminated lexical constructs, and
/// sources beyond OXC's 32-bit span limit.
pub fn scan(source: &str) -> Result<Overlay, ProjectionError> {
    Scanner::new(source).finish()
}

/// Performs the parser/tooling scan, including nested dynamic names, JSX code blocks,
/// shorthand attributes, and raw script regions.
///
/// # Errors
///
/// Returns the same malformed, unsupported, unterminated, and size failures as [`scan`].
pub fn scan_for_parser(source: &str) -> Result<Overlay, ProjectionError> {
    parser_scanner::Scanner::new_for_parser(source).finish()
}

/// [`scan_for_parser`], reading each `component` and `renders` as `readings` says, or both as plain
/// names when there are none.
///
/// # Errors
///
/// Returns the failures of [`scan_for_parser`] with what the scan had recorded until then.
pub fn scan_for_parser_with_readings(
    source: &str,
    readings: Option<&ComponentReadings>,
) -> Result<Overlay, ParserScanFailure> {
    parser_scanner::Scanner::new_with_component_readings(source, readings).finish_or_components()
}
