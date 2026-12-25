//! What the linter reads: each component as a function of one props object, as `@tsrx/core` compiles
//! it.
//!
//! ```text
//! component Card('data-x' as x: string, title: string = 'a', ...rest: P) renders B { … }
//! function Card({'data-x': x, title = 'a', ...rest}: {'data-x': string;title?: string;}
//!   & Rest<P, 'data-x' | "title">): Component<typeof B> { … }
//! ```
//!
//! Every authored token but the types keeps its order. The types follow the pattern, so a report on
//! one of them is behind the reports on the names after it.

use super::{Piece, Rewrite};
use crate::{
    component_syntax::{
        ComponentDeclaration, ComponentParameter, ComponentParameterKind, RendersOperator,
        RendersReading, RendersSign, authored_name, operand_label, operand_names,
    },
    model::{ByteSpan, Overlay},
    trivia::next_token,
};

/// The helper types, each behind the projection's prefix.
pub(in crate::projection) const COMPONENT: &str = "Component";
pub(in crate::projection) const REST: &str = "RestProps";
pub(in crate::projection) const NAMED: &str = "Named";

pub(in crate::projection) const fn render_type(sign: RendersSign) -> &'static str {
    match sign {
        RendersSign::One => "Renders",
        RendersSign::Optional => "RendersMaybe",
        RendersSign::Many => "RendersMany",
    }
}

/// The rewrites for the linter's projections. With `return_types`, a component without a clause has
/// a return type too, since it can't be written: a rule that asks for one has nothing to report.
pub(in crate::projection) fn function_rewrites(
    source: &str,
    overlay: &Overlay,
    return_types: bool,
) -> Vec<Rewrite> {
    let components = overlay.components();
    let writer = FunctionLane { source, type_parameters: &components.type_parameters };
    let mut rewrites = Vec::new();
    // A default can have a component in it, whose parameters come between.
    let mut parameters = components.parameters.clone();
    parameters.sort_by_key(|parameter| parameter.component);
    let mut parameters = parameters.as_slice();
    for (index, declaration) in components.declarations.iter().enumerate() {
        let count = parameters.partition_point(|parameter| parameter.component as usize <= index);
        let (own, others) = parameters.split_at(count);
        parameters = others;
        let has_clause = components.renders.iter().any(|renders| {
            renders.reading == RendersReading::Clause
                && declaration.parameters.end <= renders.word
                && renders.word < declaration.body.start
        });
        writer.header(declaration, own, return_types && !has_clause, &mut rewrites);
    }
    let operators = components.renders.iter().filter(|renders| renders.reading.is_operator());
    rewrites.extend(operators.map(|renders| writer.operator(renders)));
    rewrites.sort_by_key(|rewrite| rewrite.span.start);
    rewrites
}

struct FunctionLane<'a> {
    source: &'a str,
    type_parameters: &'a [u32],
}

