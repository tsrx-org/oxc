//! Skipping the JavaScript token forms whose interiors must not be searched for TSRX syntax:
//! strings, templates, regexes, comments, numbers, and identifiers.

use crate::diagnostics::{ProjectionError, to_u32};

use super::Scanner;
use super::surrogates::OpaqueSurrogateContext;

/// Width in UTF-8 bytes of an ECMAScript line terminator at this offset.
pub(super) fn line_terminator_len(bytes: &[u8], index: usize) -> usize {
    match bytes.get(index) {
        Some(b'\n' | b'\r') => 1,
        Some(0xe2) if matches!(bytes.get(index..index + 3), Some([0xe2, 0x80, 0xa8 | 0xa9])) => 3,
        _ => 0,
    }
}

pub(super) fn trivia_whitespace_len(bytes: &[u8], index: usize) -> usize {
    if bytes.get(index).is_some_and(u8::is_ascii_whitespace) {
        1
    } else {
        line_terminator_len(bytes, index)
    }
}

/// Width in UTF-8 bytes of a space at this offset that isn't ASCII, or of a byte order mark.
pub(super) fn unicode_space_len(bytes: &[u8], index: usize) -> usize {
    match bytes[index..] {
        [0xc2, 0xa0, ..] => 2,
        [0xe1, 0x9a, 0x80, ..]
        | [0xe2, 0x80, 0x80..=0x8a | 0xaf, ..]
        | [0xe2, 0x81, 0x9f, ..]
        | [0xe3, 0x80, 0x80, ..]
        | [0xef, 0xbb, 0xbf, ..] => 3,
        _ => 0,
    }
}

