//! Writing `component` declarations and `renders` types back where their stand-ins are.
//!
//! A parse of the formatted projection says where those are, so nothing here looks for words in the
//! text. This lift runs first, while the text is still the TSX that was parsed.

use crate::{
    component_syntax::ParameterLayout,
    diagnostics::ProjectionError,
    model::ByteSpan,
    projection::{
        components::{
            ComponentStandIns, HeaderStandIn, OperandStandIn, OperatorStandIn, ParameterStandIn,
            RenameStandIn,
        },
        format::FormatProjection,
    },
    trivia::next_token,
};

/// Where a formatted projection has the stand-ins for its components, in ascending order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComponentSites {
    pub functions: Vec<FunctionSite>,
    pub operators: Vec<OperatorSite>,
}

/// A function that stands for a component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionSite {
    /// The `function` keyword.
    pub start: u32,
    pub name: ByteSpan,
    pub parameters: Vec<ParameterSite>,
    /// The `{` of the body.
    pub body: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParameterSite {
    /// The identifier or pattern.
    pub binding: ByteSpan,
    /// The `:` of the type.
    pub annotation: u32,
}

/// A `unique` that stands for a `renders` operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperatorSite {
    /// The `:` before it, when it is a component's return type.
    pub colon: Option<u32>,
    pub start: u32,
    pub operand: ByteSpan,
}

/// Writes the components of a formatted projection back, before [`super::lift_formatted`] lifts
/// the rest.
///
/// `sites` has the stand-ins a parse of `formatted` found.
///
/// # Errors
///
/// Returns an error when `sites` aren't those the projection wrote.
pub fn lift_components(
    formatted: &str,
    original_source: &str,
    projection: &FormatProjection,
    sites: &ComponentSites,
) -> Result<String, ProjectionError> {
    let stand_ins = projection.components.as_deref().ok_or(ProjectionError::StructuralMismatch)?;
    let written = (stand_ins.headers.len(), stand_ins.operators.len());
    if written != (sites.functions.len(), sites.operators.len()) {
        return Err(ProjectionError::StructuralMismatch);
    }
    let mut lift = ComponentLift {
        formatted,
        source: original_source,
        marker: stand_ins.marker,
        line_end: line_end(formatted),
        prefix: &projection.prefix,
        edits: Vec::new(),
    };
    lift.write_sites(stand_ins, sites)?;
    let lifted = lift.apply()?;
    if lifted.contains(stand_ins.marker) {
        return Err(ProjectionError::MarkerResidual);
    }
    Ok(lifted)
}

fn line_end(text: &str) -> &'static str {
    match text.find(['\n', '\r']) {
        Some(at) if text[at..].starts_with("\r\n") => "\r\n",
        Some(at) if text[at..].starts_with('\r') => "\r",
        _ => "\n",
    }
}

const SPACES: [char; 2] = [' ', '\t'];
const LINE_ENDS: [char; 2] = ['\n', '\r'];

struct ComponentLift<'a> {
    formatted: &'a str,
    source: &'a str,
    marker: char,
    line_end: &'static str,
    /// What the scaffolds of this projection start with.
    prefix: &'a str,
    /// The formatted spans to replace.
    edits: Vec<(usize, usize, String)>,
}

impl<'a> ComponentLift<'a> {
    fn write_sites(
        &mut self,
        stand_ins: &ComponentStandIns,
        sites: &ComponentSites,
    ) -> Result<(), ProjectionError> {
        for (stand_in, site) in stand_ins.headers.iter().zip(&sites.functions) {
            self.header(stand_in, site)?;
        }
        for (stand_in, site) in stand_ins.operators.iter().zip(&sites.operators) {
            self.operator(stand_in, *site)?;
        }
        Ok(())
    }

    fn apply(mut self) -> Result<String, ProjectionError> {
        self.edits.sort_by_key(|(start, end, _)| (*start, *end));
        let mut lifted = String::with_capacity(self.formatted.len());
        let mut copied = 0;
        for (start, end, text) in &self.edits {
            let unchanged =
                self.formatted.get(copied..*start).ok_or(ProjectionError::StructuralMismatch)?;
            lifted.push_str(unchanged);
            lifted.push_str(text);
            copied = *end;
        }
        lifted.push_str(&self.formatted[copied..]);
        Ok(lifted)
    }

    fn replace(&mut self, start: usize, end: usize, text: impl Into<String>) {
        self.edits.push((start, end, text.into()));
    }

