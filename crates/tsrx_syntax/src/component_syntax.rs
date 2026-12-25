//! What the parser scanner records about `component` declarations and `renders` types, and the
//! messages `@tsrx/core`'s parser reports for them.
//!
//! Neither has a TSX spelling, so every projection writes a function declaration and a `keyof`
//! type in their place, one [`ComponentEdit`] at a time, and the parser turns the parsed nodes back
//! into the authored ones. A file without either word leaves every table here empty.

use crate::{model::ByteSpan, trivia::next_token};

/// The operator of a render type: `renders`, `renders?`, or `renders*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RendersSign {
    One,
    Optional,
    Many,
}

impl RendersSign {
    /// The operator as authored, which is also the tree's `operator`.
    #[must_use]
    pub const fn operator(self) -> &'static str {
        match self {
            Self::One => "renders",
            Self::Optional => "renders?",
            Self::Many => "renders*",
        }
    }

    pub(crate) const fn authored_len(self) -> usize {
        self.operator().len()
    }
}

/// One `component Name(…) renders T { … }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComponentDeclaration {
    /// The authored `component`, where the declaration starts.
    pub keyword: u32,
    pub name: ByteSpan,
    /// The parameters with their parentheses, once a parse has settled the source.
    pub parameters: ByteSpan,
    /// The body with its braces, once a parse has settled the source. For `@{ … }`, it starts at
    /// the `{`.
    pub body: ByteSpan,
}

/// How one parameter of a component binds its prop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentParameterKind {
    /// `name: Type`, bound to a variable of the prop's name.
    Shorthand,
    /// `name as local: Type`.
    Renamed,
    /// `...rest: Type`.
    Rest,
}

/// Where a function's parameter has another layout than a component's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ParameterLayout {
    /// Both have the same layout.
    #[default]
    Same,
    /// The only parameter, with an object type that a function's parentheses would hug.
    LoneObjectType,
    /// A pattern in another pattern, which goes on lines of its own except in a function.
    NestedPattern,
}

/// One parameter of a component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComponentParameter {
    /// The declaration's index in [`ComponentSyntax::declarations`].
    pub component: u32,
    pub kind: ComponentParameterKind,
    /// The authored prop name, an identifier or a string; the `...` of a rest parameter.
    pub name: ByteSpan,
    /// Where the binding starts, with the `...` of a rest parameter.
    pub local: u32,
    /// The end of the `?` after the binding. TSX rejects one with a default or before a required
    /// parameter, and a prop can have both, so the projections leave it out.
    pub optional_end: Option<u32>,
    pub binding: ParameterBinding,
}

/// What a parse says about a parameter. The scan leaves it empty.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ParameterBinding {
    /// Where the identifier or pattern ends.
    pub end: u32,
    /// The type with its `:`.
    pub annotation: ByteSpan,
    pub layout: ParameterLayout,
}

/// What the scan reads a `renders` as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RendersReading {
    /// A name, where a type's name would be read as the operator.
    Name,
    /// A type's name right after a condition's `extends`, where the `?` is the condition's.
    Condition,
    Operator,
    /// The operator of a component's own clause, where the word can't be a name.
    Clause,
}

impl RendersReading {
    #[must_use]
    pub const fn is_operator(self) -> bool {
        matches!(self, Self::Operator | Self::Clause)
    }
}

/// One `renders` that can be read as a type operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RendersOperator {
    /// The authored `renders`.
    pub word: u32,
    pub sign: RendersSign,
    pub reading: RendersReading,
    /// Whether the tokens around the word leave no other reading than the operator.
    pub certain: bool,
    /// The authored type after the operator, as far as the scan can tell.
    pub operand: ByteSpan,
    /// Whether the operand can follow `renders`, as far as the scan can tell.
    pub valid: bool,
    /// The end of the token after the operand, or of the operand's first one where the scan can't
    /// tell. A parse error up to here can come from reading the word the wrong way.
    pub doubtful_end: u32,
    /// Whether it is, alone or in a union, what a condition's or an `infer`'s `extends` takes,
    /// where a `?` without parentheses is the condition's. The scan leaves it unset.
    pub in_condition: bool,
}

