//! Reading a source again where a parse contradicts how the scan took a `component` or `renders`.
//!
//! Both are also plain names, and the tokens around a `renders` don't always say which one it is.
//! The scan writes its best reading into the projection, and whoever parses that says what the
//! parser made of it. A source without either word is read once.

use crate::{
    component_syntax::{ComponentSyntax, RendersOperator, RendersReading},
    diagnostics::ProjectionError,
    parser_projection::MappedProjection as ParserProjection,
    projection_view::{ProjectionSegment, map_endpoint, project_authored_start},
};

/// Where a scan reads a word the other way than it would by itself, in ascending order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComponentReadings {
    /// Offsets of `component` words that are names.
    pub component_names: Vec<u32>,
    /// Offsets of `renders` words whose likely reading is the wrong one.
    pub flipped_renders: Vec<u32>,
}

/// How many times one source is read again after its parse stopped at a `renders`. Each time
/// settles one word, so only a file with more misleading words than this keeps an earlier error.
const REREAD_LIMIT: usize = 32;

/// What one scan and parse of a source came to.
#[derive(Debug)]
pub enum ComponentAttempt<T> {
    Finished(T),
    /// The parser read these words another way than the scan did.
    Misread(ComponentReadings),
    /// The parser takes a word one way where it can be read the other way only.
    Contradicted,
    /// The parse stopped at the authored offset `at`. It can be because of how the scan read the
    /// `renders` at `word`.
    Rejected {
        result: T,
        at: u32,
        word: Option<u32>,
    },
}

impl ComponentReadings {
    /// Calls `attempt` until the scan and the parser agree, or until no other reading of a word
    /// gets the parser further. Returns `None` for a `renders` with two contradicting readings.
    ///
    /// `attempt` also learns whether the parse stopped with an earlier reading.
    ///
    /// # Errors
    ///
    /// Returns the first error of `attempt`.
    pub fn settle<T, E>(
        mut attempt: impl FnMut(&Self, bool) -> Result<ComponentAttempt<T>, E>,
    ) -> Result<Option<T>, E> {
        let mut readings = Self::default();
        let mut rejected: Option<(T, u32)> = None;
        let mut rereads = 0;
        loop {
            match (attempt(&readings, rejected.is_some())?, rejected.take()) {
                (ComponentAttempt::Finished(result), _) => return Ok(Some(result)),
                (ComponentAttempt::Contradicted, earlier) => {
                    return Ok(earlier.map(|(earlier, _)| earlier));
                }
                (ComponentAttempt::Misread(more), earlier) => {
                    readings.add(more);
                    rejected = earlier;
                }
                (ComponentAttempt::Rejected { result, at, word }, earlier) => {
                    // A reading is better when the parse gets further with it.
                    let (best, stopped) = match earlier {
                        Some((earlier, stopped)) if at <= stopped => (earlier, stopped),
                        _ => (result, at),
                    };
                    rereads += 1;
                    let Some(word) = word.filter(|_| at >= stopped && rereads <= REREAD_LIMIT)
                    else {
                        return Ok(Some(best));
                    };
                    readings.add(Self { flipped_renders: vec![word], ..Self::default() });
                    rejected = Some((best, stopped));
                }
            }
        }
    }

    fn add(&mut self, more: Self) {
        for (words, more) in [
            (&mut self.component_names, more.component_names),
            (&mut self.flipped_renders, more.flipped_renders),
        ] {
            words.extend(more);
            words.sort_unstable();
            words.dedup();
        }
    }

    /// The `renders` whose reading can be why a parse stopped at the authored offset `at`.
    #[must_use]
    pub fn doubtful_word(&self, components: &ComponentSyntax, at: u32) -> Option<u32> {
        components
            .renders
            .iter()
            .rfind(|renders| {
                renders.word <= at
                    && at < renders.doubtful_end
                    && renders.reading != RendersReading::Clause
                    && self.flipped_renders.binary_search(&renders.word).is_err()
            })
            .map(|renders| renders.word)
    }
}

/// The projected offsets of the words a scan read as `component` or `renders` syntax.
#[derive(Debug)]
pub struct ProjectedComponents {
    /// The name of each function that stands for a component.
    pub names: Vec<u32>,
    /// Each `keyof` that stands for a `renders` operator.
    pub operators: Vec<u32>,
    /// Each `renders` that is a name, but not a type's.
    pub words: Vec<u32>,
}

impl ProjectedComponents {
    /// Finds the words of `components` in the projection of the same scan.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectionError::StructuralMismatch`] for a word that the projection doesn't have.
    pub fn new(
        components: &ComponentSyntax,
        projection: &ParserProjection,
    ) -> Result<Self, ProjectionError> {
        let segments = projection.view().segments;
        let project = |offset| {
            project_authored_start(segments, offset).ok_or(ProjectionError::StructuralMismatch)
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
}

/// Whether the scan read this `renders` as a name that can't be a type's name.
const fn is_checked_name(renders: &RendersOperator) -> bool {
    matches!(renders.reading, RendersReading::Name)
}

/// What a parser read at each offset of [`ProjectedComponents`].
#[derive(Debug, Clone, Copy)]
pub struct ParsedComponents<'a> {
    /// Whether each name is a component's.
    pub declared: &'a [bool],
    /// For each operator that is one, whether its operand is valid, and its projected end.
    pub operands: &'a [Option<(bool, u32)>],
    /// Whether each word is a type's name after all.
    pub type_names: &'a [bool],
}

/// What a parse says about the scan's readings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadingVerdict {
    Confirmed,
    /// Readings to take the other way.
    Misread(ComponentReadings),
    /// The parser takes a word one way where it can be read the other way only.
    Contradicted,
}

/// Compares the scan's readings with the parser's, and keeps the parser's word on each `renders`
/// operand.
///
/// # Errors
///
/// Returns [`ProjectionError::StructuralMismatch`] for an operand that ends in generated text.
pub fn compare_readings(
    components: &mut ComponentSyntax,
    parsed: ParsedComponents<'_>,
    readings: &ComponentReadings,
    segments: &[ProjectionSegment],
) -> Result<ReadingVerdict, ProjectionError> {
    let mut misread = ComponentReadings::default();
    let mut contradicted = false;
    for (declaration, declared) in components.declarations.iter().zip(parsed.declared) {
        if !declared {
            misread.component_names.push(declaration.keyword);
        }
    }
    let mut operands = parsed.operands.iter();
    let mut type_names = parsed.type_names.iter();
    for renders in &mut components.renders {
        let wrong = if renders.reading.is_operator() {
            match operands.next().copied().flatten() {
                Some((valid, end)) => {
                    renders.valid = valid;
                    renders.operand.end = map_endpoint(segments, end, false)
                        .ok_or(ProjectionError::StructuralMismatch)?;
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
        ReadingVerdict::Misread(misread)
    } else if contradicted {
        ReadingVerdict::Contradicted
    } else {
        ReadingVerdict::Confirmed
    })
}
