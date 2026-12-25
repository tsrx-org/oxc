use std::fmt::Write as _;

use crate::{
    diagnostics::{ProjectionError, to_u32},
    model::{
        ByteSpan, ClauseRole, ControlContext, ControlKind, EmbeddedKind, NONE, Overlay,
        PARSER_JSX_TEXT_GT_STAND_IN, ParserCodeBlockKind, SHORTHAND_RESERVED_NAME_STAND_IN,
        StructuralKind, shorthand_name_is_reserved,
    },
};

use super::{
    components::{Piece, Rewrite},
    format::{HeaderManifest, TryManifest, WrapperManifest},
    mapping::MappedProjection,
    marker::{collision_free_prefix, validate_overlay_source},
};
use crate::projection_view::ProjectionSegment;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    TryEnd(u32),
    ParserCodeBlockEnd(u32),
    FunctionBodyEnd(u32),
    WrapperEnd(u32),
    WrapperStart(u32),
    Token(u32),
    Header { clause: u32, ordinal: u32 },
    ForBody(u32),
    Embedded(u32),
    ParserShorthand(u32),
    StatementBoundary(u32),
    CaseExpressionStart(u32),
    CaseExpressionEnd(u32),
}

impl Action {
    fn key(self, overlay: &Overlay) -> (u32, u8) {
        match self {
            Self::TryEnd(node) => (overlay.nodes[node as usize].span.end, 0),
            Self::ParserCodeBlockEnd(block) => {
                (overlay.parser_code_blocks[block as usize].body.end.saturating_sub(1), 0)
            }
            Self::WrapperEnd(node) => (overlay.nodes[node as usize].span.end, 1),
            // After every control that ends right at the body's `}`: the return closes the body.
            Self::FunctionBodyEnd(body) => (overlay.function_body_ends[body as usize], 2),
            Self::WrapperStart(node) => (overlay.nodes[node as usize].span.start, 2),
            Self::Token(token) => (overlay.tokens[token as usize].span.start, 3),
            Self::Header { clause, .. } => (overlay.clauses[clause as usize].header.start, 3),
            Self::ForBody(clause) => {
                (overlay.clauses[clause as usize].body.start.saturating_add(1), 0)
            }
            Self::Embedded(token) => (overlay.embedded_tokens[token as usize].span.start, 3),
            Self::ParserShorthand(attribute) => {
                (overlay.parser_shorthand_attributes[attribute as usize].span.start, 2)
            }
            // The boundary precedes everything else written at the same markup opening.
            Self::StatementBoundary(boundary) => {
                (overlay.statement_boundaries[boundary as usize], 0)
            }
            Self::CaseExpressionStart(expression) => {
                (overlay.case_expressions[expression as usize].start, 0)
            }
            Self::CaseExpressionEnd(expression) => {
                (overlay.case_expressions[expression as usize].end.saturating_sub(1), 0)
            }
        }
    }
}

pub(super) struct BuiltProjection {
    pub(super) mapped: MappedProjection,
    pub(super) prefix: String,
    /// What the projection wrote for each `>` in JSX text.
    pub(super) gt_stand_in: char,
    pub(super) wrappers: Vec<WrapperManifest>,
    pub(super) headers: Vec<HeaderManifest>,
    pub(super) tries: Vec<TryManifest>,
    /// Projected span of each `return` the type lane wrote to end a function body.
    pub(super) body_returns: Vec<ByteSpan>,
    /// The authored start of each rewrite, in the order they were written.
    pub(super) written_rewrites: Vec<u32>,
}

struct Builder<'a> {
    source: &'a str,
    overlay: &'a Overlay,
    prefix: &'a str,
    output: String,
    segments: Vec<ProjectionSegment>,
    record_segments: bool,
    type_semantic: bool,
    cursor: usize,
    /// Next unwritten entry of `overlay.jsx_text_comments`.
    text_comment: usize,
    /// Next unwritten entry of `overlay.jsx_text_gts`.
    text_gt: usize,
    /// What this lane writes for a `>` in JSX text, which TSX rejects: see [`text_gt_stand_in`].
    gt_stand_in: char,
    /// The last dynamic tag expression or closing tag written as a whole. The overlay entries
    /// nested inside it were written with it, so they are skipped.
    consumed: ByteSpan,
    /// Scaffold ordinal of each dynamic tag. A tag nested in another tag's expression has none.
    dynamic_ordinals: Vec<u32>,
    /// Projected span of each `return` written by [`Self::function_body_end`].
    body_returns: Vec<ByteSpan>,
    /// What to write for component syntax, in source order.
    rewrites: &'a [Rewrite],
    written_rewrites: Vec<u32>,
}

impl<'a> Builder<'a> {
    fn new(
        source: &'a str,
        overlay: &'a Overlay,
        prefix: &'a str,
        record_segments: bool,
        type_semantic: bool,
        gt_stand_in: char,
        rewrites: &'a [Rewrite],
    ) -> Self {
        Self {
            source,
            overlay,
            prefix,
            output: String::with_capacity(
                source
                    .len()
                    .saturating_add(overlay.tokens.len().saturating_mul(64))
                    .saturating_add(overlay.embedded_tokens.len().saturating_mul(32)),
            ),
            segments: if record_segments {
                Vec::with_capacity(
                    overlay
                        .tokens
                        .len()
                        .saturating_mul(2)
                        .saturating_add(overlay.dynamic_tags.len())
                        .saturating_add(1),
                )
            } else {
                Vec::new()
            },
            record_segments,
            type_semantic,
            cursor: 0,
            text_comment: 0,
            text_gt: 0,
            gt_stand_in,
            consumed: ByteSpan::default(),
            dynamic_ordinals: Vec::new(),
            body_returns: Vec::new(),
            rewrites,
            written_rewrites: Vec::new(),
        }
    }

    fn finish(mut self) -> Result<(MappedProjection, Vec<u32>), ProjectionError> {
        self.copy_to(self.source.len())?;
        if self.text_comment != self.overlay.jsx_text_comments.len()
            || self.text_gt != self.overlay.jsx_text_gts.len()
        {
            return Err(ProjectionError::StructuralMismatch);
        }
        let mapped = MappedProjection {
            projected: self.output,
            segments: self.segments,
            dynamic_prefix: None,
            dynamic_count: 0,
            dynamic_offsets: Vec::new(),
            synthetic_generator_spans: Vec::new(),
            synthetic_callee_spans: Vec::new(),
            component_headers: Vec::new(),
        };
        Ok((mapped, self.written_rewrites))
    }

    fn copy_to(&mut self, end: usize) -> Result<(), ProjectionError> {
        if end < self.cursor || end > self.source.len() {
            return Err(ProjectionError::SourceChanged {
                offset: to_u32(end.min(self.source.len()))?,
            });
        }
        if end > self.cursor {
            let span = ByteSpan::new(to_u32(self.cursor)?, to_u32(end)?);
            self.copy_original(span)?;
            self.cursor = end;
        }
        Ok(())
    }