/// What every projection writes in place of an authored span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentEditKind {
    /// `component`, as `function`.
    Keyword,
    /// The `renders` of a component's clause, as a return type's `: keyof`.
    Clause,
    /// Any other `renders`, as `keyof`.
    Operator,
    /// A prop's name and its `as`, or a `?` before a default, as nothing.
    Omitted,
}

impl ComponentEditKind {
    pub(crate) const fn projected(self) -> &'static str {
        match self {
            Self::Keyword => "function",
            Self::Clause => ": keyof ",
            Self::Operator => "keyof ",
            Self::Omitted => "",
        }
    }

    /// The length of the text the projections write.
    #[must_use]
    pub const fn projected_len(self) -> u32 {
        #[expect(clippy::cast_possible_truncation, reason = "each text is a few bytes long")]
        let length = self.projected().len() as u32;
        length
    }

    /// Where the `keyof` of a render type is in the text the projections write.
    #[must_use]
    pub const fn operator_offset(self) -> Option<u32> {
        match self {
            Self::Clause => Some(2),
            Self::Operator => Some(0),
            Self::Keyword | Self::Omitted => None,
        }
    }
}

/// One authored span a projection replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComponentEdit {
    pub span: ByteSpan,
    pub kind: ComponentEditKind,
}

/// The errors `@tsrx/core`'s parser reports in a `component` header or a `renders` type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentErrorKind {
    Name,
    Modifier,
    ReturnType,
    ParameterPattern,
    ParameterName,
    ParameterType,
    DuplicateProp,
    OptionalPattern,
    RendersOperand,
    MissingRendersOperand,
    RendersUnion,
    UnexpectedToken,
}

/// One error the scan found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComponentError {
    pub kind: ComponentErrorKind,
    pub span: ByteSpan,
    /// How far core's parser has read when it reports this. Its errors come in this order.
    pub read_to: u32,
    /// The parameter the error is about, as an index in [`ComponentSyntax::parameters`].
    pub parameter: Option<u32>,
}

impl ComponentErrorKind {
    /// Whether core's parser stops at the error. It records the others and reads on.
    #[must_use]
    pub const fn is_fatal(self) -> bool {
        !matches!(
            self,
            Self::Name
                | Self::ParameterType
                | Self::DuplicateProp
                | Self::OptionalPattern
                | Self::RendersOperand
        )
    }

    /// The diagnostic code, as its scope and number.
    #[must_use]
    pub const fn code(self) -> (&'static str, &'static str) {
        match self {
            Self::Name | Self::Modifier | Self::ReturnType => ("TSRX", "4004"),
            Self::ParameterPattern
            | Self::ParameterName
            | Self::ParameterType
            | Self::DuplicateProp => ("TSRX", "4005"),
            Self::RendersOperand | Self::MissingRendersOperand | Self::RendersUnion => {
                ("TSRX", "4006")
            }
            Self::OptionalPattern => ("TS", "2463"),
            Self::UnexpectedToken => ("TS", "1012"),
        }
    }
}

/// The message of [`ComponentErrorKind::OptionalPattern`], which has a TypeScript code.
pub const OPTIONAL_PATTERN_MESSAGE: &str =
    "A binding pattern parameter cannot be optional in an implementation signature.";

