//! The formatter's stand-ins for `component` declarations and `renders` types.
//!
//! Oxfmt breaks lines by the width of what it reads, so every stand-in is as wide as the text it
//! stands for. `M` is a letter that the source doesn't have:
//!
//! - `component Name(` is `function NameM(`.
//! - `name as local: T` is `/*MM*/ local: T`, and `local?: T` is `localM: T`.
//! - `) renders T` is `): unique T`, and any other `renders T` is `unique TM`.
//!
//! Where Oxfmt always prints one space after a stand-in, the projection writes a tab. The tab is
//! still there in code that Oxfmt leaves as it is, such as after a `// prettier-ignore`, and the
//! lift then puts the authored text back.

use crate::{
    component_syntax::{
        ComponentDeclaration, ComponentParameter, ComponentParameterKind, ParameterLayout,
        RendersOperator, RendersReading, RendersSign, operand_names,
    },
    diagnostics::{ProjectionError, to_u32},
    model::{ByteSpan, Overlay},
    trivia::{comments, is_line_end, next_token},
};

use super::{Piece, Rewrite};

/// What the lift needs to write the components of a formatted projection back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::projection) struct ComponentStandIns {
    /// The letter `M`.
    pub(in crate::projection) marker: char,
    /// In the order the projection has them, which Oxfmt keeps.
    pub(in crate::projection) headers: Vec<HeaderStandIn>,
    /// In the order the projection has them, which Oxfmt keeps.
    pub(in crate::projection) operators: Vec<OperatorStandIn>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::projection) struct HeaderStandIn {
    /// The authored `component`.
    keyword: u32,
    pub(in crate::projection) name: ByteSpan,
    /// How many `M` the name ends with.
    pub(in crate::projection) filler: u32,
    /// The token of an `@{` body, for which the projection has only the `{`.
    pub(in crate::projection) code_block: Option<u32>,
    pub(in crate::projection) parameters: Vec<ParameterStandIn>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::projection) struct ParameterStandIn {
    pub(in crate::projection) rename: Option<RenameStandIn>,
    /// The length of what the author wrote between the binding and its `?`.
    pub(in crate::projection) optional_gap: Option<u32>,
    pub(in crate::projection) layout: ParameterLayout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::projection) struct RenameStandIn {
    /// The comment that stands for the prop's name and its `as`.
    pub(in crate::projection) comment: String,
    /// The name and the `as` as they are formatted, up to the space before the binding.
    pub(in crate::projection) formatted: String,
    /// The same as authored, with everything up to the binding.
    pub(in crate::projection) authored: ByteSpan,
    /// Whether Oxfmt leaves the parameter as it is, except for the comment before it.
    pub(in crate::projection) is_ignored: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::projection) struct OperatorStandIn {
    /// The authored `renders`.
    word: u32,
    pub(in crate::projection) sign: RendersSign,
    pub(in crate::projection) is_clause: bool,
    pub(in crate::projection) operand: OperandStandIn,
    /// Whether it needs parentheses, which Oxfmt has no reason to print around its stand-in: in
    /// `A extends (renders? B) ? C : D`, the first `?` would start the branches.
    pub(in crate::projection) parenthesized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::projection) enum OperandStandIn {
    /// The type itself, whose first and last names have this many `M` more.
    Type { filler: u32 },
    /// `M<T>` for a `(T)` that starts with a comment. Oxfmt would take the comment out of the
    /// parentheses, and no line can end there.
    Commented,
    /// `M<keyof T>` for the same around a single name, which Oxfmt would otherwise print right
    /// after the `<`, comment and all.
    CommentedName,
}

pub(in crate::projection) struct FormatRewrites {
    /// In source order.
    pub(in crate::projection) rewrites: Vec<Rewrite>,
    pub(in crate::projection) stand_ins: ComponentStandIns,
}

impl FormatRewrites {
    /// Puts the stand-ins in the order the projection has them. `written` has the authored start of
    /// each rewrite in that order.
    pub(in crate::projection) fn into_stand_ins(self, written: &[u32]) -> ComponentStandIns {
        let mut stand_ins = self.stand_ins;
        let place = |start: u32| written.iter().position(|&at| at == start);
        if !written.is_sorted() {
            stand_ins.headers.sort_by_key(|header| place(header.keyword));
            stand_ins.operators.sort_by_key(|operator| place(operator.word));
        }
        stand_ins
    }
}