impl Scanner<'_> {
    pub(super) fn scan_template(&mut self, start: usize) -> Result<usize, ProjectionError> {
        let mut index = start + 1;
        let mut raw_start = index;
        let mut escaped = false;
        while index < self.bytes.len() {
            let byte = self.bytes[index];
            if escaped {
                escaped = false;
                index += 1;
            } else if byte == b'\\' {
                escaped = true;
                index += 1;
            } else if byte == b'`' {
                self.mark_surrogates(raw_start, index, OpaqueSurrogateContext::TemplateRaw);
                return Ok(index + 1);
            } else if byte == b'$' && self.bytes.get(index + 1) == Some(&b'{') {
                self.mark_surrogates(raw_start, index, OpaqueSurrogateContext::TemplateRaw);
                index = self.scan_expression_region(index + 2, Some(b'}'))?;
                raw_start = index;
            } else {
                index += 1;
            }
        }
        Err(ProjectionError::UnterminatedSyntax {
            offset: to_u32(start)?,
            construct: "template literal",
        })
    }

    pub(super) fn skip_template_raw(
        &self,
        start: usize,
        end: usize,
    ) -> Result<usize, ProjectionError> {
        let mut index = start + 1;
        let mut raw_start = index;
        let mut escaped = false;
        let mut braces = 0usize;
        while index < end {
            let byte = self.bytes[index];
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'`' && braces == 0 {
                self.mark_surrogates(raw_start, index, OpaqueSurrogateContext::TemplateRaw);
                return Ok(index + 1);
            } else if byte == b'$' && self.bytes.get(index + 1) == Some(&b'{') {
                if braces == 0 {
                    self.mark_surrogates(raw_start, index, OpaqueSurrogateContext::TemplateRaw);
                }
                braces += 1;
                index += 1;
            } else if byte == b'}' && braces > 0 {
                braces -= 1;
                if braces == 0 {
                    raw_start = index + 1;
                }
            }
            index += 1;
        }
        Err(ProjectionError::UnterminatedSyntax {
            offset: to_u32(start)?,
            construct: "template literal",
        })
    }

    pub(super) fn skip_quote(&self, start: usize, quote: u8) -> Result<usize, ProjectionError> {
        let mut index = start + 1;
        let mut escaped = false;
        while index < self.bytes.len() {
            let byte = self.bytes[index];
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == quote {
                self.mark_surrogates(start + 1, index, OpaqueSurrogateContext::QuotedString);
                return Ok(index + 1);
            } else if matches!(byte, b'\n' | b'\r') {
                break;
            }
            index += 1;
        }
        Err(ProjectionError::UnterminatedSyntax {
            offset: to_u32(start)?,
            construct: "quoted string",
        })
    }

    /// JSX quoted attribute values may contain literal line terminators. JavaScript strings may
    /// not, so keep this separate from `skip_quote` rather than weakening the ordinary lexical
    /// boundary used everywhere else in the scanner.
    pub(super) fn skip_jsx_quote(&self, start: usize, quote: u8) -> Result<usize, ProjectionError> {
        let mut index = start + 1;
        let mut escaped = false;
        while index < self.bytes.len() {
            let byte = self.bytes[index];
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == quote {
                self.mark_surrogates(start + 1, index, OpaqueSurrogateContext::QuotedString);
                return Ok(index + 1);
            }
            index += 1;
        }
        Err(ProjectionError::UnterminatedSyntax {
            offset: to_u32(start)?,
            construct: "quoted JSX attribute",
        })
    }

    pub(super) fn skip_regex(&self, start: usize) -> Result<usize, ProjectionError> {
        let mut index = start + 1;
        let mut escaped = false;
        let mut in_class = false;
        while index < self.bytes.len() {
            let byte = self.bytes[index];
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'[' {
                in_class = true;
            } else if byte == b']' {
                in_class = false;
            } else if byte == b'/' && !in_class {
                self.mark_surrogates(start + 1, index, OpaqueSurrogateContext::RegexBody);
                index += 1;
                while let Some(width) = self.identifier_continue_width(index) {
                    index += width;
                }
                return Ok(index);
            } else if line_terminator_len(self.bytes, index) != 0 {
                // Unlike string literals, a regex body takes no U+2028 or U+2029 either.
                break;
            }
            index += 1;
        }
        Err(ProjectionError::UnterminatedSyntax {
            offset: to_u32(start)?,
            construct: "regular expression literal",
        })
    }

    pub(super) fn skip_number(&self, mut index: usize) -> usize {
        while self
            .bytes
            .get(index)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.'))
        {
            index += 1;
        }
        index
    }

    /// Returns true for TypeScript type arguments and generic-arrow parameter lists that begin
    /// where an expression could otherwise begin with JSX. This is deliberately a narrow
    /// disambiguation: ordinary JSX remains committed by `committed_jsx_opening`, while the forms
    /// TypeScript requires to disambiguate generic arrows (`extends`, a default, or a trailing
    /// comma) are left for OXC.
    pub(super) fn looks_like_typescript_type_parameters(&self, start: usize) -> bool {
        if start > 0
            && self.bytes.get(start - 1).is_some_and(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$' | b']' | b')')
            })
        {
            return true;
        }

        let name_start = start + 1;
        if self.identifier_start_width(name_start).is_none() {
            return false;
        }
        let name_end = self.skip_identifier(name_start);
        let marker = self.skip_ascii_whitespace(name_end, self.bytes.len());
        if !matches!(self.bytes.get(marker), Some(b',' | b'='))
            && !self.bare_keyword_at(marker, b"extends")
        {
            return false;
        }

        self.type_list_end(name_end).is_some_and(|end| {
            self.skip_trivia(end).is_ok_and(|next| self.bytes.get(next) == Some(&b'('))
        })
    }

    /// True when the `<` at `start` opens the type parameters of a call signature, construct
    /// signature, or function type: `<P>(props: P): void` or `<P>(props: P) => void`. TSX reads
    /// the same bytes as an element in expression position, and only a parser that knows it is in
    /// a type can tell them apart, so the caller asks this only after the markup reading failed.
    pub(super) fn looks_like_signature_type_parameters(&self, start: usize) -> bool {
        let Some(list_end) = self.type_list_end(start + 1) else {
            return false;
        };
        let Ok(open) = self.skip_trivia(list_end) else {
            return false;
        };
        if self.bytes.get(open) != Some(&b'(') {
            return false;
        }
        let Some(close) = self.bracket_group_end(open) else {
            return false;
        };
        self.skip_trivia(close).is_ok_and(|next| {
            self.bytes.get(next) == Some(&b':') || self.bytes.get(next..next + 2) == Some(b"=>")
        })
    }

    /// The offset after the `>` that closes a type list whose contents begin at `index`, just
    /// past its `<`. Nested lists count, an arrow's `=>` closes nothing, and a `>` in a string
    /// or template literal type is text.
    pub(super) fn type_list_end(&self, mut index: usize) -> Option<usize> {
        let mut depth = 1_u32;
        while let Some(&byte) = self.bytes.get(index) {
            match byte {
                b'\'' | b'"' => index = self.skip_quote(index, byte).ok()?,
                b'`' => index = self.skip_template_raw(index, self.bytes.len()).ok()?,
                b'/' if self.bytes.get(index + 1) == Some(&b'*') => {
                    index = self.skip_block_comment(index).ok()?;
                }
                b'/' if self.bytes.get(index + 1) == Some(&b'/') => {
                    index = self.skip_line_comment(index + 2);
                }
                b'<' => {
                    depth = depth.saturating_add(1);
                    index += 1;
                }
                b'>' if self.bytes.get(index.wrapping_sub(1)) != Some(&b'=') => {
                    depth -= 1;
                    index += 1;
                    if depth == 0 {
                        return Some(index);
                    }
                }
                _ => index += 1,
            }
        }
        None
    }

    /// The offset after the bracket that closes the `(`, `[`, or `{` at `start`, counting nested
    /// brackets of every kind and skipping strings, template literal types, and comments.
    pub(super) fn bracket_group_end(&self, start: usize) -> Option<usize> {
        let close = match self.bytes.get(start)? {
            b'(' => b')',
            b'[' => b']',
            b'{' => b'}',
            _ => return None,
        };
        let mut depth = 0_u32;
        let mut index = start;
        while let Some(&byte) = self.bytes.get(index) {
            match byte {
                b'\'' | b'"' => index = self.skip_quote(index, byte).ok()?,
                b'`' => index = self.skip_template_raw(index, self.bytes.len()).ok()?,
                b'/' if self.bytes.get(index + 1) == Some(&b'*') => {
                    index = self.skip_block_comment(index).ok()?;
                }
                b'/' if self.bytes.get(index + 1) == Some(&b'/') => {
                    index = self.skip_line_comment(index + 2);
                }
                b'(' | b'[' | b'{' => {
                    depth = depth.saturating_add(1);
                    index += 1;
                }
                b')' | b']' | b'}' => {
                    depth = depth.checked_sub(1)?;
                    index += 1;
                    if depth == 0 {
                        return (byte == close).then_some(index);
                    }
                }
                _ => index += 1,
            }
        }
        None
    }

    /// The offset of a template body `@{` that directly follows the return type annotation
    /// whose `:` is at `colon`, as in `(): Element<'div'> @{`. The scanner reads a type's `<` and
    /// `>` as operators, so without this a type that ends in type arguments would leave it
    /// expecting an operand and read the `@{` as an expression code block.
    pub(super) fn return_type_template_body(&self, colon: usize) -> Option<usize> {
        let end = self.type_annotation_end(colon + 1)?;
        (self.bytes.get(end..end + 2) == Some(b"@{")).then_some(end)
    }

    /// The offset of the first token past the TypeScript type that begins at `index`, or `None`
    /// when no type begins there. This reads the shapes a return type takes: names and member
    /// names with type arguments, literals, bracketed types, unions and intersections, function
    /// types, the type operators, type predicates, and conditional types.
    pub(super) fn type_annotation_end(&self, index: usize) -> Option<usize> {
        self.type_end(index, false)
    }

    /// The offset of the first token past the type that begins at `index`, after an expression's
    /// `as` or `satisfies`. A condition of the expression can follow it.
    pub(super) fn assertion_end(&self, index: usize) -> Option<usize> {
        self.type_end(index, true)
    }

    /// [`Self::type_annotation_end`], or with `paired_colons` one that ends at a `?` without its
    /// `extends` and at a `:` outside a conditional type.
    fn type_end(&self, mut index: usize, paired_colons: bool) -> Option<usize> {
        let mut expect_operand = true;
        let mut extends = 0_usize;
        let mut conditions = 0_usize;
        loop {
            index = self.skip_space(index).ok()?;
            let Some(&byte) = self.bytes.get(index) else {
                return (!expect_operand).then_some(index);
            };
            let next = self.bytes.get(index + 1).copied();
            if expect_operand {
                match byte {
                    b'|' | b'&' => index += 1,
                    b'<' => index = self.type_list_end(index + 1)?,
                    b'(' | b'[' | b'{' => {
                        index = self.bracket_group_end(index)?;
                        expect_operand = false;
                    }
                    b'\'' | b'"' => {
                        index = self.skip_quote(index, byte).ok()?;
                        expect_operand = false;
                    }
                    b'`' => {
                        index = self.skip_template_raw(index, self.bytes.len()).ok()?;
                        expect_operand = false;
                    }
                    b'-' if next.is_some_and(|next| next.is_ascii_digit()) => {
                        index = self.skip_number(index + 1);
                        expect_operand = false;
                    }
                    b'0'..=b'9' => {
                        index = self.skip_number(index);
                        expect_operand = false;
                    }
                    _ if self.identifier_start_width(index).is_some() => {
                        (index, expect_operand) = self.type_word_end(index)?;
                    }
                    _ => return None,
                }
            } else {
                match byte {
                    b'.' if next != Some(b'.') => {
                        index += 1;
                        expect_operand = true;
                    }
                    b'[' => index = self.bracket_group_end(index)?,
                    b'<' => index = self.type_list_end(index + 1)?,
                    b'|' | b'&' if next != Some(byte) => {
                        index += 1;
                        expect_operand = true;
                    }
                    b'=' if next == Some(b'>') => {
                        index += 2;
                        expect_operand = true;
                    }
                    b'?' if !matches!(next, Some(b'?' | b'.'))
                        && (extends > 0 || !paired_colons) =>
                    {
                        index += 1;
                        extends = extends.saturating_sub(1);
                        conditions += 1;
                        expect_operand = true;
                    }
                    b':' if conditions > 0 || !paired_colons => {
                        index += 1;
                        conditions = conditions.saturating_sub(1);
                        expect_operand = true;
                    }
                    _ if self.bare_keyword_at(index, b"is")
                        || self.bare_keyword_at(index, b"extends") =>
                    {
                        extends += usize::from(byte == b'e');
                        index = self.skip_identifier(index);
                        expect_operand = true;
                    }
                    _ => return Some(index),
                }
            }
        }
    }

    /// The offset after the word at `index`, where a type is expected, and whether a type still is.
    fn type_word_end(&self, index: usize) -> Option<(usize, bool)> {
        let end = self.skip_identifier(index);
        let word = &self.bytes[index..end];
        // An import type, `import("module")`, reads its argument here.
        if word == b"import"
            && let Ok(open) = self.skip_space(end)
            && self.bytes.get(open) == Some(&b'(')
        {
            return Some((self.bracket_group_end(open)?, false));
        }
        if self.component_syntax
            && word == b"renders"
            && let Some((_, operand)) = self.renders_operator_at(end, false)
        {
            return Some((operand, true));
        }
        let operator = matches!(
            word,
            b"keyof"
                | b"typeof"
                | b"readonly"
                | b"infer"
                | b"unique"
                | b"asserts"
                | b"new"
                | b"abstract"
        );
        Some((end, operator))
    }

    /// The offset after the `>` that closes the type arguments or parameters opened by the `<` at
    /// `start` in an expression, or `None` when that `<` compares instead.
    pub(super) fn type_argument_list_end(&self, start: usize) -> Option<usize> {
        let end = self.typed_list_end(start, true)?;
        let next = self.skip_space(end).ok()?;
        let compares = match self.bytes.get(next)? {
            b'0'..=b'9' | b'\'' | b'"' | b'[' | b'{' | b'<' | b'+' | b'-' | b'!' | b'~' => true,
            _ => {
                self.identifier_start_width(next).is_some()
                    && ![b"as".as_slice(), b"satisfies", b"extends", b"in", b"instanceof"]
                        .iter()
                        .any(|word| self.bare_keyword_at(next, word))
            }
        };
        (!compares).then_some(end)
    }

    /// The offset after the `>` that closes the list of types opened by the `<` at `start`, or
    /// `None` when something else than types is between them. Only type parameters have
    /// `defaults`.
    pub(super) fn typed_list_end(&self, start: usize, defaults: bool) -> Option<usize> {
        let mut index = start + 1;
        loop {
            index = self.type_end(index, true)?;
            match *self.bytes.get(index)? {
                b'=' if !defaults => return None,
                b',' | b'=' => {
                    index = self.skip_space(index + 1).ok()?;
                    if self.bytes.get(index) == Some(&b'>') {
                        break;
                    }
                }
                b'>' => break,
                // A modifier before a type parameter, as in `<const T>`.
                _ if self.identifier_start_width(index).is_some() => {}
                _ => return None,
            }
        }
        Some(index + 1)
    }

    pub(super) fn skip_line_comment(&self, mut index: usize) -> usize {
        let start = index;
        while index < self.bytes.len() && line_terminator_len(self.bytes, index) == 0 {
            index += 1;
        }
        self.mark_surrogates(start, index, OpaqueSurrogateContext::Comment);
        index
    }

    /// A `//` comment in JSX text, which `@tsrx/core` runs to the next LF or CR only: U+2028 and
    /// U+2029 stay inside it, unlike in a code line comment.
    pub(super) fn skip_jsx_text_line_comment(&self, mut index: usize) -> usize {
        let start = index;
        while index < self.bytes.len() && !matches!(self.bytes[index], b'\n' | b'\r') {
            index += 1;
        }
        self.mark_surrogates(start, index, OpaqueSurrogateContext::Comment);
        index
    }

    pub(super) fn skip_block_comment(&self, start: usize) -> Result<usize, ProjectionError> {
        let mut index = start + 2;
        while index + 1 < self.bytes.len() {
            if self.bytes[index..index + 2] == *b"*/" {
                self.mark_surrogates(start + 2, index, OpaqueSurrogateContext::Comment);
                return Ok(index + 2);
            }
            index += 1;
        }
        Err(ProjectionError::UnterminatedSyntax {
            offset: to_u32(start)?,
            construct: "block comment",
        })
    }

    pub(super) fn skip_trivia(&self, mut index: usize) -> Result<usize, ProjectionError> {
        loop {
            while trivia_whitespace_len(self.bytes, index) != 0 {
                index += trivia_whitespace_len(self.bytes, index);
            }
            if self.bytes.get(index..index + 2) == Some(b"//") {
                index = self.skip_line_comment(index + 2);
            } else if self.bytes.get(index..index + 2) == Some(b"/*") {
                index = self.skip_block_comment(index)?;
            } else {
                return Ok(index);
            }
        }
    }

    /// [`Self::skip_trivia`], past spaces that aren't ASCII too.
    pub(super) fn skip_space(&self, mut index: usize) -> Result<usize, ProjectionError> {
        loop {
            index = self.skip_trivia(index)?;
            match unicode_space_len(self.bytes, index) {
                0 => return Ok(index),
                width => index += width,
            }
        }
    }

    pub(super) fn skip_ascii_whitespace(&self, mut index: usize, end: usize) -> usize {
        while index < end && self.bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        index
    }

    pub(super) fn keyword_at(&self, index: usize, keyword: &[u8]) -> bool {
        let end = index + 1 + keyword.len();
        self.bytes.get(index) == Some(&b'@')
            && self.bytes.get(index + 1..end) == Some(keyword)
            && keyword_boundary(self.bytes, end)
    }

    pub(super) fn bare_keyword_at(&self, index: usize, keyword: &[u8]) -> bool {
        let end = index + keyword.len();
        self.bytes.get(index..end) == Some(keyword)
            && keyword_boundary(self.bytes, end)
            && !identifier_continue_before(self.bytes, index)
    }

    pub(super) const fn after_keyword(index: usize, keyword: &[u8]) -> usize {
        index + 1 + keyword.len()
    }

    pub(super) const fn after_bare_keyword(index: usize, keyword: &[u8]) -> usize {
        index + keyword.len()
    }

    #[inline]
    pub(super) fn identifier_start_width(&self, index: usize) -> Option<usize> {
        identifier_start_width(self.bytes, index)
    }

    #[inline]
    pub(super) fn identifier_continue_width(&self, index: usize) -> Option<usize> {
        identifier_continue_width(self.bytes, index)
    }

    pub(super) fn skip_identifier(&self, mut index: usize) -> usize {
        let Some(width) = self.identifier_start_width(index) else {
            return index;
        };
        index += width;
        while let Some(width) = self.identifier_continue_width(index)
            && (width == 1 || unicode_space_len(self.bytes, index) == 0)
        {
            index += width;
        }
        index
    }

    /// Octane starts a new statement when a line begins with a TSRX control, even though the
    /// previous line left its statement unterminated — the same boundary
    /// `line_leading_markup_starts_a_statement` gives a line-leading markup opening. `start` is the
    /// control's `@`; `previous` is one past the last non-trivia byte before it, as `code_context`
    /// computed it. The control only continues the preceding expression when the token before it
    /// demands an operand, so everything else on a fresh line opens a statement.
    pub(super) fn line_leading_control_starts_a_statement(
        &self,
        start: usize,
        previous: usize,
    ) -> bool {
        self.at_line_start(start) && !self.token_demands_an_operand(previous)
    }

    /// True when the token ending at `index` cannot end an expression, so whatever follows it has
    /// to continue that expression rather than start a statement. Deliberately a deny-list: an
    /// unrecognised token leaves the control where a line break already put it.
    fn token_demands_an_operand(&self, index: usize) -> bool {
        let Some(&last) = index.checked_sub(1).and_then(|last| self.bytes.get(last)) else {
            return false;
        };
        // A markup close — `/>`, `</>`, or `</name>` — ends a complete element, so a line-leading
        // control after it opens a statement, the same boundary `;` or the `(...)` parens a
        // formatter may add in its place already gave it.
        if OPERAND_BYTES.contains(&last) {
            return last != b'>' || !self.markup_close_ends_at(index);
        }
        let mut word_start = index;
        while word_start > 0 && self.bytes[word_start - 1].is_ascii_alphabetic() {
            word_start -= 1;
        }
        word_start < index
            && !identifier_continue_before(self.bytes, word_start)
            && OPERAND_KEYWORDS.contains(&&self.bytes[word_start..index])
    }

    /// Whether the `>` ending at `index` closes markup — a self-closing `/>`, the `</>` fragment
    /// close, or a `</name>` tag — rather than ending `=>`, a shift, or a comparison. The scanner
    /// has already read every element before a control, so this is the end it recorded, not a
    /// guess from the bytes: `/re/ >` and `x /* c */ >` end in `/` before a comparison too.
    fn markup_close_ends_at(&self, index: usize) -> bool {
        self.last_markup_end == index
    }
}

