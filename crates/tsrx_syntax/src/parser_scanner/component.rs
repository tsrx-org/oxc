//! Recognizing `component` declarations and `renders` types.
//!
//! `component` and `renders` are names everywhere TSX already gives them a meaning, so what
//! `@tsrx/core` decides while parsing is decided here from the tokens around the word. A
//! `component` before a name on its line can't be anything else in valid TSX. A `renders` can, in
//! `renders(x)` or `renders? a : b`, so each one keeps both readings: the scan records the likely
//! one and the parser asks for the other when the projection doesn't parse as that.

use crate::{
    component_syntax::{
        ComponentDeclaration, ComponentEdit, ComponentEditKind, ComponentError, ComponentErrorKind,
        ComponentParameter, ComponentParameterKind, ComponentSyntax, RendersOperator,
        RendersReading, RendersSign, authored_name,
    },
    diagnostics::{ProjectionError, to_u32},
    model::ByteSpan,
};

use super::Scanner;
use super::lexical::{line_terminator_len, trivia_whitespace_len, unicode_space_len};

/// Words that carry on the expression or type before them, so they are never the name after
/// `component` or the type after `renders`.
const CONTINUING_WORDS: &[&[u8]] =
    &[b"as", b"extends", b"in", b"instanceof", b"is", b"of", b"satisfies"];

/// Words that are never a declaration's name.
const RESERVED_WORDS: &[&[u8]] = &[
    b"break",
    b"case",
    b"catch",
    b"class",
    b"const",
    b"continue",
    b"debugger",
    b"default",
    b"delete",
    b"do",
    b"else",
    b"enum",
    b"export",
    b"extends",
    b"false",
    b"finally",
    b"for",
    b"function",
    b"if",
    b"import",
    b"in",
    b"instanceof",
    b"new",
    b"null",
    b"return",
    b"super",
    b"switch",
    b"this",
    b"throw",
    b"true",
    b"try",
    b"typeof",
    b"var",
    b"void",
    b"while",
    b"with",
];

/// Words a type can follow directly.
const WORDS_BEFORE_A_TYPE: &[&[u8]] =
    &[b"as", b"extends", b"in", b"is", b"keyof", b"readonly", b"renders", b"satisfies", b"unique"];

/// Types that are a word of their own unless a `.` follows.
const KEYWORD_TYPES: &[&[u8]] = &[
    b"any",
    b"bigint",
    b"boolean",
    b"never",
    b"null",
    b"number",
    b"object",
    b"string",
    b"symbol",
    b"undefined",
    b"unknown",
    b"void",
];

/// Where a scan reads a word the other way than it would by itself, in ascending order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComponentReadings {
    /// Offsets of `component` words that are names.
    pub component_names: Vec<u32>,
    /// Offsets of `renders` words whose likely reading is the wrong one.
    pub flipped_renders: Vec<u32>,
}

/// What a region's scan keeps while it passes `component` headers and types.
#[derive(Default)]
pub(super) struct ComponentScan {
    /// The headers still open, innermost last.
    heads: Vec<ComponentHead>,
    /// The `(` that opens a header's parameters, and its declaration.
    parameters_at: Option<(usize, u32)>,
    /// The `component` that `async` or `declare` was read before.
    modified: Option<usize>,
    /// The end of the last word that declares a name, which can be on the next line.
    declares: Option<usize>,
    /// The end of the last `extends`, and the delimiter depth it is at.
    extends: Option<(usize, usize)>,
    /// The end of the last `as` or `satisfies`, and the delimiter depth it is at.
    asserts: Option<(usize, usize)>,
    /// The name or pattern that the last parameter binds, where every word is a name.
    binding: Option<usize>,
}

/// The parameter list of one `component` header.
struct ComponentHead {
    component: u32,
    /// The region's delimiter depth inside the parentheses.
    depth: usize,
    /// Whether the next token starts a parameter.
    at_parameter: bool,
    /// Tokens before this belong to a parameter's binding or type.
    resume: usize,
    /// Whether the parameter's default is being read.
    in_default: bool,
    /// Each prop so far, and whether it is a shorthand.
    props: Vec<(String, bool)>,
    /// The current parameter's prop repeats an earlier one.
    duplicate: Option<ComponentError>,
    /// The parameters with a pattern and a `?`, which core reports once it reaches the body.
    optional_patterns: Vec<u32>,
}

/// A token's place, for deciding whether a statement or a type can start there.
#[derive(Clone, Copy)]
pub(super) struct WordContext {
    /// The end of the last token before the word, comments aside.
    pub(super) previous_end: usize,
    pub(super) region_start: usize,
    /// Whether the innermost brackets can hold statements, as braces and a whole file do.
    pub(super) statements: bool,
    /// How many delimiters are open in the region.
    pub(super) depth: usize,
}

/// How far a type after `renders` reaches, and whether it can follow `renders`.
#[derive(Clone, Copy)]
struct RendersOperand {
    end: usize,
    valid: bool,
}

/// Where a word sits relative to the `extends` before it.
enum ExtendsPosition {
    /// In the type after `extends`, outside any brackets.
    Operand,
    /// Past the condition's `?`, or past a `=>` in the type after `extends`.
    Past,
    /// Somewhere the `extends` says nothing about.
    Elsewhere,
}