/// Lists what the formatter's projection writes for each component and render type, or `None` for a
/// source that has none.
pub(in crate::projection) fn format_rewrites(
    source: &str,
    overlay: &Overlay,
    single_quotes: bool,
) -> Result<Option<FormatRewrites>, ProjectionError> {
    let components = overlay.components();
    if components.is_empty() {
        return Ok(None);
    }
    // These letters can start an identifier, and are one column wide.
    let marker = ('\u{16A0}'..='\u{16EA}')
        .find(|candidate| !source.contains(*candidate))
        .ok_or(ProjectionError::MarkerSpaceExhausted)?;
    let mut lane = FormatLane { source, marker, single_quotes, rewrites: Vec::new() };
    let mut code_block_clauses = Vec::new();
    let mut headers = Vec::with_capacity(components.declarations.len());
    for declaration in &components.declarations {
        let (header, clause) = lane.header(declaration, overlay)?;
        headers.push(header);
        code_block_clauses.extend(clause);
    }
    for parameter in &components.parameters {
        let stand_in = lane.parameter(parameter)?;
        headers
            .get_mut(parameter.component as usize)
            .ok_or(ProjectionError::StructuralMismatch)?
            .parameters
            .push(stand_in);
    }
    let operators = components
        .renders
        .iter()
        .filter(|renders| renders.reading.is_operator())
        .map(|renders| lane.operator(renders, code_block_clauses.contains(&renders.word)))
        .collect::<Result<Vec<_>, _>>()?;
    let mut rewrites = lane.rewrites;
    rewrites.sort_by_key(|rewrite| (rewrite.span.start, rewrite.span.end));
    Ok(Some(FormatRewrites {
        rewrites,
        stand_ins: ComponentStandIns { marker, headers, operators },
    }))
}

struct FormatLane<'a> {
    source: &'a str,
    marker: char,
    single_quotes: bool,
    rewrites: Vec<Rewrite>,
}