    fn copy_original(&mut self, span: ByteSpan) -> Result<(), ProjectionError> {
        self.copy_original_with_fixability(span, true)
    }

    /// Copies an authored span. A JavaScript comment in JSX text inside it is written in braces,
    /// `{/* ... */}` or `{// ...` and a line break, the empty child TSX reads as a comment. The
    /// formatter lane marks each one after its opener, so the lift can take the braces off again.
    /// A `>` in JSX text is written as the lane's stand-in, which TSX reads as text.
    fn copy_original_with_fixability(
        &mut self,
        span: ByteSpan,
        fixable: bool,
    ) -> Result<(), ProjectionError> {
        let overlay = self.overlay;
        let mut start = span.start;
        loop {
            let comment = overlay
                .jsx_text_comments
                .get(self.text_comment)
                .copied()
                .filter(|comment| comment.start < span.end);
            let gt = overlay
                .jsx_text_gts
                .get(self.text_gt)
                .copied()
                .filter(|gt| *gt < span.end)
                .filter(|gt| comment.is_none_or(|comment| *gt < comment.start));
            if let Some(gt) = gt {
                if gt < start || self.source.as_bytes().get(gt as usize) != Some(&b'>') {
                    return Err(ProjectionError::StructuralMismatch);
                }
                self.copy_rewritten(ByteSpan::new(start, gt), fixable)?;
                self.output.push(self.gt_stand_in);
                self.text_gt += 1;
                start = gt + 1;
                continue;
            }
            let Some(comment) = comment else {
                break;
            };
            if comment.start < start || comment.end > span.end {
                return Err(ProjectionError::StructuralMismatch);
            }
            self.copy_rewritten(ByteSpan::new(start, comment.start), fixable)?;
            self.output.push('{');
            let mut body = comment.start;
            if !self.record_segments {
                body += 2;
                let opener = &self.source[comment.start as usize..body as usize];
                write!(self.output, "{opener}{}Y{}__", self.prefix, self.text_comment)
                    .expect("writing to a String cannot fail");
            }
            self.copy_plain(ByteSpan::new(body, comment.end), fixable)?;
            if self.source.as_bytes().get(comment.start as usize + 1) == Some(&b'/') {
                // A `\r` ends a `//` comment too, but not a line as OXC counts them, so the next
                // line stays the one a disable comment is about.
                self.output.push(if self.record_segments { '\r' } else { '\n' });
            }
            self.output.push('}');
            self.text_comment += 1;
            start = comment.end;
        }
        self.copy_rewritten(ByteSpan::new(start, span.end), fixable)
    }

    /// Copies an authored span with what stands for the component syntax in it.
    fn copy_rewritten(&mut self, span: ByteSpan, fixable: bool) -> Result<(), ProjectionError> {
        let mut start = span.start;
        let first = self.rewrites.partition_point(|rewrite| rewrite.span.start < start);
        for rewrite in &self.rewrites[first..] {
            if rewrite.span.start >= span.end {
                break;
            }
            // An outer rewrite has written this one's place already.
            if rewrite.span.start < start {
                continue;
            }
            if rewrite.span.end > span.end {
                return Err(ProjectionError::StructuralMismatch);
            }
            self.copy_plain(ByteSpan::new(start, rewrite.span.start), fixable)?;
            self.written_rewrites.push(rewrite.span.start);
            for piece in &rewrite.pieces {
                match piece {
                    Piece::Text(text) => self.output.push_str(text),
                    Piece::Helper(name) => {
                        self.output.push_str(self.prefix);
                        self.output.push_str(name);
                    }
                    Piece::Copy(authored) => self.copy_plain(*authored, fixable)?,
                    Piece::Keep(authored) => self.copy_plain(*authored, false)?,
                    Piece::Type(authored) => self.copy_rewritten(*authored, fixable)?,
                }
            }
            start = rewrite.span.end;
        }
        self.copy_plain(ByteSpan::new(start, span.end), fixable)
    }

    fn copy_plain(&mut self, span: ByteSpan, fixable: bool) -> Result<(), ProjectionError> {
        if span.is_empty() {
            return Ok(());
        }
        let start = span.start as usize;
        let end = span.end as usize;
        let Some(value) = self.source.get(start..end) else {
            return Err(ProjectionError::SourceChanged { offset: span.start });
        };
        let projected_start =
            self.record_segments.then(|| to_u32(self.output.len())).transpose()?;
        self.output.push_str(value);
        let Some(projected_start) = projected_start else {
            return Ok(());
        };
        let projected_end = to_u32(self.output.len())?;
        if let Some(previous) = self.segments.last_mut()
            && previous.projected.end == projected_start
            && previous.fixable == fixable
            && previous.original_start + (previous.projected.end - previous.projected.start)
                == span.start
        {
            previous.projected.end = projected_end;
        } else {
            self.segments.push(ProjectionSegment {
                projected: ByteSpan::new(projected_start, projected_end),
                original_start: span.start,
                fixable,
            });
        }
        Ok(())
    }