/// Last bytes of the tokens that cannot end an expression, so a TSRX control written after one is
/// continuing that expression however the source is laid out. `/` covers both division and the
/// close of a regular expression, which is why that shape does not change context under the
/// line-leading rule. `>` demands an operand only as `=>`, a shift, or a comparison; a markup close
/// ends a complete element, so `token_demands_an_operand` carves `/>` and `</name>` out.
const OPERAND_BYTES: &[u8] = b"=([,?:.+-*/%&|^!~<>";

/// Keywords that demand an operand. A line-leading control after one of these is still part of the
/// expression the keyword opened, even though ASI would end some of them.
const OPERAND_KEYWORDS: &[&[u8]] = &[
    b"await",
    b"case",
    b"default",
    b"delete",
    b"extends",
    b"in",
    b"instanceof",
    b"new",
    b"of",
    b"return",
    b"typeof",
    b"void",
    b"yield",
];

pub(super) fn trim_ascii_end(bytes: &[u8], start: usize, mut end: usize) -> usize {
    while end > start && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    end
}

pub(super) fn previous_significant_byte(bytes: &[u8], before: usize) -> Option<u8> {
    let mut end = before;
    while end > 0 {
        if end >= 3 && line_terminator_len(bytes, end - 3) == 3 {
            end -= 3;
        } else if bytes[end - 1].is_ascii_whitespace() {
            end -= 1;
        } else {
            return Some(bytes[end - 1]);
        }
    }
    None
}