    fn text(&self, span: ByteSpan) -> Result<&'a str, ProjectionError> {
        self.formatted
            .get(span.start as usize..span.end as usize)
            .ok_or(ProjectionError::StructuralMismatch)
    }

    fn authored(&self, span: ByteSpan) -> Result<&'a str, ProjectionError> {
        self.source
            .get(span.start as usize..span.end as usize)
            .ok_or(ProjectionError::SourceChanged { offset: span.start })
    }

    fn before(&self, end: u32) -> Result<&'a str, ProjectionError> {
        self.text(ByteSpan::new(0, end))
    }

    /// Reads the word of a stand-in at `start`. Returns its end, and whether Oxfmt left the code
    /// around it as it was, in which case the tab after the word goes with it.
    fn word(&self, start: u32, word: &str) -> Result<(usize, bool), ProjectionError> {
        let start = start as usize;
        let after = self
            .formatted
            .get(start..)
            .and_then(|text| text.strip_prefix(word))
            .ok_or(ProjectionError::StructuralMismatch)?;
        let kept = after.starts_with('\t');
        Ok((start + word.len() + usize::from(kept), kept))
    }

    fn header(
        &mut self,
        stand_in: &HeaderStandIn,
        site: &FunctionSite,
    ) -> Result<(), ProjectionError> {
        let (keyword_end, _) = self.word(site.start, "function")?;
        self.replace(site.start as usize, keyword_end, "component");
        let name = self.text(site.name)?;
        let filler = name
            .strip_prefix(self.authored(stand_in.name)?)
            .filter(|filler| filler.chars().all(|letter| letter == self.marker))
            .ok_or(ProjectionError::StructuralMismatch)?;
        if filler.chars().count() != stand_in.filler as usize
            || stand_in.parameters.len() != site.parameters.len()
        {
            return Err(ProjectionError::StructuralMismatch);
        }
        let name_end = site.name.end as usize;
        self.replace(name_end - filler.len(), name_end, "");
        // The lift of the other scaffolds writes the `@`.
        if let Some(token) = stand_in.code_block {
            let body = site.body as usize;
            self.replace(body, body, format!("/*{}{token}*/", self.prefix));
        }
        for (stand_in, site) in stand_in.parameters.iter().zip(&site.parameters) {
            self.parameter(stand_in, *site)?;
        }
        Ok(())
    }

    fn parameter(
        &mut self,
        stand_in: &ParameterStandIn,
        site: ParameterSite,
    ) -> Result<(), ProjectionError> {
        if let Some(rename) = &stand_in.rename {
            self.rename(rename, site.binding.start)?;
        }
        if let Some(gap) = stand_in.optional_gap {
            let end = site.binding.end as usize;
            let start = self
                .text(site.binding)?
                .strip_suffix(self.marker)
                .map(|name| site.binding.start as usize + name.len())
                .ok_or(ProjectionError::StructuralMismatch)?;
            if gap > 0 && self.formatted[end..].starts_with('\t') {
                self.replace(start, end + 1, "");
                let question = end + 1 + gap as usize;
                self.replace(question, question, "?");
            } else {
                self.replace(start, end, "?");
            }
        }
        match stand_in.layout {
            ParameterLayout::Same => {}
            // Oxfmt drops the `|`, except in code it leaves as it is.
            ParameterLayout::LoneObjectType => {
                let colon = site.annotation as usize;
                if self.formatted.get(colon..).is_some_and(|text| text.starts_with(":|\t")) {
                    self.replace(colon + 1, colon + 3, "");
                }
            }
            ParameterLayout::NestedPattern => self.line_break(site.binding.end)?,
        }
        Ok(())
    }

    fn rename(&mut self, rename: &RenameStandIn, binding: u32) -> Result<(), ProjectionError> {
        let before = self.before(binding)?;
        // Oxfmt can move a comment from after the binding to before it.
        let comment = rename.comment.replace('\n', self.line_end);
        let start = before
            .rfind(&comment)
            .filter(|start| next_token(before, start + comment.len()) == before.len())
            .ok_or(ProjectionError::StructuralMismatch)?;
        let end = start + comment.len();
        if rename.is_ignored && before[end..].trim_start_matches(SPACES).is_empty() {
            self.replace(start, before.len(), self.authored(rename.authored)?);
            return Ok(());
        }
        if before[end..].starts_with('\t') {
            self.replace(start, end + 1, self.authored(rename.authored)?);
            return Ok(());
        }
        if !rename.formatted.contains('\n') {
            self.replace(start, end, rename.formatted.as_str());
            return Ok(());
        }
        // A `//` comment in the name's place ends its line, and what follows starts the next one.
        let line = &before[before[..start].rfind(LINE_ENDS).map_or(0, |end| end + 1)..];
        let indent = &line[..line.len() - line.trim_start_matches(SPACES).len()];
        let text = rename.formatted.replace('\n', &format!("{}{indent}", self.line_end));
        let gap = &before[end..];
        let end = if rename.formatted.ends_with('\n') {
            before.len() - gap.trim_start_matches(SPACES).len()
        } else {
            end
        };
        self.replace(start, end, text);
        Ok(())
    }

    /// Takes out the comment that broke a pattern, which is the last thing before its `}`.
    fn line_break(&mut self, pattern_end: u32) -> Result<(), ProjectionError> {
        let before = self.before(pattern_end.saturating_sub(1))?;
        let comment = before.trim_end();
        let code = comment
            .strip_suffix(self.marker)
            .and_then(|text| text.strip_suffix("//"))
            .ok_or(ProjectionError::StructuralMismatch)?;
        let line = code.trim_end_matches(SPACES);
        let after = &before[comment.len()..];
        let (start, end) = if code.ends_with('\t') && after.trim_matches(LINE_ENDS).is_empty() {
            // Code that Oxfmt left as it is, where the projection wrote the line's end too.
            (code.len() - 1, before.len())
        } else if line.ends_with(LINE_ENDS) {
            // A line of its own.
            let next_line = after.trim_start_matches(LINE_ENDS);
            (line.len(), before.len() - next_line.len())
        } else {
            (line.len(), comment.len())
        };
        self.replace(start, end, "");
        Ok(())
    }

    fn operator(
        &mut self,
        stand_in: &OperatorStandIn,
        site: OperatorSite,
    ) -> Result<(), ProjectionError> {
        let (word_end, kept) = self.word(site.start, "unique")?;
        let start = match site.colon {
            Some(colon) if stand_in.is_clause => {
                if self.text(ByteSpan::new(colon, site.start))? != ": " {
                    return Err(ProjectionError::StructuralMismatch);
                }
                colon as usize
            }
            None if !stand_in.is_clause => site.start as usize,
            _ => return Err(ProjectionError::StructuralMismatch),
        };
        let before = &self.formatted[..start];
        let operand_end = site.operand.end as usize;
        let has_parentheses = before.trim_end().ends_with('(')
            && self.formatted[operand_end..].trim_start().starts_with(')');
        let opens = stand_in.parenthesized && !kept && !has_parentheses;
        let mut text = String::new();
        if stand_in.is_clause && !kept && !before.ends_with(char::is_whitespace) {
            text.push(' ');
        }
        if opens {
            text.push('(');
        }
        text.push_str(stand_in.sign.operator());
        self.replace(start, word_end, text);
        self.operand(stand_in.operand, site.operand)?;
        if opens {
            self.replace(operand_end, operand_end, ")");
        }
        Ok(())
    }

    fn operand(&mut self, stand_in: OperandStandIn, site: ByteSpan) -> Result<(), ProjectionError> {
        let text = self.text(site)?;
        let start = site.start as usize;
        let width = self.marker.len_utf8();
        if let OperandStandIn::Type { filler } = stand_in {
            let markers = text.match_indices(self.marker).map(|(at, _)| at).collect::<Vec<_>>();
            if markers.len() != filler as usize {
                return Err(ProjectionError::StructuralMismatch);
            }
            for at in markers {
                self.replace(start + at, start + at + width, "");
            }
            return Ok(());
        }
        let argument = text
            .strip_prefix(self.marker)
            .filter(|rest| rest.starts_with('<') && rest.ends_with('>'))
            .ok_or(ProjectionError::StructuralMismatch)?;
        let kept_line = argument.starts_with("<\t\n") || argument.starts_with("<\t\r");
        let line_end = if kept_line { "\t".len() + self.line_end.len() } else { 0 };
        self.replace(start, start + width + 1 + line_end, "(");
        self.replace(start + text.len() - 1, start + text.len(), ")");
        if stand_in == OperandStandIn::CommentedName {
            // Code that Oxfmt leaves as it is still has its other parentheses.
            let mut word = next_token(argument, 1);
            while argument[word..].starts_with('(') {
                word = next_token(argument, word + 1);
            }
            if !argument[word..].starts_with("keyof ") {
                return Err(ProjectionError::StructuralMismatch);
            }
            let word = start + width + word;
            self.replace(word, word + "keyof ".len(), "");
        }
        Ok(())
    }
}