const fn operator_if(operator: bool) -> RendersReading {
    if operator { RendersReading::Operator } else { RendersReading::Name }
}

/// Unicode's uppercase letters (`Lu`), without the numerals and symbols that are uppercase too.
fn is_capital_letter(character: char) -> bool {
    character.is_uppercase()
        && !matches!(
            character,
            '\u{2160}'..='\u{216f}' | '\u{24b6}'..='\u{24cf}' | '\u{1f130}'..='\u{1f189}'
        )
}

impl ComponentScan {
    /// Whether the next token is directly inside an open header's parentheses.
    pub(super) fn is_in_head(&self, depth: usize) -> bool {
        self.heads.last().is_some_and(|head| head.depth == depth)
    }

    pub(super) fn open_parenthesis(&mut self, index: usize, depth: usize) {
        if let Some((open, component)) = self.parameters_at
            && open == index
        {
            self.parameters_at = None;
            self.heads.push(ComponentHead {
                component,
                depth,
                at_parameter: true,
                resume: 0,
                in_default: false,
                props: Vec::new(),
                duplicate: None,
                optional_patterns: Vec::new(),
            });
        }
    }
}

impl Scanner<'_> {
    /// The end of the word at `start`, past any Unicode escapes in it.
    fn escaped_word_end(&self, start: usize) -> usize {
        let mut end = self.skip_identifier(start);
        while self.bytes.get(end..end + 2) == Some(br"\u") {
            let escape_end = if self.bytes.get(end + 2) == Some(&b'{') {
                match self.bytes[end..].iter().position(|byte| *byte == b'}') {
                    Some(close) => end + close + 1,
                    None => return end,
                }
            } else {
                (end + 6).min(self.bytes.len())
            };
            end = escape_end;
            while let Some(width) = self.identifier_continue_width(end) {
                end += width;
            }
        }
        end
    }

    /// The word that starts at `start`, if one does.
    fn word_at(&self, start: usize) -> Option<&[u8]> {
        self.identifier_start_width(start)?;
        self.bytes.get(start..self.skip_identifier(start))
    }

    /// The next token's offset when it is on the same line, comments between included. As in core,
    /// only ASCII spaces come between a word and what gives it its meaning.
    fn skip_inline_trivia(&self, start: usize) -> Option<usize> {
        let end = self.skip_trivia(start).ok()?;
        (!self.breaks_line(start, end)).then_some(end)
    }

    fn breaks_line(&self, start: usize, end: usize) -> bool {
        (start..end).any(|at| line_terminator_len(self.bytes, at) != 0)
    }

    /// The word that ends at `end`, for the token before another.
    fn word_before(&self, end: usize) -> &[u8] {
        let mut start = end;
        while start > 0
            && (self.bytes[start - 1].is_ascii_alphanumeric()
                || matches!(self.bytes[start - 1], b'_' | b'$'))
        {
            start -= 1;
        }
        &self.bytes[start..end]
    }

    /// The offset of the name a declaration could have after the word that ends at `end`.
    fn name_after(&self, end: usize) -> Option<usize> {
        let start = self.skip_inline_trivia(end)?;
        let word = self.word_at(start)?;
        (start != end && !RESERVED_WORDS.contains(&word) && !CONTINUING_WORDS.contains(&word))
            .then_some(start)
    }

    /// The operator that the `renders` ending at `end` is, and the offset of the type after it, or
    /// `None` where the word is only a name. The type is on the same line, unless nothing else can
    /// follow the word (`any_line`).
    pub(super) fn renders_operator_at(
        &self,
        end: usize,
        any_line: bool,
    ) -> Option<(RendersSign, usize)> {
        let sign = match self.bytes.get(end) {
            Some(b'?') => RendersSign::Optional,
            Some(b'*') => RendersSign::Many,
            _ => RendersSign::One,
        };
        let from = end + usize::from(sign != RendersSign::One);
        let next =
            if any_line { self.skip_trivia(from).ok()? } else { self.skip_inline_trivia(from)? };
        if matches!(self.bytes.get(next), Some(b'(' | b'\'' | b'"')) {
            return Some((sign, next));
        }
        if next == end || CONTINUING_WORDS.contains(&self.word_at(next)?) {
            return None;
        }
        Some((sign, next))
    }

    /// Whether a statement can start at `index`. A line break before it is enough here, because
    /// the parser asks again once it knows where the declaration ended up.
    fn statement_can_start(
        &self,
        scan: &ComponentScan,
        index: usize,
        context: WordContext,
    ) -> bool {
        if context.previous_end == context.region_start {
            return context.statements;
        }
        matches!(self.bytes[context.previous_end - 1], b';' | b'{' | b'}' | b':')
            || matches!(self.word_before(context.previous_end), b"export" | b"default")
            || context.statements
                && self.breaks_line(context.previous_end, index)
                && scan.declares != Some(context.previous_end)
                && !self.is_imported_name(index)
    }

    /// Whether `from` and a string follow the word at `index`, as in `import * as name from "a"`.
    fn is_imported_name(&self, index: usize) -> bool {
        self.skip_space(self.skip_identifier(index)).is_ok_and(|from| {
            self.word_at(from) == Some(b"from")
                && self
                    .skip_space(from + b"from".len())
                    .is_ok_and(|source| matches!(self.bytes.get(source), Some(b'\'' | b'"')))
        })
    }

    /// Reads a word that `component` or `renders` syntax gives a meaning, and returns the offset to
    /// scan on from.
    pub(super) fn scan_contextual_word(
        &mut self,
        scan: &mut ComponentScan,
        index: usize,
        end: usize,
        context: WordContext,
    ) -> Result<usize, ProjectionError> {
        if scan.binding == Some(index) {
            return Ok(end);
        }
        match &self.bytes[index..end] {
            // After a `.` it is the name of a property.
            b"class" | b"const" | b"import" | b"let" | b"var"
                if !self.bytes[..context.previous_end].ends_with(b".") =>
            {
                scan.declares = Some(end);
            }
            b"type"
                if scan.declares == Some(context.previous_end)
                    && self.word_before(context.previous_end) == b"import" =>
            {
                scan.declares = Some(end);
            }
            b"extends" => scan.extends = Some((end, context.depth)),
            b"as" | b"satisfies" => scan.asserts = Some((end, context.depth)),
            b"renders" => self.scan_renders_word(scan, index, end, context)?,
            b"async" | b"declare" => {
                if let Some(word) = self.skip_inline_trivia(end)
                    && self.word_at(word) == Some(b"component")
                    && self.name_after(word + b"component".len()).is_some()
                    && self.statement_can_start(scan, index, context)
                {
                    self.push_component_error(
                        ComponentErrorKind::Modifier,
                        index,
                        end,
                        index,
                        None,
                    )?;
                    scan.modified = Some(word);
                }
            }
            b"component" => {
                if let Some(name) = self.name_after(end)
                    && (scan.modified.take() == Some(index)
                        || self.statement_can_start(scan, index, context))
                    && self.readings.component_names.binary_search(&to_u32(index)?).is_err()
                {
                    return self.scan_component_start(scan, index, name);
                }
            }
            _ => {}
        }
        Ok(end)
    }

    /// Records a declaration's keyword and name, finds its parameters' `(`, and returns the end of
    /// the name.
    fn scan_component_start(
        &mut self,
        scan: &mut ComponentScan,
        keyword: usize,
        name: usize,
    ) -> Result<usize, ProjectionError> {
        let name_end = self.escaped_word_end(name);
        let component = to_u32(self.components.declarations.len())?;
        self.components.declarations.push(ComponentDeclaration {
            keyword: to_u32(keyword)?,
            name: ByteSpan::new(to_u32(name)?, to_u32(name_end)?),
        });
        self.push_component_edit(
            ComponentEditKind::Keyword,
            keyword,
            keyword + b"component".len(),
        )?;
        let capital = std::str::from_utf8(&self.bytes[name..name_end])
            .ok()
            .and_then(|written| authored_name(written).chars().next())
            .is_some_and(is_capital_letter);
        if !capital {
            self.push_component_error(ComponentErrorKind::Name, name, name_end, name_end, None)?;
        }
        let mut header_end = name_end;
        let mut open = self.skip_space(header_end)?;
        if self.bytes.get(open) == Some(&b'<') {
            let Some(type_parameters_end) = self.type_list_end(open + 1) else {
                return Ok(name_end);
            };
            header_end = type_parameters_end;
            open = self.skip_space(header_end)?;
        }
        if self.bytes.get(open) == Some(&b'(') {
            scan.parameters_at = Some((open, component));
        } else {
            self.push_unexpected_token(open, header_end, None)?;
        }
        Ok(name_end)
    }

    /// Reads one token directly inside a header's parentheses. Returns the offset to scan on from
    /// when it isn't `index`.
    pub(super) fn scan_component_head_token(
        &mut self,
        scan: &mut ComponentScan,
        index: usize,
        previous_end: usize,
    ) -> Result<Option<usize>, ProjectionError> {
        let Some(head) = scan.heads.last_mut() else {
            return Ok(None);
        };
        if index < head.resume {
            return Ok(None);
        }
        let byte = self.bytes[index];
        if head.at_parameter && byte != b')' {
            head.at_parameter = false;
            head.in_default = false;
            let binding = self.scan_component_parameter(head, index)?;
            scan.binding = Some(binding);
            return Ok((binding != index).then_some(binding));
        }
        match byte {
            b',' | b')' => {
                self.push_duplicate_prop(head, previous_end)?;
                head.at_parameter = byte == b',';
            }
            b'=' => head.in_default = true,
            // The commas of type arguments don't end the default.
            b'<' if head.in_default => {
                if let Some(end) = self.type_argument_list_end(index) {
                    head.resume = end;
                }
            }
            _ => {}
        }
        Ok(None)
    }

    /// Records the parameter that starts at `start` and returns the offset of its binding, where the
    /// scan carries on.
    fn scan_component_parameter(
        &mut self,
        head: &mut ComponentHead,
        start: usize,
    ) -> Result<usize, ProjectionError> {
        let parameter = Some(to_u32(self.components.parameters.len())?);
        let byte = self.bytes[start];
        if self.bytes.get(start..start + 3) == Some(b"...") {
            self.push_component_parameter(
                head,
                ComponentParameterKind::Rest,
                (start, start + 3),
                start,
            )?;
            let binding = self.skip_space(start + 3)?;
            let Some(binding_end) = self.binding_end(binding) else {
                head.resume = self.bytes.len();
                return Ok(start);
            };
            self.scan_component_parameter_type(head, start, binding_end)?;
            return Ok(binding);
        }
        if matches!(byte, b'{' | b'[') {
            self.push_component_parameter(
                head,
                ComponentParameterKind::Shorthand,
                (start, start),
                start,
            )?;
            self.push_component_error(
                ComponentErrorKind::ParameterPattern,
                start,
                start + 1,
                start,
                parameter,
            )?;
            head.resume = self.bytes.len();
            return Ok(start);
        }
        let quoted = matches!(byte, b'\'' | b'"');
        let name_end = if quoted {
            self.skip_quote(start, byte)?
        } else if self.identifier_start_width(start).is_some() {
            self.escaped_word_end(start)
        } else {
            self.push_unexpected_token(start, start, None)?;
            head.resume = self.bytes.len();
            return Ok(start);
        };
        let word = self.skip_space(name_end)?;
        let renamed = self.word_at(word) == Some(b"as");
        let reserved = || {
            let written = String::from_utf8_lossy(&self.bytes[start..name_end]);
            RESERVED_WORDS.contains(&authored_name(&written).as_bytes())
        };
        if !renamed && (quoted || reserved()) {
            self.push_component_parameter(
                head,
                ComponentParameterKind::Shorthand,
                (start, name_end),
                start,
            )?;
            self.push_component_error(
                ComponentErrorKind::ParameterName,
                start,
                name_end,
                start,
                parameter,
            )?;
            head.resume = self.bytes.len();
            return Ok(start);
        }
        let local = if renamed { self.skip_space(word + 2)? } else { start };
        let kind = if renamed {
            ComponentParameterKind::Renamed
        } else {
            ComponentParameterKind::Shorthand
        };
        self.push_component_parameter(head, kind, (start, name_end), local)?;
        if renamed {
            self.push_component_edit(ComponentEditKind::Omitted, start, name_end)?;
            self.push_component_edit(ComponentEditKind::Omitted, word, word + 2)?;
        }
        let binding_end = self.binding_end(local);
        let Some(binding_end) = binding_end.filter(|_| self.word_at(local) != Some(b"this")) else {
            self.push_unexpected_token(local, local, None)?;
            head.resume = self.bytes.len();
            return Ok(local);
        };
        self.scan_component_parameter_type(head, local, binding_end)?;
        Ok(local)
    }

    /// Reads the `?` and the type after a binding, which core reports when the type is missing,
    /// and leaves the header at what follows them.
    fn scan_component_parameter_type(
        &mut self,
        head: &mut ComponentHead,
        binding: usize,
        binding_end: usize,
    ) -> Result<(), ProjectionError> {
        let parameter = self.components.parameters.len() - 1;
        let mut end = binding_end;
        let mut next = self.skip_space(end)?;
        let question = (self.bytes.get(next) == Some(&b'?')).then_some(next);
        if question.is_some() {
            end = next + 1;
            next = self.skip_space(end)?;
        }
        let error_parameter = Some(to_u32(parameter)?);
        if self.bytes.get(next) == Some(&b':') {
            let Some(type_end) =
                self.type_annotation_end(next + 1).filter(|&end| end < self.bytes.len())
            else {
                head.resume = self.bytes.len();
                return Ok(());
            };
            next = type_end;
            end = self.trivia_start(type_end);
        } else {
            self.push_component_error(
                ComponentErrorKind::ParameterType,
                binding,
                end,
                end,
                error_parameter,
            )?;
        }
        if !matches!(self.bytes.get(next), Some(b'=' | b',' | b')')) {
            self.push_unexpected_token(next, next, error_parameter)?;
        }
        if self.bytes.get(next) != Some(&b'=') {
            self.push_duplicate_prop(head, end)?;
        }
        head.resume = next;
        if let Some(question) = question
            && self.components.parameters[parameter].kind != ComponentParameterKind::Rest
        {
            self.components.parameters[parameter].optional_end = Some(to_u32(question + 1)?);
            self.push_component_edit(ComponentEditKind::Omitted, question, question + 1)?;
            if matches!(self.bytes[binding], b'{' | b'[') {
                head.optional_patterns.push(to_u32(parameter)?);
            }
        }
        Ok(())
    }

    /// Reports a repeated prop once its parameter has been read up to `end`.
    fn push_duplicate_prop(
        &mut self,
        head: &mut ComponentHead,
        end: usize,
    ) -> Result<(), ProjectionError> {
        if let Some(mut duplicate) = head.duplicate.take() {
            duplicate.read_to = to_u32(end)?;
            self.components.errors.push(duplicate);
        }
        Ok(())
    }

    fn push_component_parameter(
        &mut self,
        head: &mut ComponentHead,
        kind: ComponentParameterKind,
        (name, name_end): (usize, usize),
        local: usize,
    ) -> Result<(), ProjectionError> {
        let parameter = to_u32(self.components.parameters.len())?;
        let span = ByteSpan::new(to_u32(name)?, to_u32(name_end)?);
        self.components.parameters.push(ComponentParameter {
            component: head.component,
            kind,
            name: span,
            local: to_u32(local)?,
            optional_end: None,
        });
        if kind == ComponentParameterKind::Rest || span.is_empty() {
            return Ok(());
        }
        let prop = authored_name(&String::from_utf8_lossy(&self.bytes[name..name_end]));
        let shorthand = kind == ComponentParameterKind::Shorthand;
        match head.props.iter().find(|(earlier, _)| *earlier == prop) {
            // Two parameters of the same name are a duplicate binding already.
            Some((_, true)) if shorthand => {}
            Some(_) => {
                head.duplicate = Some(ComponentError {
                    kind: ComponentErrorKind::DuplicateProp,
                    span,
                    read_to: span.end,
                    parameter: Some(parameter),
                });
            }
            None => head.props.push((prop, shorthand)),
        }
        Ok(())
    }

    /// The end of the identifier or pattern a parameter binds at `start`.
    fn binding_end(&self, start: usize) -> Option<usize> {
        match self.bytes.get(start)? {
            b'{' | b'[' => self.bracket_group_end(start),
            _ => {
                self.identifier_start_width(start)?;
                Some(self.escaped_word_end(start))
            }
        }
    }

    /// Reads what follows the `)` before `index` that closes a header: the clause that says what
    /// the component renders, and the start of the body. Returns the body's offset when a clause
    /// comes before it.
    pub(super) fn scan_component_header_end(
        &mut self,
        scan: &mut ComponentScan,
        index: usize,
    ) -> Result<Option<usize>, ProjectionError> {
        let optional_patterns =
            scan.heads.pop().map_or_else(Vec::new, |head| head.optional_patterns);
        let next = self.skip_space(index)?;
        if self.bytes.get(next) == Some(&b':') {
            self.push_component_error(ComponentErrorKind::ReturnType, next, next + 1, next, None)?;
            return Ok(None);
        }
        if self.word_at(next) != Some(b"renders") {
            if self.component_body_starts(next) {
                self.push_optional_patterns(&optional_patterns, index)?;
            } else {
                self.push_unexpected_token(next, index, None)?;
            }
            return Ok(None);
        }
        let word_end = next + b"renders".len();
        let Some((sign, operand_start)) = self.renders_operator_at(word_end, true) else {
            self.push_component_error(
                ComponentErrorKind::MissingRendersOperand,
                next,
                word_end,
                index,
                None,
            )?;
            return Ok(None);
        };
        self.push_component_edit(ComponentEditKind::Clause, next, next + sign.authored_len())?;
        let operand = self.renders_operand(operand_start);
        self.push_renders(next, sign, operand_start, operand, RendersReading::Clause, true)?;
        let Some(operand) = operand else {
            return Ok(None);
        };
        let body = self.skip_space(operand.end)?;
        if self.bytes.get(body) == Some(&b'|') {
            self.push_component_error(
                ComponentErrorKind::RendersUnion,
                body,
                body + 1,
                body,
                None,
            )?;
        } else if self.component_body_starts(body) {
            self.push_optional_patterns(&optional_patterns, operand.end)?;
            return Ok(Some(body));
        } else {
            self.push_unexpected_token(body, operand.end, None)?;
        }
        Ok(None)
    }

    fn push_optional_patterns(
        &mut self,
        parameters: &[u32],
        header_end: usize,
    ) -> Result<(), ProjectionError> {
        for &parameter in parameters {
            let local = self.components.parameters[parameter as usize].local as usize;
            self.push_component_error(
                ComponentErrorKind::OptionalPattern,
                local,
                local + 1,
                header_end,
                Some(parameter),
            )?;
        }
        Ok(())
    }

    fn component_body_starts(&self, index: usize) -> bool {
        self.bytes.get(index) == Some(&b'{') || self.bytes.get(index..index + 2) == Some(b"@{")
    }

    /// Records the `renders` at `index` if a type operator can start there.
    fn scan_renders_word(
        &mut self,
        scan: &ComponentScan,
        index: usize,
        end: usize,
        context: WordContext,
    ) -> Result<(), ProjectionError> {
        // A component's own clause is recorded with its header.
        if self.components.renders.last().is_some_and(|last| last.word as usize >= index) {
            return Ok(());
        }
        let Some((sign, operand_start)) = self.renders_operator_at(end, false) else {
            return Ok(());
        };
        if !self.type_can_start(context) {
            return Ok(());
        }
        let operand = self.renders_operand(operand_start);
        let mut reading = self.renders_reading(scan, index, sign, operand_start, operand, context);
        if self.readings.flipped_renders.binary_search(&to_u32(index)?).is_ok() {
            reading = match reading {
                RendersReading::Name | RendersReading::Condition => RendersReading::Operator,
                RendersReading::Operator | RendersReading::Clause => RendersReading::Name,
            };
        }
        if reading == RendersReading::Operator {
            self.push_component_edit(
                ComponentEditKind::Operator,
                index,
                index + sign.authored_len(),
            )?;
        }
        // `renders T` is two words in a row. The other forms are also a call, a product and a
        // condition.
        let certain = sign == RendersSign::One && self.bytes[operand_start] != b'('
            || self.only_a_type_follows(context.previous_end);
        self.push_renders(index, sign, operand_start, operand, reading, certain)
    }

    fn push_renders(
        &mut self,
        word: usize,
        sign: RendersSign,
        operand_start: usize,
        operand: Option<RendersOperand>,
        reading: RendersReading,
        certain: bool,
    ) -> Result<(), ProjectionError> {
        let first_token_end = if self.identifier_start_width(operand_start).is_some() {
            self.escaped_word_end(operand_start)
        } else {
            operand_start + 1
        };
        self.components.renders.push(RendersOperator {
            word: to_u32(word)?,
            sign,
            reading,
            certain,
            operand: ByteSpan::new(
                to_u32(operand_start)?,
                to_u32(operand.map_or(first_token_end, |operand| operand.end))?,
            ),
            // Without a type to look at, the parser's own error says what is wrong.
            valid: operand.is_none_or(|operand| operand.valid),
            doubtful_end: to_u32(match operand {
                Some(operand) => self.skip_space(operand.end)? + 1,
                None => first_token_end,
            })?,
        });
        Ok(())
    }

    /// Whether a type can start after the token that ends at `context.previous_end`.
    fn type_can_start(&self, context: WordContext) -> bool {
        let end = context.previous_end;
        if end == context.region_start {
            // `${renders T}` in a template literal type.
            return !context.statements;
        }
        match self.bytes[end - 1] {
            b':' | b'=' | b'|' | b'&' | b'<' | b'>' | b',' | b'(' | b'[' | b'?' | b'*' => true,
            b'.' => self.bytes[..end].ends_with(b"..."),
            _ => WORDS_BEFORE_A_TYPE.contains(&self.word_before(end)),
        }
    }

    /// Whether the word that ends at `end` comes before types only.
    fn only_a_type_follows(&self, end: usize) -> bool {
        matches!(
            self.word_before(end),
            b"as" | b"is" | b"keyof" | b"readonly" | b"satisfies" | b"unique"
        )
    }

    /// What a `renders` that can be a type operator probably is.
    fn renders_reading(
        &self,
        scan: &ComponentScan,
        index: usize,
        sign: RendersSign,
        operand_start: usize,
        operand: Option<RendersOperand>,
        context: WordContext,
    ) -> RendersReading {
        let called = matches!(self.bytes.get(operand_start), Some(b'('));
        if sign == RendersSign::One {
            // `renders(x)` in braces is a call, and one with a body or a type after it is a method.
            // After any other token it can be a type.
            let before = &self.bytes[..context.previous_end];
            let method = (before.ends_with(b",") || before.ends_with(b"*"))
                && operand
                    .and_then(|operand| self.skip_space(operand.end).ok())
                    .is_some_and(|at| matches!(self.bytes.get(at), Some(b'{' | b':')));
            return operator_if(!called || context.previous_end != context.region_start && !method);
        }
        let follow =
            operand.and_then(|operand| Some((operand.end, self.skip_space(operand.end).ok()?)));
        if sign == RendersSign::Optional
            && let Some((extends_end, depth)) = scan.extends
            && depth == context.depth
        {
            match self.extends_position(extends_end, index) {
                // Right after a condition's `extends`, the `?` is the condition's. A type
                // parameter's `extends` has no condition.
                ExtendsPosition::Operand => {
                    let constraint = self.extends_constrains_a_type_parameter(extends_end)
                        && !follow
                            .is_some_and(|(_, at)| matches!(self.bytes.get(at), Some(b':' | b'?')));
                    return if constraint {
                        RendersReading::Operator
                    } else {
                        RendersReading::Condition
                    };
                }
                ExtendsPosition::Past => return RendersReading::Operator,
                ExtendsPosition::Elsewhere => {}
            }
        }
        let asserted = scan.asserts.is_some_and(|(start, depth)| {
            depth == context.depth && self.assertion_end(start).is_some_and(|end| end > index)
        });
        operator_if(
            asserted
                || self.only_a_type_follows(context.previous_end)
                || follow
                    .is_some_and(|(operand_end, at)| self.type_can_end_before(operand_end, at)),
        )
    }

    /// Whether the token at `at` can follow a type that ends at `end`, and doesn't rather carry on
    /// an expression.
    fn type_can_end_before(&self, end: usize, at: usize) -> bool {
        let Some(&byte) = self.bytes.get(at) else {
            return true;
        };
        let next = self.bytes.get(at + 1).copied();
        match byte {
            b',' | b';' | b')' | b']' | b'}' | b'>' | b'{' | b'@' => true,
            b'=' => next != Some(b'='),
            b'|' | b'&' => next != Some(byte),
            b':' => false,
            _ => {
                self.breaks_line(end, at)
                    || self.word_at(at).is_some_and(|word| !matches!(word, b"in" | b"instanceof"))
            }
        }
    }

    /// Where the token at `target` sits relative to the `extends` that ends at `index`, which is at
    /// the same delimiter depth.
    fn extends_position(&self, mut index: usize, target: usize) -> ExtendsPosition {
        let mut angles = 0_u32;
        let mut position = ExtendsPosition::Operand;
        while let Ok(at) = self.skip_space(index) {
            if at >= target {
                return if at == target && angles == 0 {
                    position
                } else {
                    ExtendsPosition::Elsewhere
                };
            }
            let byte = self.bytes[at];
            index = match byte {
                b'\'' | b'"' => match self.skip_quote(at, byte) {
                    Ok(end) => end,
                    Err(_) => break,
                },
                b'`' => match self.skip_template_raw(at, self.bytes.len()) {
                    Ok(end) => end,
                    Err(_) => break,
                },
                b'(' | b'[' | b'{' => match self.bracket_group_end(at) {
                    Some(end) => end,
                    None => break,
                },
                b'<' => {
                    angles += 1;
                    at + 1
                }
                b'>' => {
                    let Some(outer) = angles.checked_sub(1) else { break };
                    angles = outer;
                    at + 1
                }
                b'=' if self.bytes.get(at + 1) == Some(&b'>') => {
                    if angles == 0 {
                        position = ExtendsPosition::Past;
                    }
                    at + 2
                }
                b'?' if angles == 0 => {
                    position = ExtendsPosition::Past;
                    at + 1
                }
                b':' if angles == 0 && matches!(position, ExtendsPosition::Past) => at + 1,
                b',' | b';' | b'=' | b':' if angles == 0 => break,
                _ if self.identifier_start_width(at).is_some() => self.skip_identifier(at),
                _ => at + 1,
            };
        }
        ExtendsPosition::Elsewhere
    }

    /// Whether the `extends` ending at `end` can be a type parameter's: `<T extends`, `, T
    /// extends`, with any modifiers.
    fn extends_constrains_a_type_parameter(&self, end: usize) -> bool {
        let mut end = end - b"extends".len();
        let mut names = 0;
        loop {
            end = self.trivia_start(end);
            let word = self.word_before(end);
            if word.is_empty() {
                return names > 0 && end > 0 && matches!(self.bytes[end - 1], b'<' | b',');
            }
            if names > 0 && !matches!(word, b"const" | b"in" | b"out") {
                return false;
            }
            names += 1;
            end -= word.len();
        }
    }

    /// The end of the last byte before `end` that isn't whitespace.
    fn trivia_start(&self, mut end: usize) -> usize {
        loop {
            let ascii = end > 0 && trivia_whitespace_len(self.bytes, end - 1) == 1;
            let space = (2..=3)
                .find(|&width| end >= width && unicode_space_len(self.bytes, end - width) == width);
            match space {
                Some(width) => end -= width,
                None if ascii => end -= 1,
                None => return end,
            }
        }
    }

    /// Reads the type after `renders`, up to the operators that bind less tightly than it does.
    fn renders_operand(&self, start: usize) -> Option<RendersOperand> {
        let byte = *self.bytes.get(start)?;
        let mut operand = match byte {
            b'(' => {
                let end = self.bracket_group_end(start)?;
                RendersOperand { end, valid: self.renders_group_is_valid(start + 1, end - 1) }
            }
            b'\'' | b'"' => {
                let end = self.skip_quote(start, byte).ok()?;
                let written = String::from_utf8_lossy(&self.bytes[start..end]);
                RendersOperand { end, valid: authored_name(&written) == "svg" }
            }
            b'{' | b'[' => RendersOperand { end: self.bracket_group_end(start)?, valid: false },
            b'`' => RendersOperand {
                end: self.skip_template_raw(start, self.bytes.len()).ok()?,
                valid: false,
            },
            b'0'..=b'9' => RendersOperand { end: self.skip_number(start), valid: false },
            _ => {
                self.identifier_start_width(start)?;
                self.named_renders_operand(start)?
            }
        };
        while let Some(next) = self.skip_inline_trivia(operand.end)
            && self.bytes.get(next) == Some(&b'[')
        {
            operand = RendersOperand { end: self.bracket_group_end(next)?, valid: false };
        }
        Some(operand)
    }

    /// Reads a type that starts with a word: a type's name with its type arguments, a keyword
    /// type, or a type operator and its operand.
    fn named_renders_operand(&self, start: usize) -> Option<RendersOperand> {
        let mut end = self.escaped_word_end(start);
        let word = &self.bytes[start..end];
        let mut valid = true;
        match word {
            b"keyof" | b"readonly" | b"unique" | b"infer" => {
                let operand = self.renders_operand(self.skip_space(end).ok()?)?;
                return Some(RendersOperand { end: operand.end, valid: false });
            }
            b"renders" => {
                if let Some((_, nested)) = self.renders_operator_at(end, false) {
                    let operand = self.renders_operand(nested)?;
                    return Some(RendersOperand { end: operand.end, valid: false });
                }
            }
            b"this" => return Some(RendersOperand { end, valid: false }),
            b"typeof" => {
                let name = self.skip_space(end).ok()?;
                self.identifier_start_width(name)?;
                end = self.escaped_word_end(name);
                valid = false;
            }
            b"import" => {
                end = self.bracket_group_end(self.skip_space(end).ok()?)?;
                valid = false;
            }
            _ => {}
        }
        let mut qualified = false;
        while let Ok(dot) = self.skip_space(end)
            && self.bytes.get(dot) == Some(&b'.')
            && let Ok(name) = self.skip_space(dot + 1)
            && self.identifier_start_width(name).is_some()
        {
            end = self.escaped_word_end(name);
            qualified = true;
        }
        if !qualified && KEYWORD_TYPES.contains(&word) {
            return Some(RendersOperand { end, valid: false });
        }
        if let Some(open) = self.skip_inline_trivia(end)
            && self.bytes.get(open) == Some(&b'<')
        {
            return Some(RendersOperand { end: self.type_list_end(open + 1)?, valid: false });
        }
        Some(RendersOperand { end, valid })
    }

    /// Whether the parenthesized types from `start` to `end` are operands of `renders`, alone or in
    /// a union.
    fn renders_group_is_valid(&self, start: usize, end: usize) -> bool {
        let Ok(mut index) = self.skip_space(start) else {
            return false;
        };
        if self.bytes.get(index) == Some(&b'|') {
            index += 1;
        }
        loop {
            let Some(operand) =
                self.skip_space(index).ok().and_then(|start| self.renders_operand(start))
            else {
                return false;
            };
            if !operand.valid {
                return false;
            }
            match self.skip_space(operand.end) {
                Ok(next) if next == end => return true,
                Ok(next) if self.bytes.get(next) == Some(&b'|') => index = next + 1,
                _ => return false,
            }
        }
    }

    /// Records each `renders` in a type list that the scan otherwise steps over, such as the type
    /// arguments of an element.
    pub(super) fn scan_skipped_types(
        &mut self,
        start: usize,
        end: usize,
    ) -> Result<(), ProjectionError> {
        if !self.component_syntax {
            return Ok(());
        }
        let mut scan = ComponentScan::default();
        let mut index = start;
        let mut previous_end = start;
        while index < end {
            index = self.skip_space(index)?;
            if index >= end {
                break;
            }
            let byte = self.bytes[index];
            let token_end = match byte {
                b'\'' | b'"' => self.skip_quote(index, byte)?,
                b'`' => self.skip_template_raw(index, self.bytes.len())?,
                _ if self.identifier_start_width(index).is_some() => {
                    let word_end = self.skip_identifier(index);
                    match &self.bytes[index..word_end] {
                        b"extends" => scan.extends = Some((word_end, 0)),
                        b"renders" => {
                            let context = WordContext {
                                previous_end,
                                region_start: usize::MAX,
                                statements: false,
                                depth: 0,
                            };
                            self.scan_renders_word(&scan, index, word_end, context)?;
                        }
                        _ => {}
                    }
                    word_end
                }
                _ => index + 1,
            };
            index = token_end;
            previous_end = token_end;
        }
        Ok(())
    }

    /// Where the source first uses `component` or `renders` as more than a name, for a projection
    /// that can write neither, as far as the tokens tell.
    ///
    /// Such a projection copies a `renders` that may be a name, because a parse can tell. Only for
    /// one in an expression's type arguments it can't: TSX reads `f<renders (A)>(b)` as two
    /// comparisons.
    pub(crate) fn first_component_syntax(
        &self,
        components: &ComponentSyntax,
    ) -> Option<(u32, &'static str)> {
        let declaration = components
            .declarations
            .iter()
            .map(|declaration| declaration.keyword)
            .chain(components.errors.iter().map(|error| error.span.start))
            .min();
        let operators = components.renders.iter().filter(|renders| renders.reading.is_operator());
        let operators = operators.collect::<Vec<_>>();
        let last = operators.last().map_or(0, |renders| renders.word as usize);
        let argument = (0..last)
            .filter(|&start| self.bytes[start] == b'<')
            .filter_map(|start| {
                let arguments = start..self.typed_list_end(start, false)?;
                operators
                    .iter()
                    .map(|renders| renders.word)
                    .find(|&at| arguments.contains(&(at as usize)))
            })
            .min();
        let certain = operators.iter().find(|renders| renders.certain).map(|renders| renders.word);
        match (declaration, certain.into_iter().chain(argument).min()) {
            (Some(at), other) if other.is_none_or(|other| at < other) => {
                Some((at, "`component` declaration"))
            }
            (_, at) => Some((at?, "`renders` type")),
        }
    }

    fn push_component_edit(
        &mut self,
        kind: ComponentEditKind,
        start: usize,
        end: usize,
    ) -> Result<(), ProjectionError> {
        self.components
            .edits
            .push(ComponentEdit { span: ByteSpan::new(to_u32(start)?, to_u32(end)?), kind });
        Ok(())
    }

    fn push_component_error(
        &mut self,
        kind: ComponentErrorKind,
        start: usize,
        end: usize,
        read_to: usize,
        parameter: Option<u32>,
    ) -> Result<(), ProjectionError> {
        self.components.errors.push(ComponentError {
            kind,
            span: ByteSpan::new(to_u32(start)?, to_u32(end)?),
            read_to: to_u32(read_to)?,
            parameter,
        });
        Ok(())
    }

    /// Records that core's parser stops at the token at `index`, after the one that ends at
    /// `previous_end`.
    fn push_unexpected_token(
        &mut self,
        index: usize,
        previous_end: usize,
        parameter: Option<u32>,
    ) -> Result<(), ProjectionError> {
        let end = match self.bytes.get(index) {
            Some(b'0'..=b'9') => self.skip_number(index),
            Some(&quote @ (b'\'' | b'"')) => self.skip_quote(index, quote).unwrap_or(index + 1),
            Some(_) if self.identifier_start_width(index).is_some() => self.escaped_word_end(index),
            Some(b'=') if self.bytes.get(index + 1) == Some(&b'>') => index + 2,
            Some(_) => index + 1,
            None => index,
        };
        self.push_component_error(
            ComponentErrorKind::UnexpectedToken,
            index,
            end,
            previous_end,
            parameter,
        )
    }
}