pub(super) fn unsupported_at_construct(bytes: &[u8], index: usize) -> Option<&'static str> {
    const UNSUPPORTED: [(&[u8], &str); 1] = [(b"await", "@await control flow")];
    UNSUPPORTED.iter().find_map(|(keyword, construct)| {
        let end = index + 1 + keyword.len();
        (bytes.get(index + 1..end) == Some(*keyword) && keyword_boundary(bytes, end))
            .then_some(*construct)
    })
}

#[inline]
pub(super) fn identifier_start_width(bytes: &[u8], index: usize) -> Option<usize> {
    let byte = *bytes.get(index)?;
    if is_identifier_start(byte) {
        return Some(1);
    }
    if byte.is_ascii() {
        return None;
    }
    let (character, width) = decode_non_ascii_utf8(bytes, index)?;
    (unicode_identifier_start(character) || matches!(character, '\u{e000}' | '\u{ffff}'))
        .then_some(width)
}

/// The structural scanner only needs to preserve expression state, not validate identifiers.
/// After a proven start, consuming a complete non-ASCII scalar is deliberately conservative: all
/// ECMAScript `ID_Continue` scalars are covered without a generated Unicode table, while invalid
/// UTF-8 (including raw WTF-8 surrogate triples) remains active and unconsumed.
#[inline]
pub(super) fn identifier_continue_width(bytes: &[u8], index: usize) -> Option<usize> {
    let byte = *bytes.get(index)?;
    if is_identifier_continue(byte) {
        return Some(1);
    }
    // U+2028 and U+2029 end the line, as LF does, rather than continuing the identifier.
    if byte.is_ascii() || line_terminator_len(bytes, index) != 0 {
        return None;
    }
    decode_non_ascii_utf8(bytes, index).map(|(_, width)| width)
}