impl<'a> FormatLane<'a> {
    fn slice(&self, span: ByteSpan) -> Result<&'a str, ProjectionError> {
        self.source
            .get(span.start as usize..span.end as usize)
            .ok_or(ProjectionError::SourceChanged { offset: span.start })
    }

    fn replace(&mut self, span: ByteSpan, pieces: Vec<Piece>) {
        self.rewrites.push(Rewrite { span, pieces });
    }

    fn markers(&self, count: u32) -> Piece {
        Piece::Text(std::iter::repeat_n(self.marker, count as usize).collect())
    }

    /// Writes a name or a string with `count` more letters, which a string has inside its quotes.
    fn extend_name(&mut self, name: ByteSpan, count: u32) {
        if count == 0 {
            return;
        }
        let quoted = self.source[name.start as usize..].starts_with(['\'', '"']);
        let end = if quoted { name.end - 1 } else { name.end };
        let pieces = vec![
            Piece::Copy(ByteSpan::new(name.start, end)),
            self.markers(count),
            Piece::Copy(ByteSpan::new(end, name.end)),
        ];
        self.replace(name, pieces);
    }

    /// Writes a component's keyword, its name, and the start of its body. Also returns the `renders`
    /// of a clause before an `@{`, whose operand makes up for the `@`.
    fn header(
        &mut self,
        declaration: &ComponentDeclaration,
        overlay: &Overlay,
    ) -> Result<(HeaderStandIn, Option<u32>), ProjectionError> {
        let ComponentDeclaration { keyword, name, parameters, body } = *declaration;
        let keyword_end = keyword + to_u32("component".len())?;
        self.replace(ByteSpan::new(keyword, keyword_end), vec![Piece::text("function\t")]);
        let code_block = overlay
            .tokens
            .binary_search_by_key(&(body.start - 1), |token| token.span.start)
            .ok()
            .map(to_u32)
            .transpose()?;
        let mut filler = 1;
        let mut clause = None;
        if code_block.is_some() {
            self.replace(ByteSpan::new(body.start - 1, body.start), Vec::new());
            let renders = &overlay.components().renders;
            let next = renders.partition_point(|renders| renders.word < parameters.end);
            clause = renders.get(next).map(|next| next.word).filter(|&word| word < body.start);
            // Without a clause, the `@` counts only while the name is on its line.
            filler += u32::from(clause.is_none());
        }
        self.extend_name(name, filler);
        let header = HeaderStandIn { keyword, name, filler, code_block, parameters: Vec::new() };
        Ok((header, clause))
    }

    fn parameter(
        &mut self,
        parameter: &ComponentParameter,
    ) -> Result<ParameterStandIn, ProjectionError> {
        let binding = parameter.binding;
        let rename = (parameter.kind == ComponentParameterKind::Renamed)
            .then(|| self.rename(parameter))
            .transpose()?;
        let optional_gap = parameter
            .optional_end
            .map(|end| {
                let gap = ByteSpan::new(binding.end, end - 1);
                let mut pieces = vec![self.markers(1)];
                if !gap.is_empty() {
                    pieces.extend([Piece::text("\t"), Piece::Copy(gap)]);
                }
                self.replace(ByteSpan::new(gap.start, end), pieces);
                Ok(gap.end - gap.start)
            })
            .transpose()?;
        match parameter.binding.layout {
            ParameterLayout::Same => {}
            // Oxfmt prints a union of one type as that type, and hugs no union.
            ParameterLayout::LoneObjectType => {
                let colon = binding.annotation.start;
                self.replace(ByteSpan::new(colon, colon + 1), vec![Piece::text(":|\t")]);
            }
            // The comment needs a line, which breaks the pattern.
            ParameterLayout::NestedPattern => {
                let close = binding.end - 1;
                let comment = format!("\t//{}\n", self.marker);
                self.replace(ByteSpan::new(close, close), vec![Piece::Text(comment)]);
            }
        }
        Ok(ParameterStandIn { rename, optional_gap, layout: binding.layout })
    }

    fn rename(&mut self, parameter: &ComponentParameter) -> Result<RenameStandIn, ProjectionError> {
        let authored = ByteSpan::new(parameter.name.start, parameter.local);
        let between = self.slice(ByteSpan::new(parameter.name.end, parameter.local))?;
        let word = next_token(between, 0);
        let after =
            between[word..].strip_prefix("as").ok_or(ProjectionError::StructuralMismatch)?;

        let mut formatted = canonical_name(self.slice(parameter.name)?, self.single_quotes);
        push_comments(&mut formatted, &between[..word]);
        push_word(&mut formatted, "as");
        push_comments(&mut formatted, after);

        let comment = comment_of_width(&formatted, self.marker);
        self.replace(authored, vec![Piece::Text(format!("{comment}\t"))]);
        let is_ignored = ends_with_ignore_comment(&self.source[..authored.start as usize]);
        Ok(RenameStandIn { comment, formatted, authored, is_ignored })
    }

    fn operator(
        &mut self,
        renders: &RendersOperator,
        before_code_block: bool,
    ) -> Result<OperatorStandIn, ProjectionError> {
        let is_clause = renders.reading == RendersReading::Clause;
        let word_end = renders.word + to_u32(renders.sign.authored_len())?;
        let text = if is_clause { ": unique\t" } else { "unique\t" };
        self.replace(ByteSpan::new(renders.word, word_end), vec![Piece::text(text)]);
        let parenthesized = renders.in_condition && renders.sign == RendersSign::Optional;
        let mut filler = u32::from(renders.sign != RendersSign::One) + u32::from(!is_clause);
        if parenthesized {
            filler += 2;
        }
        let operand = self.operand(renders, is_clause, filler, u32::from(before_code_block))?;
        Ok(OperatorStandIn {
            word: renders.word,
            sign: renders.sign,
            is_clause,
            operand,
            parenthesized,
        })
    }

    /// Writes an operand with `filler` more letters in its first name and `last_filler` in its
    /// last one.
    fn operand(
        &mut self,
        renders: &RendersOperator,
        is_clause: bool,
        filler: u32,
        last_filler: u32,
    ) -> Result<OperandStandIn, ProjectionError> {
        let span = renders.operand;
        let text = self.slice(span)?;
        let names = operand_names(text)
            .into_iter()
            .map(|(start, end)| {
                Ok(ByteSpan::new(span.start + to_u32(start)?, span.start + to_u32(end)?))
            })
            .collect::<Result<Vec<_>, ProjectionError>>()?;
        let (Some(&first), Some(&last)) = (names.first(), names.last()) else {
            return Err(ProjectionError::StructuralMismatch);
        };
        let single = names.len() == 1;

        // Everything before the first name is parentheses, `|`, and trivia.
        let before = self.slice(ByteSpan::new(span.start, first.start))?;
        let leading = comments(before);
        let ends_line =
            leading.iter().any(|comment| comment.ends_line || comment.text.contains(is_line_end));
        if !leading.is_empty() && (!single || ends_line && !is_clause) {
            // Oxfmt keeps a comment on its line when it starts one.
            let starts_line = before[1..].trim_start_matches([' ', '\t']).starts_with(is_line_end);
            let open_text = if ends_line && !starts_line { "<\t\n" } else { "<" };
            let open = ByteSpan::new(span.start, span.start + 1);
            let close = ByteSpan::new(span.end - 1, span.end);
            self.replace(open, vec![self.markers(1), Piece::text(open_text)]);
            self.replace(close, vec![Piece::text(">")]);
            if !single {
                return Ok(OperandStandIn::Commented);
            }
            self.replace(ByteSpan::new(first.start, first.start), vec![Piece::text("keyof ")]);
            return Ok(OperandStandIn::CommentedName);
        }

        if single {
            self.extend_name(first, filler + last_filler);
        } else {
            self.extend_name(first, filler);
            self.extend_name(last, last_filler);
        }
        Ok(OperandStandIn::Type { filler: filler + last_filler })
    }
}