    /// What a scaffold object has after its `{`.
    ///
    /// The object always prints expanded (its method has a body). Writing the line break here means
    /// the formatted projection holds no more pre-expanded objects than the projection did, which
    /// is what `tsrx_format` reads to decide whether the output needs a second pass
    /// (`objectWrap: "preserve"` drift). The linted lanes leave it out: OXC and TypeScript read a
    /// disable comment in the projection, where it would end the line the comment is about.
    const fn scaffold_line_break(&self) -> &'static str {
        if self.record_segments { "" } else { "\n" }
    }

    fn wrapper_start(&mut self, node_index: u32) -> Result<(), ProjectionError> {
        let node = self.overlay.nodes[node_index as usize];
        self.copy_to(node.span.start as usize)?;
        if node.context == ControlContext::JsxChild {
            self.output.push('{');
        }
        write!(
            self.output,
            "{}W{node_index}_({{{}async *{}M{node_index}_(){{/*{}N{node_index}S__*/",
            self.prefix,
            self.scaffold_line_break(),
            self.prefix,
            self.prefix
        )
        .expect("writing to a String cannot fail");
        Ok(())
    }

    fn wrapper_end(&mut self, node_index: u32) -> Result<(), ProjectionError> {
        let node = self.overlay.nodes[node_index as usize];
        self.copy_to(node.span.end as usize)?;
        write!(
            self.output,
            "/*{}N{node_index}E__*/}}}},{}E{node_index}_)",
            self.prefix, self.prefix
        )
        .expect("writing to a String cannot fail");
        if node.context == ControlContext::JsxChild {
            self.output.push('}');
        }
        Ok(())
    }

    /// Ends a function body `@{ … }` with the `return` that types it in the type lane.
    ///
    /// A `@{` body renders its markup instead of returning it, so TypeScript would infer `void`
    /// and reject the component wherever it is used as one. A trailing `return null as any;`
    /// types it `any`, and because it closes the body it reads the way the rendered output does:
    /// as the value the body ends with. An early authored `return` still comes first, and the end
    /// of the body is never an implicit `undefined` return, so `consistent-return` does not
    /// report a component for a return its author never wrote.
    fn function_body_end(&mut self, body: u32) -> Result<(), ProjectionError> {
        let close = self.overlay.function_body_ends[body as usize];
        if self.source.as_bytes().get(close as usize) != Some(&b'}') {
            return Err(ProjectionError::SourceChanged { offset: close });
        }
        self.copy_to(close as usize)?;
        self.output.push('\n');
        let start = to_u32(self.output.len())?;
        self.output.push_str("return null as any;");
        self.body_returns.push(ByteSpan::new(start, to_u32(self.output.len())?));
        self.output.push('\n');
        Ok(())
    }

    fn try_end(&mut self, node_index: u32) -> Result<(), ProjectionError> {
        let node = self.overlay.nodes[node_index as usize];
        if node.kind != ControlKind::Try {
            return Err(ProjectionError::StructuralMismatch);
        }
        self.copy_to(node.span.end as usize)?;
        write!(self.output, "}},{}TE{node_index}_)", self.prefix)
            .expect("writing to a String cannot fail");
        Ok(())
    }

    fn token(&mut self, token_index: u32) -> Result<(), ProjectionError> {
        let token = self.overlay.tokens[token_index as usize];
        let start = token.span.start as usize;
        self.copy_to(start)?;
        let spelling = match token.kind {
            StructuralKind::FunctionBody => b"@{".as_slice(),
            StructuralKind::If => b"@if",
            StructuralKind::Else => b"@else",
            StructuralKind::For => b"@for",
            StructuralKind::Empty => b"@empty",
            StructuralKind::Switch => b"@switch",
            StructuralKind::Case => b"@case",
            StructuralKind::Default => b"@default",
            StructuralKind::Try => b"@try",
            StructuralKind::Pending => b"@pending",
            StructuralKind::Catch => b"@catch",
        };
        if self.source.as_bytes().get(start..start + spelling.len()) != Some(spelling) {
            return Err(ProjectionError::SourceChanged { offset: token.span.start });
        }
        if self
            .rewrites
            .binary_search_by_key(&token.span.start, |rewrite| rewrite.span.start)
            .is_ok()
        {
            return self.copy_to(start + 1);
        }
        match token.kind {
            StructuralKind::FunctionBody if self.parser_code_block_index(token_index).is_some() => {
                let block_index = self
                    .parser_code_block_index(token_index)
                    .ok_or(ProjectionError::StructuralMismatch)?;
                self.parser_code_block_start(token_index, block_index, start)?;
            }
            StructuralKind::FunctionBody if self.type_semantic => {
                write!(self.output, "/*{}{token_index}*/", self.prefix)
                    .expect("writing to a String cannot fail");
                self.cursor = start + 1;
                if self.source.as_bytes().get(self.cursor) != Some(&b'{') {
                    return Err(ProjectionError::SourceChanged { offset: token.span.start });
                }
                self.copy_to(self.cursor + 1)?;
            }
            StructuralKind::Try => {
                if token.owner == NONE {
                    return Err(ProjectionError::StructuralMismatch);
                }
                write!(
                    self.output,
                    "/*{}{token_index}*/{}T{}_({{{}async *{}B{}_()",
                    self.prefix,
                    self.prefix,
                    token.owner,
                    self.scaffold_line_break(),
                    self.prefix,
                    token.owner
                )
                .expect("writing to a String cannot fail");
                self.cursor = start + spelling.len();
            }
            StructuralKind::Pending => {
                if token.owner == NONE {
                    return Err(ProjectionError::StructuralMismatch);
                }
                write!(
                    self.output,
                    ",/*{}{token_index}*/async *{}P{}_()",
                    self.prefix, self.prefix, token.owner
                )
                .expect("writing to a String cannot fail");
                self.cursor = start + spelling.len();
            }
            StructuralKind::Catch => {
                if token.owner == NONE {
                    return Err(ProjectionError::StructuralMismatch);
                }
                write!(
                    self.output,
                    ",/*{}{token_index}*/async *{}C{}_",
                    self.prefix, self.prefix, token.owner
                )
                .expect("writing to a String cannot fail");
                if !self.catch_has_header(token.owner)? {
                    self.output.push_str("()");
                }
                self.cursor = start + spelling.len();
            }
            kind => {
                write!(self.output, "/*{}{token_index}*/", self.prefix)
                    .expect("writing to a String cannot fail");
                if kind == StructuralKind::Empty {
                    self.output.push_str("if (false)");
                    self.cursor = start + spelling.len();
                } else {
                    self.cursor = start + 1;
                }
            }
        }
        Ok(())
    }

    fn parser_code_block_index(&self, token: u32) -> Option<u32> {
        self.overlay
            .parser_code_blocks
            .binary_search_by_key(&token, |block| block.token)
            .ok()
            .and_then(|index| u32::try_from(index).ok())
    }

    fn parser_code_block_start(
        &mut self,
        token_index: u32,
        block_index: u32,
        start: usize,
    ) -> Result<(), ProjectionError> {
        let block = self
            .overlay
            .parser_code_blocks
            .get(block_index as usize)
            .ok_or(ProjectionError::StructuralMismatch)?;
        self.cursor = start + 1;
        match block.kind {
            ParserCodeBlockKind::JsxChild => {
                self.copy_to(start + 2)?;
                write!(
                    self.output,
                    "/*{}X{block_index}P__*/(async function*(){{/*{}{token_index}*//*{}X{block_index}S__*/",
                    self.prefix, self.prefix, self.prefix
                )
                .expect("writing to a String cannot fail");
            }
            ParserCodeBlockKind::Expression => {
                write!(self.output, "/*{}X{block_index}P__*/void async function*()", self.prefix)
                    .expect("writing to a String cannot fail");
                self.copy_to(start + 2)?;
                write!(
                    self.output,
                    "/*{}{token_index}*//*{}X{block_index}S__*/",
                    self.prefix, self.prefix
                )
                .expect("writing to a String cannot fail");
            }
        }
        Ok(())
    }

    fn parser_code_block_end(&mut self, block_index: u32) -> Result<(), ProjectionError> {
        let block = self
            .overlay
            .parser_code_blocks
            .get(block_index as usize)
            .ok_or(ProjectionError::StructuralMismatch)?;
        let closing =
            block.body.end.checked_sub(1).ok_or(ProjectionError::StructuralMismatch)? as usize;
        if self.source.as_bytes().get(closing) != Some(&b'}') {
            return Err(ProjectionError::SourceChanged {
                offset: block.body.end.saturating_sub(1),
            });
        }
        self.copy_to(closing)?;
        write!(self.output, "/*{}X{block_index}C__*/", self.prefix)
            .expect("writing to a String cannot fail");
        match block.kind {
            ParserCodeBlockKind::JsxChild => {
                write!(self.output, "}})/*{}X{block_index}E__*/", self.prefix)
                    .expect("writing to a String cannot fail");
            }
            ParserCodeBlockKind::Expression => {
                self.copy_to(block.body.end as usize)?;
                write!(self.output, "/*{}X{block_index}E__*/", self.prefix)
                    .expect("writing to a String cannot fail");
            }
        }
        Ok(())
    }

    fn catch_has_header(&self, node: u32) -> Result<bool, ProjectionError> {
        let mut clause = self.overlay.nodes[node as usize].first_clause;
        while clause != NONE {
            let current = self.overlay.clauses[clause as usize];
            if current.role == ClauseRole::Catch {
                return Ok(!current.header.is_empty());
            }
            clause = current.next;
        }
        Err(ProjectionError::StructuralMismatch)
    }

    /// Keeps the line break in what a linted lane leaves out between two parts of a loop's header,
    /// so a disable comment doesn't cover a part that is on another line.
    fn header_line_break(&mut self, start: u32, end: u32) -> Result<(), ProjectionError> {
        let between = self
            .source
            .get(start as usize..end as usize)
            .ok_or(ProjectionError::SourceChanged { offset: start })?;
        if self.record_segments && between.contains('\n') {
            self.output.push('\n');
        }
        Ok(())
    }

    fn header(&mut self, clause_index: u32, ordinal: u32) -> Result<(), ProjectionError> {
        let clause = self.overlay.clauses[clause_index as usize];
        if self.type_semantic {
            return self.type_header(clause);
        }
        let header = clause.for_header;
        if !header.annotated {
            return Err(ProjectionError::ScaffoldMismatch { index: ordinal as usize });
        }
        self.copy_to(clause.header.start as usize)?;
        self.output.push('(');
        self.copy_original(header.left)?;
        self.header_line_break(header.left.end, header.right.start)?;
        write!(self.output, " of {}H{ordinal}_(/*{}R{ordinal}S__*/", self.prefix, self.prefix)
            .expect("writing to a String cannot fail");
        self.copy_original(header.right)?;
        let mut end = header.right.end;
        write!(self.output, "/*{}R{ordinal}E__*/", self.prefix)
            .expect("writing to a String cannot fail");
        if !header.index.is_empty() {
            self.header_line_break(end, header.index.start)?;
            end = header.index.end;
            write!(self.output, ",{}IH{ordinal}_(/*{}I{ordinal}S__*/", self.prefix, self.prefix)
                .expect("writing to a String cannot fail");
            self.copy_original(header.index)?;
            write!(self.output, "/*{}I{ordinal}E__*/)", self.prefix)
                .expect("writing to a String cannot fail");
        }
        if !header.key.is_empty() {
            self.header_line_break(end, header.key.start)?;
            end = header.key.end;
            write!(self.output, ",{}KH{ordinal}_(/*{}K{ordinal}S__*/", self.prefix, self.prefix)
                .expect("writing to a String cannot fail");
            self.copy_original(header.key)?;
            write!(self.output, "/*{}K{ordinal}E__*/)", self.prefix)
                .expect("writing to a String cannot fail");
        }
        self.header_line_break(end, clause.header.end)?;
        write!(self.output, ",{}HE{ordinal}_))", self.prefix)
            .expect("writing to a String cannot fail");
        self.cursor = clause.header.end as usize;
        Ok(())
    }

    fn type_header(&mut self, clause: crate::model::Clause) -> Result<(), ProjectionError> {
        if clause.role != ClauseRole::For {
            return Err(ProjectionError::StructuralMismatch);
        }
        let header = clause.for_header;
        // Only an annotated header carries `left`/`right`, because only an annotated header has a
        // grammar the type lane has to rewrite. An unannotated `@for (const {cell} of rows)` is
        // already the TypeScript it projects to, so it is copied the way every other lane copies
        // it rather than demanding fields the scanner never fills in.
        if !header.annotated {
            return self.unannotated_type_header(clause.header);
        }
        if header.left.is_empty() || header.right.is_empty() {
            return Err(ProjectionError::StructuralMismatch);
        }
        self.copy_to(clause.header.start as usize)?;
        self.output.push('(');
        let left = self
            .source
            .get(header.left.start as usize..header.left.end as usize)
            .ok_or(ProjectionError::SourceChanged { offset: header.left.start })?;
        let trimmed = left.trim_start();
        if !trimmed.starts_with("const ")
            && !trimmed.starts_with("let ")
            && !trimmed.starts_with("var ")
            && !trimmed.starts_with("using ")
            && !trimmed.starts_with("await using ")
        {
            self.output.push_str("const ");
        }
        self.copy_original(header.left)?;
        self.header_line_break(header.left.end, header.right.start)?;
        self.output.push_str(" of ");
        self.copy_original(header.right)?;
        self.header_line_break(header.right.end, clause.header.end)?;
        self.output.push(')');
        self.cursor = clause.header.end as usize;
        Ok(())
    }

    /// Copies an unannotated `@for` header verbatim: it is already the TypeScript it projects to.
    fn unannotated_type_header(&mut self, header: ByteSpan) -> Result<(), ProjectionError> {
        let open = header.start as usize;
        if self.source.as_bytes().get(open) != Some(&b'(') || header.end <= header.start {
            return Err(ProjectionError::StructuralMismatch);
        }
        let inner = ByteSpan::new(to_u32(open.saturating_add(1))?, header.end);
        self.copy_to(inner.start as usize)?;
        self.copy_original(inner)?;
        self.cursor = header.end as usize;
        Ok(())
    }

    fn for_body(&mut self, clause_index: u32) -> Result<(), ProjectionError> {
        if !self.type_semantic {
            return Err(ProjectionError::StructuralMismatch);
        }
        let clause = self.overlay.clauses[clause_index as usize];
        if clause.role != ClauseRole::For
            || self.source.as_bytes().get(clause.body.start as usize) != Some(&b'{')
        {
            return Err(ProjectionError::StructuralMismatch);
        }
        self.copy_to(clause.body.start.saturating_add(1) as usize)?;
        let header = clause.for_header;
        if !header.index.is_empty() {
            self.output.push_str("\nlet ");
            self.copy_original(index_name(self.source.as_bytes(), header.index)?)?;
            self.output.push_str(" = 0;\n");
        }
        if !header.key.is_empty() {
            self.output.push_str("\nvoid (");
            self.copy_original(header.key)?;
            self.output.push_str(");\n");
        }
        Ok(())
    }

    /// Writes the `;` that a new statement-level markup opening implies, immediately before the
    /// opening so the authored `<` is still copied verbatim and every authored byte keeps its
    /// segment. Used for line-leading markup and for a sibling JSX statement after another JSX
    /// tree.
    /// Writes an `@case` or `@default` consequent `{ … }` as the only child of a marked element,
    /// so Oxfmt prints it as the expression container `@tsrx/core` reads, not as a block.
    fn case_expression_start(&mut self, expression: u32) -> Result<(), ProjectionError> {
        let span = self.case_expression(expression)?;
        self.copy_to(span.start as usize)?;
        write!(self.output, ";<{}Q{expression}>", self.prefix)
            .expect("writing to a String cannot fail");
        Ok(())
    }

    fn case_expression_end(&mut self, expression: u32) -> Result<(), ProjectionError> {
        let span = self.case_expression(expression)?;
        self.copy_to(span.end as usize)?;
        write!(self.output, "</{}Q{expression}>;", self.prefix)
            .expect("writing to a String cannot fail");
        Ok(())
    }

    fn case_expression(&self, expression: u32) -> Result<ByteSpan, ProjectionError> {
        let span = *self
            .overlay
            .case_expressions
            .get(expression as usize)
            .ok_or(ProjectionError::StructuralMismatch)?;
        let bytes = self.source.as_bytes();
        if span.end <= span.start
            || bytes.get(span.start as usize) != Some(&b'{')
            || bytes.get(span.end as usize - 1) != Some(&b'}')
        {
            return Err(ProjectionError::SourceChanged { offset: span.start });
        }
        Ok(span)
    }

    fn statement_boundary(&mut self, boundary: u32) -> Result<(), ProjectionError> {
        let offset = *self
            .overlay
            .statement_boundaries
            .get(boundary as usize)
            .ok_or(ProjectionError::StructuralMismatch)?;
        let start = offset as usize;
        if self.source.as_bytes().get(start) != Some(&b'<') {
            return Err(ProjectionError::SourceChanged { offset });
        }
        self.copy_to(start)?;
        self.output.push(';');
        Ok(())
    }

    /// `next` is where the next overlay action starts, to tell whether a dynamic tag expression
    /// holds nested TSRX.
    fn embedded(&mut self, token_index: u32, next: Option<u32>) -> Result<(), ProjectionError> {
        let token = self.overlay.embedded_tokens[token_index as usize];
        let span_start = token.span.start as usize;
        let span_end = token.span.end as usize;
        self.copy_to(span_start)?;
        match token.kind {
            EmbeddedKind::DynamicOpen => {
                let tag = self
                    .overlay
                    .dynamic_tags
                    .get(token.owner as usize)
                    .ok_or(ProjectionError::StructuralMismatch)?;
                if self.source.as_bytes().get(span_start..span_start + 2) != Some(b"<{")
                    || tag.expression.start < token.span.start + 2
                    || tag.expression.end + 1 != token.span.end
                    || self.source.as_bytes().get(tag.expression.end as usize) != Some(&b'}')
                {
                    return Err(ProjectionError::SourceChanged { offset: token.span.start });
                }
                let ordinal = self.dynamic_ordinal(token.owner)?;
                write!(self.output, "<{}D{ordinal} {}A{ordinal}_={{", self.prefix, self.prefix)
                    .expect("writing to a String cannot fail");
                // A nested dynamic tag, control block, or template has no TSX form inside the
                // expression, and an expression holding one is never an allowed tag form.
                let nested = next.is_some_and(|start| start < tag.expression.end)
                    || self
                        .overlay
                        .dynamic_tags
                        .get(token.owner as usize + 1)
                        .is_some_and(|inner| inner.opening.start < tag.expression.end);
                self.cursor = tag.expression.start as usize;
                if nested && self.record_segments {
                    self.placeholder(tag.expression)?;
                } else {
                    self.copy_original_with_fixability(tag.expression, tag.self_closing)?;
                }
                // Through the closing `}`, where an overlay entry nested in the expression ends.
                self.consumed = ByteSpan::new(tag.expression.start, tag.expression.end + 1);
                write!(self.output, "}} {}Z{ordinal}_={{null}}", self.prefix)
                    .expect("writing to a String cannot fail");
                self.cursor = span_end;
            }
            EmbeddedKind::DynamicClose => {
                if self.source.as_bytes().get(span_start..span_start + 3) != Some(b"</{")
                    || self.source.as_bytes().get(span_end.saturating_sub(1)) != Some(&b'>')
                {
                    return Err(ProjectionError::SourceChanged { offset: token.span.start });
                }
                let tag = self
                    .overlay
                    .dynamic_tags
                    .get(token.owner as usize)
                    .ok_or(ProjectionError::StructuralMismatch)?;
                let first = tag.first_closing_comment as usize;
                let end = first
                    .checked_add(tag.closing_comment_count as usize)
                    .ok_or(ProjectionError::SourceTooLarge)?;
                let comments = self
                    .overlay
                    .dynamic_comments
                    .get(first..end)
                    .ok_or(ProjectionError::StructuralMismatch)?;
                for comment in comments {
                    let comment_source = self
                        .source
                        .as_bytes()
                        .get(comment.start as usize..comment.end as usize)
                        .ok_or(ProjectionError::SourceChanged { offset: comment.start })?;
                    if comment.start < tag.closing_expression.start
                        || comment.end > tag.closing_expression.end
                        || (!comment_source.starts_with(b"//")
                            && !comment_source.starts_with(b"/*"))
                    {
                        return Err(ProjectionError::StructuralMismatch);
                    }
                    // The comment cannot stay inside the closing tag once the tag is restored from
                    // its authored bytes, so it moves in front of the tag as a comment-only
                    // expression child. Written into the projection as itself, Oxfmt formats it
                    // on the first pass like any other comment (a bare restore would be JSX text,
                    // rendered and re-formatted differently on the next pass).
                    self.output.push('{');
                    self.output.push_str(
                        std::str::from_utf8(comment_source).map_err(|_| {
                            ProjectionError::SourceChanged { offset: comment.start }
                        })?,
                    );
                    if comment_source.starts_with(b"//") {
                        self.output.push('\n');
                    }
                    self.output.push('}');
                }
                let ordinal = self.dynamic_ordinal(token.owner)?;
                write!(self.output, "</{}D{ordinal}>", self.prefix)
                    .expect("writing to a String cannot fail");
                self.consumed = token.span;
                self.cursor = span_end;
            }
            EmbeddedKind::StyleContent => {
                let style = self
                    .overlay
                    .style_blocks
                    .get(token.owner as usize)
                    .ok_or(ProjectionError::StructuralMismatch)?;
                if style.content != token.span {
                    return Err(ProjectionError::StructuralMismatch);
                }
                write!(self.output, "{{/*{}S{}__*/ null}}", self.prefix, token.owner)
                    .expect("writing to a String cannot fail");
                self.cursor = span_end;
            }
            EmbeddedKind::ScriptContent => {
                let script = self
                    .overlay
                    .script_blocks
                    .get(token.owner as usize)
                    .ok_or(ProjectionError::StructuralMismatch)?;
                if script.content != token.span {
                    return Err(ProjectionError::StructuralMismatch);
                }
                write!(self.output, "{{/*{}L{}__*/ null}}", self.prefix, token.owner)
                    .expect("writing to a String cannot fail");
                self.cursor = span_end;
            }
        }
        Ok(())
    }

    fn dynamic_ordinal(&self, owner: u32) -> Result<u32, ProjectionError> {
        self.dynamic_ordinals
            .get(owner as usize)
            .copied()
            .filter(|&ordinal| ordinal != NONE)
            .ok_or(ProjectionError::StructuralMismatch)
    }

    /// Writes an array literal as wide as the trimmed `span` in its place, mapped onto it and
    /// never fixable, so the dynamic tag report lands on the authored expression.
    fn placeholder(&mut self, span: ByteSpan) -> Result<(), ProjectionError> {
        let text = self
            .source
            .get(span.start as usize..span.end as usize)
            .ok_or(ProjectionError::SourceChanged { offset: span.start })?;
        let start = span.start as usize + (text.len() - text.trim_start().len());
        let width = text.trim().len();
        if width < 2 {
            return Err(ProjectionError::StructuralMismatch);
        }
        let projected = to_u32(self.output.len())?;
        self.output.push('[');
        self.output.extend(std::iter::repeat_n(' ', width - 2));
        self.output.push(']');
        self.segments.push(ProjectionSegment {
            projected: ByteSpan::new(projected, to_u32(self.output.len())?),
            original_start: to_u32(start)?,
            fixable: false,
        });
        while self
            .overlay
            .jsx_text_comments
            .get(self.text_comment)
            .is_some_and(|comment| comment.start < span.end)
        {
            self.text_comment += 1;
        }
        while self.overlay.jsx_text_gts.get(self.text_gt).is_some_and(|gt| *gt < span.end) {
            self.text_gt += 1;
        }
        Ok(())
    }

    fn parser_shorthand(&mut self, attribute_index: u32) -> Result<(), ProjectionError> {
        let attribute = *self
            .overlay
            .parser_shorthand_attributes
            .get(attribute_index as usize)
            .ok_or(ProjectionError::StructuralMismatch)?;
        let bytes = self.source.as_bytes();
        if attribute.span.start >= attribute.identifier.start
            || attribute.identifier.end >= attribute.span.end
            || bytes.get(attribute.span.start as usize) != Some(&b'{')
            || bytes.get(attribute.span.end.saturating_sub(1) as usize) != Some(&b'}')
        {
            return Err(ProjectionError::StructuralMismatch);
        }
        let name = self
            .source
            .get(attribute.identifier.start as usize..attribute.identifier.end as usize)
            .ok_or(ProjectionError::SourceChanged { offset: attribute.identifier.start })?;
        self.copy_to(attribute.span.start as usize)?;
        // `<a{b} />` glues the shorthand to the tag name, which the scaffold name must not join.
        if !self.output.ends_with(|character: char| {
            character.is_ascii_whitespace() || matches!(character, '\u{2028}' | '\u{2029}')
        }) {
            self.output.push(' ');
        }
        // The type lane names the attribute as the author did, so the checker sees `name={name}`.
        // A name with an escape is no JSX attribute name, so it takes the scaffold name.
        if self.type_semantic && !name.contains('\\') {
            self.output.push_str(name);
            self.output.push('=');
        } else {
            write!(self.output, "{}V{attribute_index}_=", self.prefix)
                .expect("writing to a String cannot fail");
        }
        if shorthand_name_is_reserved(name.as_bytes()) {
            // TSX can't read a reserved word as the container's identifier. The lint and type
            // lanes write `undefined`; the formatter lane writes a marker its lift turns back.
            self.copy_original(ByteSpan::new(attribute.span.start, attribute.identifier.start))?;
            if self.record_segments {
                self.output.push_str(SHORTHAND_RESERVED_NAME_STAND_IN);
            } else {
                write!(self.output, "{}U{attribute_index}_", self.prefix)
                    .expect("writing to a String cannot fail");
            }
            self.copy_original(ByteSpan::new(attribute.identifier.end, attribute.span.end))?;
        } else {
            self.copy_original(attribute.span)?;
        }
        self.cursor = attribute.span.end as usize;
        Ok(())
    }
}