/// Reports whether a keyword ending at `index` actually ends there.
///
/// `identifier_continue_width` answers that for raw bytes, but `\` is neither an identifier byte
/// nor the start of a UTF-8 scalar, so on its own it reads a trailing `\u` escape as a boundary
/// and turns the decorator `@for\u{03c0}` into the `@for` keyword — which then demands the `(` of a
/// loop header. The base scanner decodes the escape for exactly this reason, and the parser lane
/// has to agree with it, or format and lint reject a decorator the parser accepts.
#[inline]
pub(super) fn keyword_boundary(bytes: &[u8], index: usize) -> bool {
    if identifier_continue_width(bytes, index).is_some() {
        return false;
    }
    bytes.get(index) != Some(&b'\\') || !escaped_identifier_continue(&bytes[index..])
}

/// Reports whether a leading `\uXXXX` or `\u{...}` escape names a scalar that continues an
/// identifier. Classification deliberately mirrors `identifier_continue_width`'s raw-byte answer
/// rather than the stricter `ID_Continue` table, so an escape and the character it spells always
/// land on the same side of a keyword boundary. A malformed, incomplete, or out-of-range escape is
/// not an identifier continuation, which leaves the keyword ending where it looked like it ended.
#[cold]
#[inline(never)]
fn escaped_identifier_continue(suffix: &[u8]) -> bool {
    let Some(character) = decode_unicode_escape(suffix).and_then(char::from_u32) else {
        return false;
    };
    if character.is_ascii() { is_identifier_continue(character as u8) } else { true }
}

