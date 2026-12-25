//! What the formatter's and the linter's projections write for `component` declarations and
//! `renders` types, once OXC's parse has settled which words are syntax.

use tsrx_components::settle_components;
use tsrx_syntax::{
    Overlay, ProjectionError, project_for_format, project_for_lint, project_for_types,
    scan_for_parser,
};

fn settled(source: &str) -> Result<Overlay, ProjectionError> {
    settle_components(source, scan_for_parser(source).unwrap())
}

fn linted(source: &str) -> String {
    project_for_lint(source, &settled(source).unwrap()).unwrap().source().to_owned()
}

fn typed(source: &str) -> String {
    project_for_types(source, &settled(source).unwrap()).unwrap().source().to_owned()
}

#[test]
fn a_component_is_a_function_of_one_props_object() {
    for (source, expected) in [
        ("component A() {}", "function A(): _t0_Component {}"),
        (
            "export default component A(a: string, 'b-c' as d: B = 1, e as { f }: E, g?: G,) {}",
            "export default function A({a, 'b-c' : d = 1, e : { f }, g,}: {a: string;'b-c'?: B;\
             e: E;g?: G;}): _t0_Component {}",
        ),
        // The rest prop alone is the props.
        ("component A(...rest: P) {}", "function A(rest: P): _t0_Component {}"),
        ("component A(...{ a, b: c }: P) {}", "function A({ a, b: c }: P): _t0_Component {}"),
        (
            "component A<T>(a: T, 'b' as c: T, ...rest: P<T>) {}",
            "function A<T>({a, 'b' : c, ...rest}: {a: T;'b': T;} & _t0_RestProps< P<T>, \
             \"a\" | 'b'>): _t0_Component {}",
        ),
        (
            "component A(a: A, ...{ b, c: d }: P) {}",
            "function A({a,  b, c: d }: {a: A;} & _t0_RestProps< P, \"a\">): _t0_Component {}",
        ),
        // A component in a default has its own props.
        (
            "component A(a: A = () => { component B(b: B) {} }, c: C) {}",
            "function A({a = () => { function B({b}: {b: B;}): _t0_Component {} }, c}: \
             {a?: A;c: C;}): _t0_Component {}",
        ),
        // Comments stay with the names.
        (
            "component A(/* 1 */ a /* 2 */ ?: /* 3 */ B /* 4 */ = /* 5 */ 1, // 6\n) {}",
            "function A({/* 1 */ a /* 2 */  /* 4 */ = /* 5 */ 1, // 6\n}: {a?: /* 3 */ B;}): \
             _t0_Component {}",
        ),
    ] {
        assert_eq!(linted(source), expected, "{source}");
    }
}

#[test]
fn a_render_type_refers_to_the_types_of_components() {
    for (source, expected) in [
        (
            "component A(b: renders? B) renders (B | C.D) {}",
            "function A({b}: {b: _t0_RendersMaybe<_t0_Named<\"B\",  typeof B>>;}) : \
             _t0_Component<_t0_Named<\"(B | C.D)\",  (typeof B | typeof C.D)>> {}",
        ),
        (
            "type A<T> = renders* (T | \"svg\") | { b<U>(): renders U; c: renders /* 1 */ U };",
            "type A<T> = _t0_RendersMany<_t0_Named<\"(T | 'svg')\",  (T | \"svg\")>> | \
             { b<U>(): _t0_Renders<_t0_Named<\"U\",  U>>; c: \
             _t0_Renders<_t0_Named<\"U\",  /* 1 */ typeof U>> };",
        ),
    ] {
        assert_eq!(linted(source), expected);
        // The helper types are declared after the module.
        let types = typed(source);
        assert!(types.starts_with(expected), "{types}");
        assert!(types.contains("\ntype _t0_RendersMany<N> = "), "{types}");
    }
    // Only where the source uses them.
    assert_eq!(typed("component A(a: B) {}"), "function A({a}: {a: B;}) {}");
}