pub(super) fn build_projection(
    source: &str,
    overlay: &Overlay,
    record_segments: bool,
    rewrites: &[Rewrite],
) -> Result<BuiltProjection, ProjectionError> {
    let purpose = ProjectionPurpose::Syntax;
    build_projection_with_purpose(source, overlay, record_segments, purpose, rewrites)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProjectionPurpose {
    Syntax,
    Types,
}

struct PendingActions<'a> {
    overlay: &'a Overlay,
    wrappers: &'a [Action],
    try_ends: &'a [Action],
    code_block_ends: &'a [Action],
    function_body_ends: &'a [Action],
    headers: &'a [Action],
    case_expression_ends: &'a [Action],
    case_expressions: usize,
    wrapper: usize,
    try_end: usize,
    code_block_end: usize,
    function_body_end: usize,
    token: usize,
    header: usize,
    embedded: usize,
    shorthand: usize,
    statement_boundary: usize,
    case_expression_start: usize,
    case_expression_end: usize,
}

impl<'a> PendingActions<'a> {
    fn new(
        overlay: &'a Overlay,
        wrappers: &'a [Action],
        try_ends: &'a [Action],
        code_block_ends: &'a [Action],
        function_body_ends: &'a [Action],
        headers: &'a [Action],
        case_expression_ends: &'a [Action],
    ) -> Self {
        Self {
            overlay,
            wrappers,
            try_ends,
            code_block_ends,
            function_body_ends,
            headers,
            case_expression_ends,
            case_expressions: case_expression_ends.len(),
            wrapper: 0,
            try_end: 0,
            code_block_end: 0,
            function_body_end: 0,
            token: 0,
            header: 0,
            embedded: 0,
            shorthand: 0,
            statement_boundary: 0,
            case_expression_start: 0,
            case_expression_end: 0,
        }
    }