/// Decodes the code point of a leading `\uXXXX` or `\u{...}` escape, without validating that it is
/// a scalar value; lone surrogates fall out at the `char::from_u32` that follows.
fn decode_unicode_escape(suffix: &[u8]) -> Option<u32> {
    if suffix.first() != Some(&b'\\') || suffix.get(1) != Some(&b'u') {
        return None;
    }
    if suffix.get(2) != Some(&b'{') {
        return suffix
            .get(2..6)?
            .iter()
            .try_fold(0_u32, |value, &byte| Some(value * 16 + hex_digit(byte)?));
    }
    let mut value = 0_u32;
    let mut has_digit = false;
    for &byte in suffix.get(3..)? {
        if byte == b'}' {
            return has_digit.then_some(value);
        }
        value = value.checked_mul(16)?.checked_add(hex_digit(byte)?)?;
        if value > 0x10_FFFF {
            return None;
        }
        has_digit = true;
    }
    None
}

const fn hex_digit(byte: u8) -> Option<u32> {
    match byte {
        b'0'..=b'9' => Some((byte - b'0') as u32),
        b'a'..=b'f' => Some((byte - b'a' + 10) as u32),
        b'A'..=b'F' => Some((byte - b'A' + 10) as u32),
        _ => None,
    }
}