#[test]
fn a_type_parameter_is_no_component_where_it_is_in_scope() {
    // Whether each `renders` names a type parameter, in source order.
    for (source, in_scope) in [
        // `infer` declares one for the first branch only.
        ("type A = B extends C<infer U> ? renders U : renders U;", &[true, false][..]),
        ("type A = B extends [infer U, renders U] ? 1 : 2;", &[false]),
        ("type A = B extends C<infer U> ? D extends U ? renders U : renders U : 1;", &[true, true]),
        // One in another condition's `extends` belongs to that condition.
        (
            "type A = B extends (C extends D<infer U> ? renders U : 1) ? renders U : 1;",
            &[true, false],
        ),
        (
            "type A = B extends (C extends D ? E<infer U> : F<infer V>) ? renders (U | V) : 1;",
            &[true],
        ),
        ("type A = B extends C<infer U extends D> ? { a: renders? U } : 1;", &[true]),
        // The key of a mapped type.
        ("type A = { [K in B as renders K]: renders K } | renders K;", &[true, true, false]),
    ] {
        let projected = linted(source);
        let operands = projected.split("_t0_Named<").skip(1).map(|operand| {
            let operand = operand.split('>').next().unwrap();
            !operand.contains("typeof ")
        });
        assert_eq!(operands.collect::<Vec<_>>(), in_scope, "{projected}");
    }
}

#[test]
fn the_parse_says_whether_a_renders_is_a_name_or_a_type() {
    for source in [
        "x = a < renders(b) || c > (d);",
        "for (; i < renders(a); i++) { b > (c); }",
        "x = renders(a); y = renders? a : b; ({ a, renders(b) { return b } });",
        "component(a); component = 1; type A = component | renders;",
    ] {
        assert_eq!(linted(source), source);
        assert_eq!(typed(source), source);
    }
    for (source, expected) in [
        ("f<renders (A)>(b);", "f<_t0_Renders<_t0_Named<\"(A)\",  (typeof A)>>>(b);"),
        (
            "new F<{ a: renders (A) }>();",
            "new F<{ a: _t0_Renders<_t0_Named<\"(A)\",  (typeof A)>> }>();",
        ),
        ("x = y as renders* A;", "x = y as _t0_RendersMany<_t0_Named<\"A\",  typeof A>>;"),
        ("x = y as renders * A;", "x = y as renders * A;"),
    ] {
        assert_eq!(linted(source), expected);
    }
}

#[test]
fn a_projection_needs_the_words_settled() {
    let source = "x = 1; type A = renders B;";
    let overlay = scan_for_parser(source).unwrap();
    for refused in [
        project_for_lint(source, &overlay).map(drop),
        project_for_types(source, &overlay).map(drop),
        project_for_format(source, &overlay).map(drop),
    ] {
        assert_eq!(
            refused,
            Err(ProjectionError::UnsupportedSyntax { offset: 16, construct: "`renders` type" })
        );
    }
}

#[test]
fn a_report_on_a_header_or_a_whole_component_is_mapped() {
    let source = "a; export component Card(b: B, c as d?: D) renders E { f; } g;";
    let projection = project_for_lint(source, &settled(source).unwrap()).unwrap();
    let projected = projection.source();
    let map = |start: &str, end: &str| {
        let start = projected.find(start).unwrap();
        let end = start + projected[start..].find(end).unwrap() + end.len();
        let range = u32::try_from(start).unwrap()..u32::try_from(end).unwrap();
        projection.map_component_range(range).map(|it| &source[it.start as usize..it.end as usize])
    };
    assert_eq!(map("function", "function"), Some("component"));
    assert_eq!(map("function", "Card"), Some("component Card"));
    assert_eq!(map("function", "f; }"), Some(&source[10..59]));
    assert_eq!(map("export", "f; }"), Some(&source[3..59]));
    assert_eq!(map("a;", "g;"), Some(source));
    // The props object is not in the source.
    assert_eq!(map("{b", "}"), None);
    assert_eq!(map("_t0_Component", "Component"), None);
}

#[test]
fn a_report_on_a_component_in_a_default_is_mapped() {
    let source = "component A(a: A = () => { component B(b: B) { c; } }, d: D) { e; }";
    let projection = project_for_lint(source, &settled(source).unwrap()).unwrap();
    let projected = projection.source();
    let map = |start: &str, end: &str| {
        let start = projected.find(start).unwrap();
        let end = start + projected[start..].find(end).unwrap() + end.len();
        let range = u32::try_from(start).unwrap()..u32::try_from(end).unwrap();
        projection.map_component_range(range).map(|it| &source[it.start as usize..it.end as usize])
    };
    assert_eq!(map("function B", "c; }"), Some("component B(b: B) { c; }"));
    assert_eq!(map("() =>", "} }"), Some("() => { component B(b: B) { c; } }"));
    assert_eq!(map("function A", "e; }"), Some(source));
    let offset = |text: &str| u32::try_from(source.find(text).unwrap()).unwrap();
    assert!(projection.is_in_component_header(offset("d: D")));
    assert!(!projection.is_in_component_header(offset("e;")));
}