    fn next(&self) -> Result<Option<Action>, ProjectionError> {
        let token = (self.token < self.overlay.tokens.len())
            .then(|| to_u32(self.token).map(Action::Token))
            .transpose()?;
        let embedded = (self.embedded < self.overlay.embedded_tokens.len())
            .then(|| to_u32(self.embedded).map(Action::Embedded))
            .transpose()?;
        let shorthand = (self.shorthand < self.overlay.parser_shorthand_attributes.len())
            .then(|| to_u32(self.shorthand).map(Action::ParserShorthand))
            .transpose()?;
        let statement_boundary = (self.statement_boundary
            < self.overlay.statement_boundaries.len())
        .then(|| to_u32(self.statement_boundary).map(Action::StatementBoundary))
        .transpose()?;
        let case_expression_start = (self.case_expression_start < self.case_expressions)
            .then(|| to_u32(self.case_expression_start).map(Action::CaseExpressionStart))
            .transpose()?;
        Ok([
            self.case_expression_ends.get(self.case_expression_end).copied(),
            case_expression_start,
            self.wrappers.get(self.wrapper).copied(),
            self.try_ends.get(self.try_end).copied(),
            self.code_block_ends.get(self.code_block_end).copied(),
            self.function_body_ends.get(self.function_body_end).copied(),
            token,
            self.headers.get(self.header).copied(),
            embedded,
            shorthand,
            statement_boundary,
        ]
        .into_iter()
        .flatten()
        .min_by_key(|action| action.key(self.overlay)))
    }

