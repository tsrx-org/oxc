use std::{borrow::Cow, fmt::Write as _};

use crate::{
    component_syntax::{ComponentParameterKind, ComponentSyntax, RendersReading, RendersSign},
    diagnostics::ProjectionError,
    model::{ControlContext, ControlKind, Overlay},
};

use super::{
    builder::{ProjectionPurpose, build_projection_with_purpose},
    components::{COMPONENT, NAMED, REST, function_rewrites, render_type},
    mapping::TypeProjection,
    marker::is_marker_nonce,
    parser_overlay,
};

/// Builds the Rust-native TypeScript-Go projection.
///
/// Synthetic helpers are declared after the projected module. Code before them can still be at
/// another offset than in the syntax-lint projection, which has no `return` at the end of a body
/// `@{ … }`, for one. [`crate::MappedProjection::project_range`] finds an authored range there.
/// A base [`crate::scan`] overlay is upgraded for compatibility; hot paths
/// should pass [`crate::scan_for_parser`] output.
///
/// # Errors
///
/// Returns an error for a stale overlay or a projection scaffold collision.
pub fn project_for_types(
    source: &str,
    overlay: &Overlay,
) -> Result<TypeProjection, ProjectionError> {
    let overlay = parser_overlay(source, overlay)?;
    let overlay = overlay.as_ref();
    let rewrites = function_rewrites(source, overlay, false);
    let built =
        build_projection_with_purpose(source, overlay, true, ProjectionPurpose::Types, &rewrites)?;
    let mut projected = built.mapped.projected;
    append_type_helper_declarations(&mut projected, overlay, &built.prefix);
    append_component_types(&mut projected, overlay.components(), &built.prefix);
    Ok(TypeProjection {
        projected,
        segments: built.mapped.segments,
        body_returns: built.body_returns,
    })
}

fn append_type_helper_declarations(output: &mut String, overlay: &Overlay, prefix: &str) {
    if overlay.nodes.is_empty()
        && overlay.dynamic_tags.is_empty()
        && overlay.clauses.iter().all(|clause| !clause.for_header.annotated)
    {
        return;
    }
    output.push_str("\n/* OXC for TSRX type-only projection helpers. */\n");
    for (index, node) in overlay.nodes.iter().enumerate() {
        if node.context != ControlContext::Statement {
            writeln!(output, "declare function {prefix}W{index}_<T>(value: T, end: unknown): any;")
                .expect("writing to a String cannot fail");
            writeln!(output, "declare const {prefix}E{index}_: unique symbol;")
                .expect("writing to a String cannot fail");
        }
        if node.kind == ControlKind::Try {
            writeln!(
                output,
                "declare function {prefix}T{index}_(value: {{ {prefix}B{index}_(): AsyncGenerator<unknown>; {prefix}P{index}_?(): AsyncGenerator<unknown>; {prefix}C{index}_?(error: unknown, reset: () => void): AsyncGenerator<unknown>; }}, end: unknown): any;"
            )
            .expect("writing to a String cannot fail");
            writeln!(output, "declare const {prefix}TE{index}_: unique symbol;")
                .expect("writing to a String cannot fail");
        }
    }
    for (ordinal, clause) in
        overlay.clauses.iter().filter(|clause| clause.for_header.annotated).enumerate()
    {
        writeln!(
            output,
            "declare function {prefix}H{ordinal}_<T>(value: T, ...metadata: unknown[]): T;"
        )
        .expect("writing to a String cannot fail");
        if !clause.for_header.index.is_empty() {
            writeln!(output, "declare function {prefix}IH{ordinal}_<T>(value: T): T;")
                .expect("writing to a String cannot fail");
        }
        if !clause.for_header.key.is_empty() {
            writeln!(output, "declare function {prefix}KH{ordinal}_<T>(value: T): T;")
                .expect("writing to a String cannot fail");
        }
        writeln!(output, "declare const {prefix}HE{ordinal}_: unique symbol;")
            .expect("writing to a String cannot fail");
    }
    for index in 0..overlay.dynamic_tags.len() {
        writeln!(output, "declare const {prefix}D{index}: any;")
            .expect("writing to a String cannot fail");
    }
}