impl ComponentError {
    /// `@tsrx/core`'s message.
    #[must_use]
    pub fn message(self, source: &str) -> String {
        let written =
            source.get(self.span.start as usize..self.span.end as usize).unwrap_or_default();
        match self.kind {
            ComponentErrorKind::Name => format!(
                "A component's name starts with a capital letter, and '{}' doesn't.",
                authored_name(written)
            ),
            ComponentErrorKind::Modifier => {
                format!("'{written}' can't be used on a component.")
            }
            ComponentErrorKind::ReturnType => "A component has no return type. To say what it renders, write 'renders Header' after its parameters, without a colon.".to_string(),
            ComponentErrorKind::ParameterPattern => "Each parameter of a component is one prop. Write 'title: string' for a 'title' prop, or 'range as { min, max }: Range' to destructure one.".to_string(),
            ComponentErrorKind::ParameterName => format!(
                "'{}' can't be a variable's name. Name the variable with 'as': {written} as name.",
                authored_name(written)
            ),
            ComponentErrorKind::ParameterType => {
                "A component parameter needs a type.".to_string()
            }
            ComponentErrorKind::DuplicateProp => format!(
                "The component already has a prop named '{}'.",
                authored_name(written)
            ),
            ComponentErrorKind::OptionalPattern => OPTIONAL_PATTERN_MESSAGE.to_string(),
            ComponentErrorKind::RendersOperand | ComponentErrorKind::MissingRendersOperand => {
                "'renders' takes a component's name, a type parameter, 'svg', or a union of these in parentheses.".to_string()
            }
            ComponentErrorKind::RendersUnion => {
                "A union after 'renders' needs parentheses: renders (Header | Banner).".to_string()
            }
            ComponentErrorKind::UnexpectedToken => "Unexpected token".to_string(),
        }
    }
}

/// Everything the scan records about `component` declarations and `renders` types.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComponentSyntax {
    /// In source order.
    pub declarations: Vec<ComponentDeclaration>,
    /// In source order.
    pub parameters: Vec<ComponentParameter>,
    /// Every `renders` a type operator can start at, in source order.
    pub renders: Vec<RendersOperator>,
    /// In source order, without overlaps.
    pub edits: Vec<ComponentEdit>,
    /// Where a `renders` operand names a type parameter, in source order, once a parse has settled
    /// the source.
    pub type_parameters: Vec<u32>,
    /// In the order the scan found them; [`Self::errors_in_reading_order`] sorts them.
    pub errors: Vec<ComponentError>,
    /// Whether a parse agrees with every reading and found no error, which the projections for the
    /// linter and the formatter rely on.
    pub settled: bool,
}

/// The table lengths a speculative scan goes back to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ComponentSyntaxMark {
    declarations: usize,
    parameters: usize,
    renders: usize,
    edits: usize,
    errors: usize,
}