    fn apply(&mut self, builder: &mut Builder<'_>, action: Action) -> Result<(), ProjectionError> {
        match action {
            Action::TryEnd(_) => self.try_end += 1,
            Action::ParserCodeBlockEnd(_) => self.code_block_end += 1,
            Action::FunctionBodyEnd(_) => self.function_body_end += 1,
            Action::WrapperEnd(_) | Action::WrapperStart(_) => self.wrapper += 1,
            Action::Token(_) => self.token += 1,
            Action::Header { .. } | Action::ForBody(_) => self.header += 1,
            Action::Embedded(_) => self.embedded += 1,
            Action::ParserShorthand(_) => self.shorthand += 1,
            Action::StatementBoundary(_) => self.statement_boundary += 1,
            Action::CaseExpressionStart(_) => self.case_expression_start += 1,
            Action::CaseExpressionEnd(_) => self.case_expression_end += 1,
        }
        let (position, _) = action.key(self.overlay);
        if builder.consumed.start <= position && position < builder.consumed.end {
            return Ok(());
        }
        match action {
            Action::TryEnd(node) => builder.try_end(node),
            Action::ParserCodeBlockEnd(block) => builder.parser_code_block_end(block),
            Action::FunctionBodyEnd(body) => builder.function_body_end(body),
            Action::WrapperEnd(node) => builder.wrapper_end(node),
            Action::WrapperStart(node) => builder.wrapper_start(node),
            Action::Token(token) => builder.token(token),
            Action::Header { clause, ordinal } => builder.header(clause, ordinal),
            Action::ForBody(clause) => builder.for_body(clause),
            Action::Embedded(token) => {
                let next = self.next()?.map(|next| next.key(self.overlay).0);
                builder.embedded(token, next)
            }
            Action::ParserShorthand(attribute) => builder.parser_shorthand(attribute),
            Action::StatementBoundary(boundary) => builder.statement_boundary(boundary),
            Action::CaseExpressionStart(expression) => builder.case_expression_start(expression),
            Action::CaseExpressionEnd(expression) => builder.case_expression_end(expression),
        }
    }
}

