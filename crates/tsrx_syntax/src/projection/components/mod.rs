//! What each projection writes for `component` declarations and `renders` types.
//!
//! A projection lists the authored spans it writes another way as [`Rewrite`]s, and the builder
//! applies each one where it copies the source.

mod format;
mod function;

use crate::{
    diagnostics::ProjectionError,
    model::{ByteSpan, Overlay},
};

pub(super) use format::{
    ComponentStandIns, HeaderStandIn, OperandStandIn, OperatorStandIn, ParameterStandIn,
    RenameStandIn, format_rewrites,
};

pub(super) use function::{COMPONENT, NAMED, REST, function_rewrites, render_type};

/// One authored span, and what is written in its place. An empty span inserts before its offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Rewrite {
    pub(super) span: ByteSpan,
    pub(super) pieces: Vec<Piece>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Piece {
    Text(String),
    /// A name that the projection adds to the module, after its prefix.
    Helper(&'static str),
    /// An authored span as it is.
    Copy(ByteSpan),
    /// An authored span as it is, which no fix can change.
    Keep(ByteSpan),
    /// An authored type from anywhere in the source, with what is written for the render types in
    /// it.
    Type(ByteSpan),
}

impl Piece {
    fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }
}

/// Refuses a source whose component syntax no parse has settled. A projection of it could be valid
/// TSX that means something else.
pub(super) fn require_settled(overlay: &Overlay) -> Result<(), ProjectionError> {
    let components = overlay.components();
    if components.settled || components.is_empty() {
        return Ok(());
    }
    let keyword = components.declarations.first().map(|first| first.keyword);
    let word = components.renders.first().map(|first| first.word);
    let (offset, construct) = match (keyword, word) {
        (Some(keyword), word) if word.is_none_or(|word| keyword < word) => {
            (keyword, "`component` declaration")
        }
        (_, word) => (word.unwrap_or_default(), "`renders` type"),
    };
    Err(ProjectionError::UnsupportedSyntax { offset, construct })
}
