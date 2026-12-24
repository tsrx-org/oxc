//! `component` declarations and `renders` types as authored nodes, and the words as names. The
//! whole syntax is compared with `@tsrx/core` in
//! `tests/parser-api/core-conformance-components.test.mjs`.

#[expect(
    dead_code,
    reason = "the shared test-support module is compiled into every integration binary and each one uses a different part of it"
)]
mod support;

use support::{
    assert_all_records_and_scalar_bytes_reachable, assert_no_scaffold, field, list_field,
    object_field, optional_field, program_body, require_type, scalar_field, span,
};
use tsrx_parser_engine::{
    TsrxParseOptions, TsrxParseRecovery, TsrxParseRequest, TsrxParseResult, parse_tsrx_with_options,
};
use tsrx_tape_schema::{FlatTape, ParseCompleteness, RecordIndex, ValueKind, ValueRef};

const TYPESCRIPT: TsrxParseOptions<'static> = TsrxParseOptions {
    filename: "input.tsrx",
    source_type: None,
    include_ts_fields: true,
    ranges: false,
    preserve_parens: None,
    show_semantic_errors: false,
    recovery: TsrxParseRecovery::None,
};

fn parse_with(source: &str, options: TsrxParseOptions<'_>) -> TsrxParseResult {
    parse_tsrx_with_options(&TsrxParseRequest { source }, options)
        .unwrap_or_else(|error| panic!("{source:?} must parse: {error}"))
}

fn parse(source: &str) -> TsrxParseResult {
    parse_with(source, TYPESCRIPT)
}

fn complete(source: &str) -> TsrxParseResult {
    let result = parse(source);
    assert_eq!(result.status, ParseCompleteness::Complete, "{source:?}: {:?}", result.errors);
    assert!(result.errors.is_empty(), "{source:?}: {:?}", result.errors);
    assert_all_records_and_scalar_bytes_reachable(result.program());
    assert_no_scaffold(result.program());
    result
}

/// The code, message, and authored text of each error.
fn errors<'a>(source: &'a str, result: &TsrxParseResult) -> Vec<(String, String, &'a str)> {
    let table = &result.errors;
    table
        .records()
        .iter()
        .map(|error| {
            let label = table.labels(error.labels).expect("labels").first().expect("one label");
            (
                table.optional_string(error.code_number).unwrap_or_default().to_string(),
                table.string(error.message).expect("a message").to_string(),
                &source[label.span.start as usize..label.span.end as usize],
            )
        })
        .collect()
}

fn text<'a>(source: &'a str, tape: &FlatTape, node: RecordIndex) -> &'a str {
    let (start, end) = span(tape, node);
    &source[start as usize..end as usize]
}

/// Every reachable node of type `kind`, in source order.
fn nodes(tape: &FlatTape, kind: &str) -> Vec<RecordIndex> {
    let kind = format!(r#""{kind}""#);
    let mut seen = vec![false; tape.object_count()];
    let mut pending = vec![tape.root()];
    let mut found = Vec::new();
    while let Some(value) = pending.pop() {
        match value.kind() {
            ValueKind::Missing | ValueKind::Scalar => {}
            ValueKind::Object => {
                let object = value.as_object().expect("object reference");
                if std::mem::replace(&mut seen[object.into_raw() as usize], true) {
                    continue;
                }
                if optional_field(tape, object, "type").and_then(|value| tape.scalar(value))
                    == Some(kind.as_str())
                {
                    found.push(object);
                }
                pending.extend(tape.fields(object).map(|record| record.value));
            }
            ValueKind::List => pending.extend(tape.values(value.as_list().expect("list"))),
        }
    }
    found.sort_by_key(|object| span(tape, *object));
    found
}

/// The authored text of each `renders` type and its operator.
fn renders_types<'a>(source: &'a str, tape: &FlatTape) -> Vec<(&'a str, String)> {
    nodes(tape, "TSTypeOperator")
        .into_iter()
        .map(|node| {
            (text(source, tape, node), scalar_field(tape, node, "operator").replace('"', ""))
        })
        .filter(|(_, operator)| operator.starts_with("renders"))
        .collect()
}

fn object(value: ValueRef) -> RecordIndex {
    value.as_object().expect("a node")
}