impl FunctionLane<'_> {
    fn text(&self, span: ByteSpan) -> &str {
        self.source.get(span.start as usize..span.end as usize).unwrap_or_default()
    }

    fn header(
        &self,
        declaration: &ComponentDeclaration,
        parameters: &[ComponentParameter],
        with_return_type: bool,
        rewrites: &mut Vec<Rewrite>,
    ) {
        let keyword = declaration.keyword;
        rewrites.push(Rewrite {
            span: ByteSpan::new(keyword, keyword + 9),
            pieces: vec![Piece::text("function")],
        });
        let open = ByteSpan::new(declaration.parameters.start, declaration.parameters.start + 1);
        let close = ByteSpan::new(declaration.parameters.end - 1, declaration.parameters.end);
        let mut end = Vec::new();
        match parameters {
            [] => {}
            // The props themselves.
            [ComponentParameter { kind: ComponentParameterKind::Rest, name, .. }] => {
                let local = self.next_token(name.end);
                rewrites.push(Rewrite {
                    span: ByteSpan::new(name.start, local),
                    pieces: vec![Piece::Copy(ByteSpan::new(name.end, local))],
                });
            }
            _ => {
                rewrites.push(Rewrite {
                    span: open,
                    pieces: vec![Piece::Keep(open), Piece::text("{")],
                });
                for parameter in parameters {
                    self.parameter(parameter, rewrites);
                }
                self.props_type(parameters, &mut end);
            }
        }
        end.push(Piece::Keep(close));
        if with_return_type {
            end.extend([Piece::text(": "), Piece::Helper(COMPONENT)]);
        }
        rewrites.push(Rewrite { span: close, pieces: end });
    }

    /// One property of the pattern: the parameter without its type, but with the comments around it.
    fn parameter(&self, parameter: &ComponentParameter, rewrites: &mut Vec<Rewrite>) {
        let ComponentParameter { name, binding, .. } = *parameter;
        let local = match parameter.kind {
            ComponentParameterKind::Rest => self.next_token(name.end),
            _ => parameter.local,
        };
        let before_annotation = parameter.optional_end.map_or_else(
            || vec![Piece::Copy(ByteSpan::new(binding.end, binding.annotation.start))],
            |end| {
                vec![
                    Piece::Copy(ByteSpan::new(binding.end, end - 1)),
                    Piece::Copy(ByteSpan::new(end, binding.annotation.start)),
                ]
            },
        );
        let first = self.source.as_bytes().get(local as usize);
        let is_pattern = matches!(first, Some(b'{' | b'['));
        let mut start = vec![];
        let mut start_end = local;
        let mut end_start = binding.end;
        match parameter.kind {
            ComponentParameterKind::Shorthand => {}
            ComponentParameterKind::Renamed => {
                let keyword = self.next_token(name.end);
                start = vec![
                    Piece::Keep(name),
                    Piece::Copy(ByteSpan::new(name.end, keyword)),
                    Piece::text(":"),
                    Piece::Copy(ByteSpan::new(keyword + 2, local)),
                ];
            }
            // A pattern can't follow the `...` in an object pattern, so its properties take its
            // place.
            ComponentParameterKind::Rest if first == Some(&b'{') => {
                start = vec![Piece::Copy(ByteSpan::new(name.end, local))];
                start_end += 1;
                end_start -= 1;
            }
            ComponentParameterKind::Rest if is_pattern => {
                start = vec![
                    Piece::Helper(REST),
                    Piece::text(":"),
                    Piece::Copy(ByteSpan::new(name.end, local)),
                ];
            }
            ComponentParameterKind::Rest => {
                start = vec![Piece::Keep(name), Piece::Copy(ByteSpan::new(name.end, local))];
            }
        }
        if !is_pattern {
            start.push(Piece::Keep(ByteSpan::new(local, binding.end)));
            start_end = binding.end;
        }
        rewrites.push(Rewrite { span: ByteSpan::new(name.start, start_end), pieces: start });
        let mut end = ByteSpan::new(end_start, binding.annotation.end);
        let mut pieces = before_annotation;
        let next = self.next_token(end.end);
        if self.source.as_bytes().get(next as usize) == Some(&b'=') {
            // Without its default, the prop would be another one.
            pieces.push(Piece::Copy(ByteSpan::new(end.end, next)));
            end.end = next + 1;
            pieces.push(Piece::Keep(ByteSpan::new(next, end.end)));
        }
        rewrites.push(Rewrite { span: end, pieces });
    }

    fn next_token(&self, at: u32) -> u32 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "an offset in a source whose length fits in 32 bits"
        )]
        let next = next_token(self.source, at as usize) as u32;
        next
    }

    /// The end of the pattern, and the type of the props.
    fn props_type(&self, parameters: &[ComponentParameter], pieces: &mut Vec<Piece>) {
        let annotation = |parameter: &ComponentParameter| {
            let ByteSpan { start, end } = parameter.binding.annotation;
            Piece::Type(ByteSpan::new(start + 1, end))
        };
        pieces.push(Piece::text("}: {"));
        let mut names = Vec::new();
        for parameter in parameters {
            let name = self.text(parameter.name);
            if parameter.kind == ComponentParameterKind::Rest {
                pieces.extend([
                    Piece::text("} & "),
                    Piece::Helper(REST),
                    Piece::text("<"),
                    annotation(parameter),
                    Piece::Text(format!(", {}>", names.join(" | "))),
                ]);
                return;
            }
            let has_default = {
                let next = self.next_token(parameter.binding.annotation.end);
                self.source.as_bytes().get(next as usize) == Some(&b'=')
            };
            let is_optional = has_default || parameter.optional_end.is_some();
            let colon = if is_optional { "?:" } else { ":" };
            pieces.extend([
                Piece::Text(format!("{name}{colon}")),
                annotation(parameter),
                Piece::text(";"),
            ]);
            names.push(if name.starts_with(['\'', '"']) {
                name.to_owned()
            } else {
                format!("\"{}\"", authored_name(name))
            });
        }
        pieces.push(Piece::text("}"));
    }

    /// A render type as a reference to a helper type, which takes the components' own types. The
    /// text beside them is what TypeScript shows.
    fn operator(&self, renders: &RendersOperator) -> Rewrite {
        let mut pieces = Vec::new();
        let helper = if renders.reading == RendersReading::Clause {
            pieces.push(Piece::text(": "));
            COMPONENT
        } else {
            render_type(renders.sign)
        };
        pieces.extend([Piece::Helper(helper), Piece::text("<")]);
        #[expect(clippy::cast_possible_truncation, reason = "the longest is `renders?`")]
        let word_end = renders.word + renders.sign.authored_len() as u32;
        let operand = renders.operand;
        let label = format!("<\"{}\", ", operand_label(self.text(operand)));
        pieces.extend([Piece::Helper(NAMED), Piece::Text(label)]);
        pieces.push(Piece::Copy(ByteSpan::new(word_end, operand.start)));
        let mut copied = operand.start;
        for (start, _) in operand_names(self.text(operand)) {
            #[expect(clippy::cast_possible_truncation, reason = "an offset in the operand")]
            let start = operand.start + start as u32;
            let is_string =
                matches!(self.source.as_bytes().get(start as usize), Some(b'\'' | b'"'));
            if !is_string && self.type_parameters.binary_search(&start).is_err() {
                pieces.push(Piece::Keep(ByteSpan::new(copied, start)));
                pieces.push(Piece::text("typeof "));
                copied = start;
            }
        }
        pieces.push(Piece::Keep(ByteSpan::new(copied, operand.end)));
        pieces.push(Piece::text(">>"));
        Rewrite { span: ByteSpan::new(renders.word, operand.end), pieces }
    }
}