/// Declares the types that stand for component syntax.
///
/// A render type is an element, whichever component it names: `tsrx-tsc` and the editor check that
/// it is one of these. The authored text is in the type, so two render types aren't the same type,
/// and either can be used for the other. [`readable_types`] shows it in a message. A component's clause is `any`, as is a body `@{ … }`,
/// because a framework may not take everything a clause allows for what a component returns.
fn append_component_types(output: &mut String, components: &ComponentSyntax, prefix: &str) {
    if components.declarations.is_empty() && components.renders.is_empty() {
        return;
    }
    let mut declare = |declaration: std::fmt::Arguments<'_>| {
        output.write_fmt(declaration).expect("writing to a String cannot fail");
    };
    let has = |reading: RendersReading| {
        components.renders.iter().any(|renders| renders.reading == reading)
    };
    if has(RendersReading::Clause) || has(RendersReading::Operator) {
        declare(format_args!("\ntype {prefix}{NAMED}<N extends string, T> = N;"));
    }
    if has(RendersReading::Clause) {
        declare(format_args!("\ntype {prefix}{COMPONENT}<T> = any;"));
    }
    if has(RendersReading::Operator) {
        let [one, maybe, many] =
            [RendersSign::One, RendersSign::Optional, RendersSign::Many].map(render_type);
        declare(format_args!(
            "\nconst {prefix}element = <></>;\n\
             type {prefix}{one}<N> = typeof {prefix}element & {{ readonly {prefix}?: N extends never ? any : any }};\n\
             type {prefix}{maybe}<N> = {prefix}{one}<N> | null | undefined | false;\n\
             type {prefix}{many}<N> = {prefix}{maybe}<N> | {prefix}{many}<N>[];"
        ));
    }
    let has_named = |rest: &crate::ComponentParameter| {
        components.parameters.iter().any(|parameter| {
            parameter.component == rest.component && parameter.kind != ComponentParameterKind::Rest
        })
    };
    let mut rests = components
        .parameters
        .iter()
        .filter(|parameter| parameter.kind == ComponentParameterKind::Rest);
    if rests.any(has_named) {
        // `@tsrx/core`'s type for a rest prop: its type without the props that have names.
        declare(format_args!(
            "\ntype {prefix}{REST}<P, K extends PropertyKey> = P extends unknown\n\
             ? K & keyof P extends never ? P : {{ [N in keyof P as globalThis.Exclude<N, K>]: P[N] }}\n\
             : never;"
        ));
    }
}

/// Writes the types that a type projection adds for component syntax as the source has them, in a
/// message of TypeScript's.
#[must_use]
pub fn readable_types(message: &str) -> Cow<'_, str> {
    let mut readable = String::new();
    let mut copied = 0;
    for (at, _) in message.match_indices("_t") {
        let Some((end, text)) = readable_type(&message[at..]) else {
            continue;
        };
        if at >= copied {
            readable.push_str(&message[copied..at]);
            readable.push_str(&text);
            copied = at + end;
        }
    }
    if copied == 0 {
        return Cow::Borrowed(message);
    }
    readable.push_str(&message[copied..]);
    Cow::Owned(readable)
}

/// The authored form of the added type at the start of `text`, and the length of what it replaces.
fn readable_type(text: &str) -> Option<(usize, String)> {
    let (nonce, name) = text.strip_prefix("_t")?.split_once('_')?;
    if !is_marker_nonce(nonce) {
        return None;
    }
    if let Some(after) = name.strip_prefix(REST).filter(|after| after.starts_with('<')) {
        return Some((text.len() - after.len(), "Omit".to_owned()));
    }
    let signs = [RendersSign::Many, RendersSign::Optional, RendersSign::One];
    signs.into_iter().find_map(|sign| {
        let operand = name.strip_prefix(render_type(sign))?.strip_prefix("<\"")?;
        let (operand, after) = operand.split_once("\">")?;
        Some((text.len() - after.len(), format!("{} {operand}", sign.operator())))
    })
}

#[cfg(test)]
mod tests {
    use super::readable_types;

    #[test]
    fn a_message_shows_the_types_as_they_are_written() {
        for (message, readable) in [
            (
                "Type 'null' is not assignable to type '_t0_Renders<\"Header\">'.",
                "Type 'null' is not assignable to type 'renders Header'.",
            ),
            (
                "'_t3ff_RendersMany<\"(A | 'svg')\">' '_ta_RendersMaybe<\"T.B\">'",
                "'renders* (A | 'svg')' 'renders? T.B'",
            ),
            ("on type '_t0_RestProps<P, \"a\">'", "on type 'Omit<P, \"a\">'"),
            ("_t0_ _tx _t1_Renders _t0_Renders<\"A...", "_t0_ _tx _t1_Renders _t0_Renders<\"A..."),
            ("_t_Renders<\"A\"> _tax_Renders<\"A\">", "_t_Renders<\"A\"> _tax_Renders<\"A\">"),
        ] {
            assert_eq!(readable_types(message), readable);
        }
    }
}