#[test]
fn a_declaration_has_authored_parameters_and_spans() {
    let source = "component Panel<T>(title: string, 'data-id' as id?: T = 1, range as { min }: \
                  R, ...rest: P) renders? Header @{ <a /> }";
    let result = complete(source);
    let tape = result.program();
    let declaration = object(program_body(tape)[0]);
    require_type(tape, declaration, "ComponentDeclaration");
    assert_eq!(text(source, tape, declaration), &source[source.find("component").unwrap()..]);
    assert_eq!(text(source, tape, object_field(tape, declaration, "id")), "Panel");
    assert_eq!(text(source, tape, object_field(tape, declaration, "typeParameters")), "<T>");
    let clause = object_field(tape, declaration, "rendersType");
    require_type(tape, clause, "TSTypeOperator");
    assert_eq!(text(source, tape, clause), "renders? Header");
    require_type(tape, object_field(tape, declaration, "body"), "JSXCodeBlock");

    let parameters = list_field(tape, declaration, "params");
    let shapes = parameters[..3]
        .iter()
        .map(|&parameter| {
            let parameter = object(parameter);
            require_type(tape, parameter, "ComponentParameter");
            (
                text(source, tape, parameter),
                text(source, tape, object_field(tape, parameter, "name")),
                text(source, tape, object_field(tape, parameter, "local")),
                scalar_field(tape, parameter, "shorthand"),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        shapes,
        [
            ("title: string", "title", "title: string", "true"),
            ("'data-id' as id?: T = 1", "'data-id'", "id?: T = 1", "false"),
            ("range as { min }: R", "range", "{ min }: R", "false"),
        ]
    );
    let rest = object(parameters[3]);
    require_type(tape, rest, "RestElement");
    assert_eq!(text(source, tape, rest), "...rest: P");
    let local = object_field(tape, object(parameters[1]), "local");
    require_type(tape, local, "AssignmentPattern");
    let binding = object_field(tape, local, "left");
    assert_eq!(scalar_field(tape, binding, "optional"), "true");
}

#[test]
fn an_absent_part_is_null_and_a_plain_body_is_a_block() {
    let source = "export default component Empty() {}";
    let result = complete(source);
    let tape = result.program();
    let export = object(program_body(tape)[0]);
    require_type(tape, export, "ExportDefaultDeclaration");
    let declaration = object_field(tape, export, "declaration");
    require_type(tape, declaration, "ComponentDeclaration");
    for name in ["typeParameters", "rendersType"] {
        assert_eq!(tape.scalar(field(tape, declaration, name)), Some("null"), "{name}");
    }
    assert_eq!(list_field(tape, declaration, "params").len(), 0);
    require_type(tape, object_field(tape, declaration, "body"), "BlockStatement");
}

#[test]
fn a_renders_type_is_read_wherever_core_reads_one() {
    for (source, expected) in [
        ("let x: renders A;", vec![("renders A", "renders")]),
        ("let x: { a: renders (A | 'svg') };", vec![("renders (A | 'svg')", "renders")]),
        ("x = b as renders* C;", vec![("renders* C", "renders*")]),
        ("x = b as A | renders* C;", vec![("renders* C", "renders*")]),
        ("a < renders (b) > (c);", vec![("renders (b)", "renders")]),
        ("f<A, renders? B>();", vec![("renders? B", "renders?")]),
        ("<List<renders* A> />;", vec![("renders* A", "renders*")]),
        ("type T = A extends (renders? B) ? 1 : 2;", vec![("renders? B", "renders?")]),
    ] {
        let result = parse(source);
        let tape = result.program();
        assert!(result.errors.is_empty(), "{source:?}: {:?}", result.errors);
        let found = renders_types(source, tape);
        let found = found.iter().map(|(text, operator)| (*text, &**operator)).collect::<Vec<_>>();
        assert_eq!(found, expected, "{source:?}");
    }
}

#[test]
fn a_renders_that_is_a_name_is_read_again() {
    for source in [
        "x = renders(a);",
        "x = renders? a : b;",
        "x = c ? (a) : renders(b);",
        "x = { a: renders(b), renders(c) {} };",
        "x = (a) => renders(b);",
        "f(renders(a), renders? b : c, renders* d);",
        "x = a < renders(b) || c > d;",
        "type T = A extends renders? 1 : 2;",
        "component(renders(a)); component\nFoo;",
    ] {
        let result = complete(source);
        assert!(renders_types(source, result.program()).is_empty(), "{source:?}");
        assert!(nodes(result.program(), "ComponentDeclaration").is_empty(), "{source:?}");
    }
}

#[test]
fn an_error_core_records_keeps_the_tree_and_one_it_stops_at_does_not() {
    let source = "component foo(a, b: B, b as c: C) renders string {}";
    let result = parse(source);
    assert_eq!(result.status, ParseCompleteness::Recovered);
    assert_eq!(nodes(result.program(), "ComponentDeclaration").len(), 1);
    let operand = "'renders' takes a component's name, a type parameter, 'svg', or a union of \
                   these in parentheses.";
    let expected = [
        ("4004", "A component's name starts with a capital letter, and 'foo' doesn't.", "foo"),
        ("4005", "A component parameter needs a type.", "a"),
        ("4005", "The component already has a prop named 'b'.", "b"),
        ("4006", operand, "string"),
    ];
    let found = errors(source, &result);
    assert_eq!(found.len(), expected.len(), "{found:?}");
    for ((code, message, at), (number, expected, authored)) in found.iter().zip(expected) {
        assert!(code.ends_with(number), "{code}");
        assert_eq!((message.as_str(), *at), (expected, authored));
    }

    let source = "component Foo(): A {}";
    let result = parse(source);
    assert_eq!(result.status, ParseCompleteness::Failed);
    assert!(result.program.is_none());
    let [(code, _, at)] = &errors(source, &result)[..] else { panic!("one error") };
    assert!(code.ends_with("4004"), "{code}");
    assert_eq!(*at, ":");
}

#[test]
fn an_editor_recovers_a_file_with_an_unfinished_component() {
    for source in [
        "export component View(title: string) @{",
        "export component View() @{ const title =",
        "export component View() @{ const title; <main /> }",
        "component View(title: string) renders Header { return <main>",
        "component View() renders? (A | B) @{ @if (",
    ] {
        let options = TsrxParseOptions { recovery: TsrxParseRecovery::Editor, ..TYPESCRIPT };
        let result = parse_with(source, options);
        assert_eq!(result.status, ParseCompleteness::Recovered, "{source:?}: {:?}", result.errors);
        assert_eq!(nodes(result.program(), "ComponentDeclaration").len(), 1, "{source:?}");
    }
}

#[test]
fn typescript_and_javascript_files_have_neither_word() {
    let source = "component Foo() {}";
    for filename in ["a.ts", "a.tsx", "a.mts", "a.js", "a.jsx"] {
        let result = parse_with(source, TsrxParseOptions { filename, ..TYPESCRIPT });
        assert_eq!(result.status, ParseCompleteness::Failed, "{filename}");
    }
    let result = parse_with(source, TsrxParseOptions { filename: "a.b.tsrx", ..TYPESCRIPT });
    assert_eq!(result.status, ParseCompleteness::Complete);
}