fn identifier_continue_before(bytes: &[u8], index: usize) -> bool {
    let Some(mut start) = index.checked_sub(1) else {
        return false;
    };
    if bytes[start].is_ascii() {
        return is_identifier_continue(bytes[start]);
    }
    let lower_bound = index.saturating_sub(4);
    while start > lower_bound && bytes[start] & 0b1100_0000 == 0b1000_0000 {
        start -= 1;
    }
    identifier_continue_width(bytes, start).is_some_and(|width| start + width == index)
}

#[inline]
fn decode_non_ascii_utf8(bytes: &[u8], index: usize) -> Option<(char, usize)> {
    let width = match *bytes.get(index)? {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return None,
    };
    let end = index.checked_add(width)?;
    let encoded = bytes.get(index..end)?;
    let character = std::str::from_utf8(encoded).ok()?.chars().next()?;
    Some((character, width))
}

#[inline]
pub(super) fn unicode_identifier_start(character: char) -> bool {
    character.is_alphabetic()
        || matches!(
            character,
            '\u{1885}' | '\u{1886}' | '\u{2118}' | '\u{212E}' | '\u{309B}' | '\u{309C}'
        )
}

pub(crate) const fn is_identifier_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'$')
}

pub(crate) const fn is_identifier_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')
}

#[cfg(test)]
mod tests {
    use super::{super::Scanner, keyword_boundary, unsupported_at_construct};