impl ComponentSyntax {
    /// Whether the source has neither a `component` nor a `renders` that can be more than a name.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.declarations.is_empty() && self.renders.is_empty() && self.errors.is_empty()
    }

    pub(crate) const fn mark(&self) -> ComponentSyntaxMark {
        ComponentSyntaxMark {
            declarations: self.declarations.len(),
            parameters: self.parameters.len(),
            renders: self.renders.len(),
            edits: self.edits.len(),
            errors: self.errors.len(),
        }
    }

    pub(crate) fn truncate(&mut self, mark: ComponentSyntaxMark) {
        self.declarations.truncate(mark.declarations);
        self.parameters.truncate(mark.parameters);
        self.renders.truncate(mark.renders);
        self.edits.truncate(mark.edits);
        self.errors.truncate(mark.errors);
    }

    /// The errors that `keep` accepts, as core's parser meets them. The first one it stops at is
    /// the last.
    #[must_use]
    pub fn errors_in_reading_order(
        &self,
        keep: impl Fn(&ComponentError) -> bool,
    ) -> Vec<ComponentError> {
        let mut errors = self.errors.clone();
        errors.extend(
            self.renders
                .iter()
                .filter(|renders| renders.reading.is_operator() && !renders.valid)
                .map(|renders| ComponentError {
                    kind: ComponentErrorKind::RendersOperand,
                    span: renders.operand,
                    read_to: renders.operand.end,
                    parameter: None,
                }),
        );
        errors.retain(keep);
        // Core reads a nested render type before the one around it.
        errors.sort_by_key(|error| {
            (error.read_to, error.kind.is_fatal(), std::cmp::Reverse(error.span.start))
        });
        if let Some(fatal) = errors.iter().position(|error| error.kind.is_fatal()) {
            errors.truncate(fatal + 1);
        }
        errors
    }

    fn outline<'a>(&self, source: &'a str) -> Outline<'a> {
        let text =
            |span: ByteSpan| source.get(span.start as usize..span.end as usize).unwrap_or_default();
        Outline {
            declarations: self.declarations.iter().map(|component| text(component.name)).collect(),
            parameters: self
                .parameters
                .iter()
                .map(|parameter| {
                    let name = authored_name(text(parameter.name));
                    (parameter.component, parameter.kind, name, parameter.optional_end.is_some())
                })
                .collect(),
            renders: self
                .renders
                .iter()
                .filter(|renders| renders.reading.is_operator())
                .map(|renders| {
                    let operand = text(renders.operand);
                    let names = operand_names(operand);
                    let names =
                        names.into_iter().map(|(start, end)| authored_name(&operand[start..end]));
                    (renders.sign, renders.reading == RendersReading::Clause, names.collect())
                })
                .collect(),
        }
    }

    /// The errors of a source that parses. `parameters` says which of [`Self::parameters`] the tree
    /// has.
    ///
    /// Errors about the others are left out, and so are those about a token after a parameter that
    /// the parser read past. The scan lost track of the header there.
    #[must_use]
    pub fn errors_in_tree(&self, parameters: &[bool]) -> Vec<ComponentError> {
        self.errors_in_reading_order(|error| {
            error.parameter.is_none_or(|parameter| {
                error.kind != ComponentErrorKind::UnexpectedToken
                    && parameters.get(parameter as usize).copied().unwrap_or_default()
            })
        })
    }

    /// The errors core's parser reports before `at`, where the parse of a source stopped.
    ///
    /// Without a tree, nothing says whether a doubtful `renders` is an operator, so what follows
    /// one isn't reported: it may be the argument of a call.
    #[must_use]
    pub fn errors_before(&self, at: u32) -> Vec<ComponentError> {
        let doubtful = |error: &ComponentError| {
            error.kind == ComponentErrorKind::RendersOperand
                && self
                    .renders
                    .iter()
                    .any(|renders| !renders.certain && renders.operand.start == error.span.start)
        };
        self.errors_in_reading_order(|error| error.read_to <= at && !doubtful(error))
    }
}

/// Whether two settled sources declare the same components and have the same render types, in
/// the same order.
#[must_use]
pub fn same_component_syntax(
    (left, left_source): (&ComponentSyntax, &str),
    (right, right_source): (&ComponentSyntax, &str),
) -> bool {
    left.outline(left_source) == right.outline(right_source)
}

/// What of a source's component syntax its formatting can't change.
#[derive(Debug, PartialEq, Eq)]
struct Outline<'a> {
    declarations: Vec<&'a str>,
    parameters: Vec<(u32, ComponentParameterKind, String, bool)>,
    renders: Vec<(RendersSign, bool, Vec<String>)>,
}

/// Where each token of a valid `renders` operand is in its text.
fn operand_tokens(text: &str) -> Vec<(usize, usize)> {
    let mut tokens = Vec::new();
    let mut at = next_token(text, 0);
    while let Some(first) = text[at..].chars().next() {
        let rest = &text[at..];
        let length = match first {
            '(' | ')' | '|' | '.' => 1,
            '\'' | '"' => rest[1..].find(first).map_or(rest.len(), |end| end + 2),
            _ => rest
                .find(|next: char| {
                    next.is_whitespace() || matches!(next, '(' | ')' | '|' | '.' | '/' | '\u{feff}')
                })
                .unwrap_or(rest.len())
                .max(first.len_utf8()),
        };
        tokens.push((at, at + length));
        at = next_token(text, at + length);
    }
    tokens
}