pub(super) fn build_projection_with_purpose(
    source: &str,
    overlay: &Overlay,
    record_segments: bool,
    purpose: ProjectionPurpose,
    rewrites: &[Rewrite],
) -> Result<BuiltProjection, ProjectionError> {
    validate_overlay_source(source, overlay)?;
    // A comment swallowed an element's closing tag. `@tsrx/core` rejects the source, and no
    // tooling lane rewrites authored markup to close it.
    if let Some(close) = overlay.implicit_closes.first() {
        return Err(ProjectionError::UnclosedTag {
            offset: close.offset,
            name: source
                .get(close.name.start as usize..close.name.end as usize)
                .unwrap_or_default()
                .to_owned(),
        });
    }
    let prefix = collision_free_prefix(source)?;
    let gt_stand_in = text_gt_stand_in(source, overlay, record_segments)?;
    let (wrapper_actions, wrappers) = build_wrapper_actions(overlay)?;

    let (try_end_actions, tries) = build_try_actions(source, overlay)?;

    let (header_actions, headers) =
        build_header_actions(overlay, purpose == ProjectionPurpose::Types)?;
    let mut parser_code_block_end_actions = overlay
        .parser_code_blocks
        .iter()
        .enumerate()
        .map(|(index, _)| to_u32(index).map(Action::ParserCodeBlockEnd))
        .collect::<Result<Vec<_>, _>>()?;
    parser_code_block_end_actions.sort_unstable_by_key(|action| action.key(overlay));
    // Only the type lane gives a function body a return; every other lane copies it as written.
    let mut function_body_end_actions = if purpose == ProjectionPurpose::Types {
        (0..overlay.function_body_ends.len())
            .map(|index| to_u32(index).map(Action::FunctionBodyEnd))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };
    function_body_end_actions.sort_unstable_by_key(|action| action.key(overlay));
    // Only the formatter lane: the other lanes read the braces as a block, which types and lints
    // the expression inside the same way.
    let mut case_expression_end_actions = if record_segments {
        Vec::new()
    } else {
        (0..overlay.case_expressions.len())
            .map(|index| to_u32(index).map(Action::CaseExpressionEnd))
            .collect::<Result<Vec<_>, _>>()?
    };
    case_expression_end_actions.sort_unstable_by_key(|action| action.key(overlay));

    let mut builder = Builder::new(
        source,
        overlay,
        &prefix,
        record_segments,
        purpose == ProjectionPurpose::Types,
        gt_stand_in,
        rewrites,
    );
    // Only a tag with its own opening token is written, so the scaffolds are numbered densely.
    let mut dynamic_offsets = Vec::new();
    builder.dynamic_ordinals = vec![NONE; overlay.dynamic_tags.len()];
    for token in &overlay.embedded_tokens {
        if token.kind == EmbeddedKind::DynamicOpen {
            let tag = overlay
                .dynamic_tags
                .get(token.owner as usize)
                .ok_or(ProjectionError::StructuralMismatch)?;
            builder.dynamic_ordinals[token.owner as usize] = to_u32(dynamic_offsets.len())?;
            dynamic_offsets.push(tag.expression.start);
        }
    }
    let mut pending = PendingActions::new(
        overlay,
        &wrapper_actions,
        &try_end_actions,
        &parser_code_block_end_actions,
        &function_body_end_actions,
        &header_actions,
        &case_expression_end_actions,
    );
    while let Some(action) = pending.next()? {
        pending.apply(&mut builder, action)?;
    }
    let body_returns = std::mem::take(&mut builder.body_returns);
    let (mut mapped, written_rewrites) = builder.finish()?;
    mapped.synthetic_generator_spans = overlay
        .nodes
        .iter()
        .filter(|node| node.context != ControlContext::Statement || node.kind == ControlKind::Try)
        .map(|node| node.span)
        .collect();
    if record_segments && !dynamic_offsets.is_empty() {
        mapped.dynamic_prefix = Some(prefix.clone());
        mapped.dynamic_count = to_u32(dynamic_offsets.len())?;
        mapped.dynamic_offsets = dynamic_offsets;
    }
    Ok(BuiltProjection {
        mapped,
        prefix,
        gt_stand_in,
        wrappers,
        headers,
        tries,
        body_returns,
        written_rewrites,
    })
}