    fn boundary(suffix: &[u8]) -> bool {
        let mut bytes = b"if".to_vec();
        bytes.extend_from_slice(suffix);
        keyword_boundary(&bytes, 2)
    }

    #[test]
    fn malformed_escapes_and_non_identifier_scalars_remain_boundaries() {
        for suffix in [
            b"(".as_slice(),
            b"",
            b"\\u{}",
            b"\\u{110000}",
            b"\\u{2d}",
            b"\\u002d",
            b"\\x70",
            b"\\u{xyz}",
            b"\\u{3c0",
            b"\\u03c",
            b"\\",
            b"\\n",
        ] {
            assert!(boundary(suffix), "{suffix:?}");
        }
    }

    #[test]
    fn escaped_identifier_continuations_are_not_boundaries() {
        for suffix in [
            b"\\u03c0".as_slice(),
            b"\\u0301",
            b"\\u200c",
            b"\\u200d",
            b"\\u0030",
            b"\\u005f",
            b"\\u0024",
            b"\\u{1D49C}",
            b"\\u{000003c0}",
        ] {
            assert!(!boundary(suffix), "{suffix:?}");
        }
    }

    /// The escape and the character it spells have to land on the same side of the boundary, so
    /// the parser lane keeps `identifier_continue_width`'s conservative reading of a lone
    /// surrogate: `\uD800` decodes to no scalar and ends the keyword, exactly as the raw bytes do.
    #[test]
    fn lone_surrogate_escapes_end_the_keyword() {
        assert!(boundary(b"\\uD800"));
    }

    #[test]
    fn keyword_checks_reject_escaped_identifier_suffixes() {
        for source in ["@for\\u03c0", "@for\u{03c0}", r"@try\u{1D49C}", "@try\u{1D49C}"] {
            assert!(!Scanner::new_for_parser(source).keyword_at(0, b"for"), "{source}");
            assert!(!Scanner::new_for_parser(source).keyword_at(0, b"try"), "{source}");
        }
        assert!(Scanner::new_for_parser("@for (").keyword_at(0, b"for"));

        for source in ["is\\u03c0", "is\u{03c0}"] {
            assert!(!Scanner::new_for_parser(source).bare_keyword_at(0, b"is"), "{source}");
        }
        assert!(Scanner::new_for_parser("is string").bare_keyword_at(0, b"is"));
    }

    /// `@await` is refused by name, so its boundary has to agree with every other keyword's:
    /// `@awaitπ` is a decorator, not an unsupported control.
    #[test]
    fn unsupported_construct_detection_shares_the_keyword_boundary() {
        for source in ["@await\\u03c0", "@await\u{03c0}", r"@await\u{1D49C}"] {
            assert!(unsupported_at_construct(source.as_bytes(), 0).is_none(), "{source}");
        }
        assert_eq!(unsupported_at_construct(b"@await (", 0), Some("@await control flow"));
    }
}