/// Where each name and string of a valid `renders` operand is in its text. Of a qualified name,
/// only the first part counts.
pub(crate) fn operand_names(text: &str) -> Vec<(usize, usize)> {
    let mut names = operand_tokens(text);
    let mut qualified = false;
    names.retain(|&(start, end)| {
        let token = &text[start..end];
        let is_name = !matches!(token, "(" | ")" | "|" | ".") && !qualified;
        qualified = token == ".";
        is_name
    });
    names
}

/// A valid `renders` operand on one line, without comments, for a message.
pub(crate) fn operand_label(text: &str) -> String {
    operand_tokens(text)
        .into_iter()
        .map(|(start, end)| match &text[start..end] {
            "|" => " | ".to_owned(),
            token => token.replace('"', "'"),
        })
        .collect()
}

/// The value of an authored identifier or string literal.
#[must_use]
pub fn authored_name(written: &str) -> String {
    let quoted = written.starts_with(['\'', '"']) && written.len() >= 2;
    let body = if quoted { &written[1..written.len() - 1] } else { written };
    if !body.contains('\\') {
        return body.to_string();
    }
    let mut value = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find('\\') {
        value.push_str(&rest[..at]);
        rest = unescape(&rest[at + 1..], &mut value);
    }
    value.push_str(rest);
    value
}

/// Decodes the escape that starts `escape`, without its `\`, and returns what follows it.
fn unescape<'a>(escape: &'a str, value: &mut String) -> &'a str {
    let mut characters = escape.chars();
    let Some(first) = characters.next() else {
        return "";
    };
    let after = characters.as_str();
    match first {
        'n' => value.push('\n'),
        't' => value.push('\t'),
        'r' => value.push('\r'),
        'b' => value.push('\u{8}'),
        'f' => value.push('\u{c}'),
        'v' => value.push('\u{b}'),
        '0' if !after.starts_with(|next: char| next.is_ascii_digit()) => value.push('\0'),
        '\r' => return after.strip_prefix('\n').unwrap_or(after),
        '\n' | '\u{2028}' | '\u{2029}' => {}
        'x' | 'u' => {
            let (digits, following) = match after.strip_prefix('{').filter(|_| first == 'u') {
                Some(braced) => braced.split_once('}').unwrap_or((braced, "")),
                None => {
                    after.split_at_checked(if first == 'x' { 2 } else { 4 }).unwrap_or((after, ""))
                }
            };
            value.push(
                u32::from_str_radix(digits, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .unwrap_or(char::REPLACEMENT_CHARACTER),
            );
            return following;
        }
        other => value.push(other),
    }
    after
}

#[cfg(test)]
mod tests {
    use super::{authored_name, operand_label, operand_names};

    #[test]
    fn authored_names_decode_strings_and_identifiers() {
        for (written, value) in [
            ("title", "title"),
            ("'aria-label'", "aria-label"),
            (r"'a\'b'", "a'b"),
            (r"'\x41\u0042\u{43}'", "ABC"),
            (r"t\u0069tle", "title"),
            ("\"\"", ""),
        ] {
            assert_eq!(authored_name(written), value, "{written}");
        }
    }

    #[test]
    fn the_label_of_an_operand_is_on_one_line() {
        for (operand, label) in
            [("Header", "Header"), ("( A |// a\n B . C|\"svg\" )", "(A | B.C | 'svg')")]
        {
            assert_eq!(operand_label(operand), label);
        }
    }

    #[test]
    fn the_names_of_an_operand_leave_out_the_rest_of_a_qualified_one() {
        let read = |text: &'static str| {
            operand_names(text)
                .into_iter()
                .map(|(start, end)| &text[start..end])
                .collect::<Vec<_>>()
        };
        assert_eq!(read("Card"), ["Card"]);
        assert_eq!(read("( // a\n | A.B.C | 'svg' /* b */ | D)"), ["A", "'svg'", "D"]);
    }
}