/// What a projection writes for each `>` in JSX text, which TSX rejects and `@tsrx/core` reads as
/// text: a character TSX reads as text too. The lint and type lanes map only authored segments
/// back, so they write the parser's one-byte stand-in. The formatter lane's lift has to find each
/// one again after Oxfmt moved it, so it writes a private-use character the source never holds.
fn text_gt_stand_in(
    source: &str,
    overlay: &Overlay,
    record_segments: bool,
) -> Result<char, ProjectionError> {
    let parser = PARSER_JSX_TEXT_GT_STAND_IN.chars().next().unwrap_or('-');
    if record_segments || overlay.jsx_text_gts.is_empty() {
        return Ok(parser);
    }
    ('\u{E000}'..='\u{F8FF}')
        .find(|candidate| !source.contains(*candidate))
        .ok_or(ProjectionError::MarkerSpaceExhausted)
}

/// The name inside an `index` value. The scanner has already checked that the value is one
/// identifier inside balanced parentheses, whitespace, and comments (`index (i)`), and the type
/// lane declares it with `let`, which takes the bare name only.
fn index_name(source: &[u8], index: ByteSpan) -> Result<ByteSpan, ProjectionError> {
    let end = index.end as usize;
    let mut start = index.start as usize;
    while start < end {
        match source[start] {
            b'(' => start += 1,
            byte if byte.is_ascii_whitespace() => start += 1,
            _ if unicode_line_terminator_at(source, start) => start += 3,
            b'/' if source.get(start + 1) == Some(&b'*') => {
                start = source[start + 2..end]
                    .windows(2)
                    .position(|pair| pair == b"*/")
                    .map_or(end, |close| start + close + 4);
            }
            b'/' if source.get(start + 1) == Some(&b'/') => {
                start = (start..end)
                    .find(|&at| {
                        matches!(source[at], b'\n' | b'\r')
                            || unicode_line_terminator_at(source, at)
                    })
                    .unwrap_or(end);
            }
            _ => break,
        }
    }
    let name_end = (start..end)
        .find(|&at| {
            source[at].is_ascii_whitespace()
                || matches!(source[at], b'/' | b')')
                || unicode_line_terminator_at(source, at)
        })
        .unwrap_or(end);
    Ok(ByteSpan::new(to_u32(start)?, to_u32(name_end)?))
}

/// U+2028 and U+2029, the line terminators the scanner skips as trivia beside LF and CR.
fn unicode_line_terminator_at(source: &[u8], at: usize) -> bool {
    matches!(source.get(at..at + 3), Some([0xe2, 0x80, 0xa8 | 0xa9]))
}

fn build_wrapper_actions(
    overlay: &Overlay,
) -> Result<(Vec<Action>, Vec<WrapperManifest>), ProjectionError> {
    let mut actions = Vec::with_capacity(overlay.nodes.len().saturating_mul(2));
    let mut manifests = Vec::new();
    let mut active = Vec::with_capacity(8);
    for (index, node) in overlay.nodes.iter().enumerate() {
        while active
            .last()
            .is_some_and(|&active: &u32| overlay.nodes[active as usize].span.end <= node.span.start)
        {
            let active = active.pop().ok_or(ProjectionError::StructuralMismatch)?;
            actions.push(Action::WrapperEnd(active));
        }
        if node.context != ControlContext::Statement {
            let node_index = to_u32(index)?;
            if active
                .last()
                .is_some_and(|&active| node.span.end > overlay.nodes[active as usize].span.end)
            {
                return Err(ProjectionError::StructuralMismatch);
            }
            actions.push(Action::WrapperStart(node_index));
            active.push(node_index);
            manifests.push(WrapperManifest { node: node_index, context: node.context });
        }
    }
    while let Some(active) = active.pop() {
        actions.push(Action::WrapperEnd(active));
    }
    Ok((actions, manifests))
}

fn build_header_actions(
    overlay: &Overlay,
    type_semantic: bool,
) -> Result<(Vec<Action>, Vec<HeaderManifest>), ProjectionError> {
    let mut actions = Vec::new();
    let mut manifests = Vec::new();
    for node in &overlay.nodes {
        let mut clause_index = node.first_clause;
        while clause_index != NONE {
            let clause = overlay.clauses[clause_index as usize];
            if clause.for_header.annotated || type_semantic && clause.role == ClauseRole::For {
                let ordinal = to_u32(manifests.len())?;
                actions.push(Action::Header { clause: clause_index, ordinal });
                if clause.for_header.annotated {
                    manifests.push(HeaderManifest {
                        ordinal,
                        has_index: !clause.for_header.index.is_empty(),
                        has_key: !clause.for_header.key.is_empty(),
                    });
                }
                if type_semantic
                    && (!clause.for_header.index.is_empty() || !clause.for_header.key.is_empty())
                {
                    actions.push(Action::ForBody(clause_index));
                }
            }
            clause_index = clause.next;
        }
    }
    Ok((actions, manifests))
}

fn build_try_actions(
    source: &str,
    overlay: &Overlay,
) -> Result<(Vec<Action>, Vec<TryManifest>), ProjectionError> {
    let mut actions = Vec::new();
    let mut manifests = Vec::new();
    let mut active = Vec::with_capacity(8);
    for (index, node) in overlay.nodes.iter().enumerate() {
        while active.last().is_some_and(|&node_index: &u32| {
            overlay.nodes[node_index as usize].span.end <= node.span.start
        }) {
            actions.push(Action::TryEnd(active.pop().ok_or(ProjectionError::StructuralMismatch)?));
        }
        if node.kind != ControlKind::Try {
            continue;
        }
        let node_index = to_u32(index)?;
        let mut flags = 0;
        let mut clause_index = node.first_clause;
        while clause_index != NONE {
            let clause = overlay.clauses[clause_index as usize];
            match clause.role {
                ClauseRole::Pending => flags |= TryManifest::HAS_PENDING,
                ClauseRole::Catch => {
                    flags |= TryManifest::HAS_CATCH;
                    if !clause.header.is_empty() {
                        flags |= TryManifest::CATCH_HAS_HEADER;
                    }
                }
                _ => {}
            }
            clause_index = clause.next;
        }
        if flags & (TryManifest::HAS_PENDING | TryManifest::HAS_CATCH) == 0 {
            return Err(ProjectionError::StructuralMismatch);
        }
        if source.as_bytes()[node.span.end as usize..]
            .iter()
            .find(|byte| !byte.is_ascii_whitespace())
            == Some(&b';')
        {
            flags |= TryManifest::AUTHORED_SEMICOLON;
        }
        active.push(node_index);
        manifests.push(TryManifest { node: node_index, context: node.context, flags });
    }
    while let Some(node) = active.pop() {
        actions.push(Action::TryEnd(node));
    }
    Ok((actions, manifests))
}

#[cfg(all(test, target_pointer_width = "64"))]
mod layout_tests {
    use std::mem::size_of;

    use super::Action;

    #[test]
    fn action_layout_remains_compact() {
        assert_eq!(size_of::<Action>(), 12);
    }
}