/// Whether `text` ends with the comment that keeps Oxfmt from formatting what follows.
fn ends_with_ignore_comment(text: &str) -> bool {
    let text = text.trim_end();
    let text = text.strip_suffix("*/").unwrap_or(text).trim_end();
    ["prettier-ignore", "oxfmt-ignore"].into_iter().any(|directive| {
        text.strip_suffix(directive).is_some_and(|before| before.trim_end().ends_with(['/', '*']))
    })
}

/// Adds a word after a space or at the start of a line.
fn push_word(text: &mut String, word: &str) {
    if !text.ends_with('\n') {
        text.push(' ');
    }
    text.push_str(word);
}

fn push_comments(text: &mut String, trivia: &str) {
    for comment in comments(trivia) {
        push_word(text, comment.text.trim_end());
        if comment.is_line() {
            text.push('\n');
        }
    }
}

/// A comment that is as wide as `text`. For a text with several lines, that goes for its first and
/// last ones.
fn comment_of_width(text: &str, marker: char) -> String {
    // The letters of the author's own scripts can be wider than one column.
    let fill = |line: &str, delimiter: usize| {
        let mut spare = delimiter;
        let mut kept = String::new();
        for character in line.chars() {
            if character.is_ascii() && spare > 0 {
                spare -= 1;
            } else {
                kept.push(if character.is_ascii() { marker } else { character });
            }
        }
        let excess = kept.chars().take(spare).map(char::len_utf8).sum();
        kept.split_off(excess)
    };
    match (text.find('\n'), text.rfind('\n')) {
        (Some(first), Some(last)) => {
            // Oxfmt indents the lines of a comment that all start with `*`.
            let last = fill(&text[last + 1..], 3);
            format!("/*{}\n{marker}{last}*/", fill(&text[..first], 2))
        }
        _ => format!("/*{}*/", fill(text, 4)),
    }
}

/// A prop's name as Oxfmt writes a string: in the preferred quotes, or in the others where that
/// needs fewer escapes.
fn canonical_name(written: &str, single_quotes: bool) -> String {
    let Some(content) = written.strip_prefix(['\'', '"']).and_then(|rest| {
        let end = rest.len().checked_sub(1)?;
        rest.get(..end)
    }) else {
        return written.to_owned();
    };
    let (preferred, other) = if single_quotes { ('\'', '"') } else { ('"', '\'') };
    let swap = content.matches(preferred).count() > content.matches(other).count();
    let quote = if swap { other } else { preferred };
    let mut name = String::with_capacity(written.len());
    name.push(quote);
    let mut characters = content.chars();
    while let Some(character) = characters.next() {
        match character {
            '\\' => match characters.next() {
                Some(escaped) if matches!(escaped, '\'' | '"') && escaped != quote => {
                    name.push(escaped);
                }
                escaped => {
                    name.push('\\');
                    name.extend(escaped);
                }
            },
            _ if character == quote => {
                name.push('\\');
                name.push(character);
            }
            _ => name.push(character),
        }
    }
    name.push(quote);
    name
}

#[cfg(test)]
mod tests {
    use super::{canonical_name, comment_of_width};

    #[test]
    fn a_comment_is_as_wide_as_the_text_it_stands_for() {
        assert_eq!(comment_of_width("title as", 'M'), "/*MMMM*/");
        assert_eq!(comment_of_width("a as", 'M'), "/**/");
        assert_eq!(comment_of_width("\u{e9}t\u{e9} as", 'M'), "/*\u{e9}\u{e9}*/");
        assert_eq!(comment_of_width("\u{e9} as", 'M'), "/**/");
        assert_eq!(comment_of_width("a // why\nas", 'M'), "/*MMMMMM\nM*/");
        assert_eq!(comment_of_width("a as // why\n", 'M'), "/*MMMMMMMMM\nM*/");
    }

    #[test]
    fn a_quoted_name_gets_the_quotes_that_need_fewer_escapes() {
        assert_eq!(canonical_name("title", false), "title");
        assert_eq!(canonical_name("'data-x'", false), "\"data-x\"");
        assert_eq!(canonical_name("\"data-x\"", true), "'data-x'");
        assert_eq!(canonical_name(r#"'a"b'"#, false), r#"'a"b'"#);
        assert_eq!(canonical_name(r"'a\'b'", false), r#""a'b""#);
        assert_eq!(canonical_name(r"'\u0061'", false), r#""\u0061""#);
    }
}
