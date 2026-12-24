//! `component` declarations and `renders` types: what the parser scanner records, the TSX the
//! parser's projection writes for them, and the projections that refuse them.

use tsrx_syntax::{
    ComponentErrorKind, ComponentParameterKind, ComponentReadings, ProjectionError, RendersReading,
    RendersSign, project_for_format, project_for_lint, project_for_parser, project_for_types,
    scan_for_parser, scan_for_parser_with_readings,
};

/// The parser's projection of `source`.
fn projected(source: &str) -> String {
    let overlay = scan_for_parser(source).unwrap();
    project_for_parser(source, &overlay).unwrap().source().to_string()
}

/// Each `renders` the scan recorded, as its sign and its reading.
fn renders(source: &str) -> Vec<(RendersSign, RendersReading)> {
    let overlay = scan_for_parser(source).unwrap();
    overlay.components().renders.iter().map(|word| (word.sign, word.reading)).collect()
}

/// Where the lint, type, and format projections refuse `source`, and what they call it.
fn refusal(source: &str) -> Option<(u32, &'static str)> {
    let overlay = scan_for_parser(source).unwrap();
    let refused = |result: Result<(), ProjectionError>| match result {
        Ok(()) => None,
        Err(ProjectionError::UnsupportedSyntax { offset, construct }) => Some((offset, construct)),
        Err(error) => panic!("{source:?}: {error}"),
    };
    let lint = refused(project_for_lint(source, &overlay).map(drop));
    assert_eq!(refused(project_for_types(source, &overlay).map(drop)), lint, "{source:?}");
    assert_eq!(refused(project_for_format(source, &overlay).map(drop)), lint, "{source:?}");
    lint
}

#[test]
fn a_declaration_is_projected_as_a_function_with_the_same_bindings() {
    let source = "export component Panel<T>(title: string, 'data-id' as id?: T = 1, range as { min }: \
                  R, ...rest: P) renders? Header @{ <a /> }";
    let overlay = scan_for_parser(source).unwrap();
    let components = overlay.components();
    let [declaration] = components.declarations[..] else { panic!("one declaration") };
    assert_eq!(&source[declaration.keyword as usize..][..9], "component");
    assert_eq!(&source[declaration.name.start as usize..declaration.name.end as usize], "Panel");
    assert_eq!(
        components
            .parameters
            .iter()
            .map(|parameter| {
                let name = &source[parameter.name.start as usize..parameter.name.end as usize];
                (parameter.kind, name, parameter.optional_end.is_some())
            })
            .collect::<Vec<_>>(),
        [
            (ComponentParameterKind::Shorthand, "title", false),
            (ComponentParameterKind::Renamed, "'data-id'", true),
            (ComponentParameterKind::Renamed, "range", false),
            (ComponentParameterKind::Rest, "...", false),
        ]
    );
    assert!(components.errors.is_empty(), "{:?}", components.errors);
    let projected = projected(source);
    assert!(projected.starts_with("export function Panel<T>(title: string, "), "{projected}");
    assert!(projected.contains(" id: T = 1, "), "{projected}");
    assert!(projected.contains(" { min }: R, ...rest: P) : keyof  Header "), "{projected}");
    assert!(!projected.contains("data-id"), "{projected}");
}

#[test]
fn a_declaration_can_open_a_file() {
    for before in ["", "\u{feff}", "\u{feff}\n", "\u{feff}/* a */ ", "#!/usr/bin/env node\n"] {
        let source = format!("{before}component Foo() {{}}");
        let overlay = scan_for_parser(&source).unwrap();
        assert_eq!(overlay.components().declarations.len(), 1, "{source:?}");
    }
}

#[test]
fn a_word_on_the_next_line_can_belong_to_a_declaration() {
    for source in [
        "import /* a */ type // b\ncomponent from 'a';",
        "import * as /* a */\ncomponent from 'a';",
        "class // a\ncomponent implements A {}",
        "var\ncomponent = 1;",
    ] {
        let overlay = scan_for_parser(source).unwrap();
        assert!(overlay.components().is_empty(), "{source:?}");
        assert_eq!(refusal(source), None, "{source:?}");
    }
    for before in ["a // import\ntype", "a.import\ntype", "a.let", "a?. /* b */ class", "let type"]
    {
        let source = format!("{before}\ncomponent Foo() {{}}");
        let overlay = scan_for_parser(&source).unwrap();
        assert_eq!(overlay.components().declarations.len(), 1, "{source:?}");
    }
}

#[test]
fn a_space_that_is_not_ascii_is_a_space() {
    for space in ["\u{a0}", "\u{3000}"] {
        for (source, projected_source) in [
            ("export~component Foo(a~as b:~A,~c: C)~renders B~{}", "export~function Foo("),
            ("x = a as~renders* B;", "x = a as~keyof  B;"),
        ] {
            let source = source.replace('~', space);
            let overlay = scan_for_parser(&source).unwrap();
            assert!(overlay.components().errors.is_empty(), "{source:?}");
            let projected = projected(&source);
            assert!(projected.starts_with(&projected_source.replace('~', space)), "{projected:?}");
        }
    }
}

