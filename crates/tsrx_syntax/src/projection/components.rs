//! Refusing `component` declarations and `renders` types in the lint, type, and format projections.
//!
//! Only the parser's projection can write them as TSX. The others report the first one instead of
//! copying it, because TSX can read `a as B | renders* C` as a product and the formatter would then
//! print another program.

use crate::{
    component_syntax::{RendersOperator, RendersSign},
    diagnostics::ProjectionError,
    model::Overlay,
    parser_scanner::Scanner,
};

pub(super) fn refuse_component_syntax(
    source: &str,
    overlay: &Overlay,
) -> Result<(), ProjectionError> {
    let components = overlay.components();
    if components.is_empty() {
        return Ok(());
    }
    Scanner::new_for_parser(source)
        .first_component_syntax(components)
        .map_or(Ok(()), |(offset, construct)| Err(unsupported(offset, construct)))
}

const fn unsupported(offset: u32, construct: &'static str) -> ProjectionError {
    ProjectionError::UnsupportedSyntax { offset, construct }
}

/// What stands for each `renders` in a check of how OXC reads them.
#[derive(Clone, Copy)]
enum StandIn {
    /// `new x`, which a type can't start with, before the sign: a product or a condition has one.
    Expression,
    /// `keyof`, which an operand can follow only in a type.
    Type,
}

/// The first `renders` type that a projection copied because it may have been a name.
///
/// OXC rejects most of them, and `parsed` says whether it did. The author should then read this
/// rather than what OXC expected in place of the operand. It accepts others, since it reads
/// `{ a: renders (B) }` as a property and a call signature, and printing that would change the
/// program.
///
/// `accepts` says whether OXC parses a projection. It isn't asked about a source that has no such
/// word.
#[must_use]
pub fn copied_renders_type(
    source: &str,
    overlay: &Overlay,
    parsed: bool,
    accepts: impl Fn(&str) -> bool,
) -> Option<ProjectionError> {
    let words = &overlay.components().renders;
    let words = words.iter().filter(|word| word.reading.is_operator()).collect::<Vec<_>>();
    let reads = |words: &[&RendersOperator], stand_in| {
        let source = with_stand_ins(source, words, stand_in);
        crate::scan_for_parser(&source)
            .and_then(|overlay| super::project_for_lint(&source, &overlay))
            .is_ok_and(|projection| accepts(projection.source()))
    };
    let stand_in = if parsed { StandIn::Expression } else { StandIn::Type };
    if words.is_empty() || reads(&words, stand_in) == parsed {
        return None;
    }
    // The words before the first type can all be expressions, and none of them has to be a type.
    let counts = (1..words.len()).collect::<Vec<_>>();
    let before = counts.partition_point(|&count| {
        reads(if parsed { &words[..count] } else { &words[count..] }, stand_in)
    });
    words.get(before).map(|word| unsupported(word.word, "`renders` type"))
}

fn with_stand_ins(source: &str, words: &[&RendersOperator], stand_in: StandIn) -> String {
    let mut written = String::with_capacity(source.len());
    let mut copied = 0;
    for word in words {
        let start = word.word as usize;
        written.push_str(&source[copied..start]);
        let (text, sign) = match stand_in {
            StandIn::Expression => ("new x", RendersSign::One),
            StandIn::Type => ("keyof ", word.sign),
        };
        written.push_str(text);
        copied = start + sign.operator().len();
    }
    written.push_str(&source[copied..]);
    written
}