#[test]
fn the_words_are_names_where_tsx_gives_them_a_meaning() {
    for source in [
        "component(a); component = 1; component\nFoo;",
        "import component from 'a'; import { component as renders } from 'b';",
        "const component = 1, renders = 2;",
        "type component = renders; let x: component.renders;",
        "component: for (;;) {}",
        "x = <component renders a={component} />;",
        "x = <a>component Foo() renders Bar</a>;",
        "x = 'component Foo() {}'; // component Foo() {}",
        "renders(a); a.renders(b); renders`c`; x = { renders }; ({ a, renders(b) {} });",
    ] {
        let overlay = scan_for_parser(source).unwrap();
        let components = overlay.components();
        assert!(components.declarations.is_empty(), "{source:?}: {components:?}");
        assert!(components.errors.is_empty(), "{source:?}: {components:?}");
        assert!(components.edits.is_empty(), "{source:?}: {components:?}");
        assert_eq!(refusal(source), None, "{source:?}");
        assert_eq!(projected(source), source);
    }
}

#[test]
fn a_renders_keeps_its_likely_reading() {
    use RendersReading::{Clause, Condition, Name, Operator};
    use RendersSign::{Many, One, Optional};
    for (source, expected) in [
        ("let x: renders A;", vec![(One, Operator)]),
        ("let x: renders? A | renders* B;", vec![(Optional, Operator), (Many, Operator)]),
        ("component A() renders* B {}", vec![(Many, Clause)]),
        // A `?` or a `*` after a space belongs to the expression.
        ("x = renders ? a : b;", vec![]),
        ("x = renders * a;", vec![]),
        ("x = renders? a : b;", vec![(Optional, Name)]),
        ("x = b as renders* c;", vec![(Many, Operator)]),
        ("x = a ? b as C | renders? D : e;", vec![(Optional, Operator)]),
        // Right after a condition's `extends`, the `?` is the condition's.
        ("type T = A extends renders? B : C;", vec![(Optional, Condition)]),
        ("type T<U extends renders? B> = U;", vec![(Optional, Operator)]),
        ("x = <a>{renders(b)}</a>;", vec![(One, Name)]),
    ] {
        assert_eq!(renders(source), expected, "{source:?}");
    }
}

#[test]
fn the_parser_can_ask_for_the_other_reading_or_for_none() {
    let source = "x = renders(a);";
    assert_eq!(projected(source), "x = keyof (a);");
    let readings = ComponentReadings { flipped_renders: vec![4], ..Default::default() };
    let overlay = scan_for_parser_with_readings(source, Some(&readings)).unwrap();
    assert_eq!(project_for_parser(source, &overlay).unwrap().source(), source);

    let source = "component Foo() {}";
    let overlay = scan_for_parser_with_readings(source, None).unwrap();
    assert!(overlay.components().is_empty());
    assert_eq!(project_for_parser(source, &overlay).unwrap().source(), source);
}

#[test]
fn header_errors_are_recorded_with_what_core_says() {
    for (source, kind, authored, message) in [
        (
            "component foo() {}",
            ComponentErrorKind::Name,
            "foo",
            "A component's name starts with a capital letter, and 'foo' doesn't.",
        ),
        (
            "async component Foo() {}",
            ComponentErrorKind::Modifier,
            "async",
            "'async' can't be used on a component.",
        ),
        (
            "component Foo(a) {}",
            ComponentErrorKind::ParameterType,
            "a",
            "A component parameter needs a type.",
        ),
        (
            "component Foo(a: A, a as b: B) {}",
            ComponentErrorKind::DuplicateProp,
            "a",
            "The component already has a prop named 'a'.",
        ),
        (
            "component Foo() renders A | B {}",
            ComponentErrorKind::RendersUnion,
            "|",
            "A union after 'renders' needs parentheses: renders (Header | Banner).",
        ),
    ] {
        let overlay = scan_for_parser(source).unwrap();
        let [error] = overlay.components().errors[..] else {
            panic!("one error in {source:?}: {:?}", overlay.components().errors);
        };
        assert_eq!(error.kind, kind, "{source:?}");
        assert_eq!(
            &source[error.span.start as usize..error.span.end as usize],
            authored,
            "{source:?}"
        );
        assert_eq!(error.message(source), message);
    }
}

#[test]
fn the_other_projections_refuse_what_they_cannot_write() {
    for (source, refused) in [
        ("export component Foo() { }", (7, "`component` declaration")),
        ("async component Foo() { }", (0, "`component` declaration")),
        ("let x: renders A; component Foo() { }", (7, "`renders` type")),
        ("let x: A = b as renders* C;", (16, "`renders` type")),
        // TSX reads these type arguments as comparisons.
        ("f<renders (A | B)>(c);", (2, "`renders` type")),
        ("f<A, renders* B>(c)", (5, "`renders` type")),
        ("new Foo<{ a: renders (A) }>();", (13, "`renders` type")),
    ] {
        assert_eq!(refusal(source), Some(refused), "{source:?}");
    }
    for source in ["x = a < renders(b) || c > (d);", "for (; i < renders(a); i++) { b > (c); }"] {
        assert_eq!(refusal(source), None, "{source:?}");
    }
}
