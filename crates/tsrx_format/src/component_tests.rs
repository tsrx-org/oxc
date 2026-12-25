//! `component` declarations and `renders` types.

use std::path::Path;

use super::{EngineFormatOptions, FileFormatOptions, format_text, format_text_with_options};

/// Formatting `source` gives `expected`, and formatting that again changes nothing.
fn assert_format(width: u16, source: &str, expected: &str) {
    let options = FileFormatOptions {
        engine: EngineFormatOptions { print_width: Some(width), ..EngineFormatOptions::default() },
        insert_final_newline: None,
    };
    assert_format_with(&options, source, expected);
}

fn assert_format_with(options: &FileFormatOptions, source: &str, expected: &str) {
    let format = |source: &str| {
        format_text_with_options(Path::new("App.tsrx"), source, Some(options))
            .unwrap_or_else(|error| panic!("{error}: {source:?}"))
            .code
    };
    assert_eq!(format(source), expected, "{source:?}");
    assert_eq!(format(expected), expected, "{source:?} formatted twice");
}

#[test]
fn every_form_of_a_header_is_printed() {
    for (source, expected) in [
        ("component  A ( ) { }", "component A() {}\n"),
        (
            "component A(a:string,b?:number,c:number=1){return null}",
            "component A(a: string, b?: number, c: number = 1) {\n  return null;\n}\n",
        ),
        (
            "component A('data-x' as d: string, class as e?: string) {}",
            "component A(\"data-x\" as d: string, class as e?: string) {}\n",
        ),
        (
            "component A(range as {min,max}: R, pair as [a,b]: P = [1,2]) {}",
            "component A(range as { min, max }: R, pair as [a, b]: P = [1, 2]) {}\n",
        ),
        ("component A(...rest:P) {}", "component A(...rest: P) {}\n"),
        ("component A(...{ a,b }: P) {}", "component A(...{ a, b }: P) {}\n"),
        (
            "component A<T extends B,U=T>(a:T)renders T { }",
            "component A<T extends B, U = T>(a: T) renders T {}\n",
        ),
        ("export component A() renders?B {}", "export component A() renders? B {}\n"),
        (
            "export  default component A() renders*(B|C) {}",
            "export default component A() renders* (B | C) {}\n",
        ),
        ("component A() renders ( B ) {}", "component A() renders B {}\n"),
        ("component A() renders 'svg' {}", "component A() renders \"svg\" {}\n"),
        ("component A(as as as: B, renders: C) {}", "component A(as as as: B, renders: C) {}\n"),
        (
            "component \u{c9}t\u{e9}(\u{e9} as b: C) {}",
            "component \u{c9}t\u{e9}(\u{e9} as b: C) {}\n",
        ),
        (
            "component A() @{ const a=1; <b>{a}</b> }",
            "component A() @{\n  const a = 1;\n  <b>{a}</b>;\n}\n",
        ),
        (
            "function f(){component A(){return <a/>} return A}",
            "function f() {\n  component A() {\n    return <a />;\n  }\n  return A;\n}\n",
        ),
    ] {
        assert_format(80, source, expected);
    }
}

#[test]
fn render_types_are_printed_wherever_a_type_can_be() {
    for source in [
        "type T = renders A;\n",
        "type T = renders? \"svg\";\n",
        "type T = renders* (A | B.C);\n",
        "type T = (renders A)[];\n",
        "type T = renders A | null;\n",
        "type T = Array<renders? A>;\n",
        "type T = keyof (renders A);\n",
        "type T = () => renders? A;\n",
        "type T = [a?: renders A, ...(renders* B)];\n",
        "type T<U extends renders A = renders B> = U;\n",
        "let a = b as renders A;\n",
        "let a = (b satisfies renders? A) + 1;\n",
        "let a = f<renders (A | B)>(b);\n",
        "function f(a: unknown): a is renders A {}\n",
        "class A<T extends renders B> extends C<renders D> {\n  a?: renders? E;\n}\n",
        "interface A {\n  (a: renders B): renders C;\n  get d(): renders* E;\n}\n",
        // Without the parentheses, the `?` is the condition's.
        "type T = A extends (renders? B) ? 1 : 2;\n",
        "type T = A extends (renders? B) | C ? 1 : 2;\n",
        "type T = A extends [infer U extends (renders? B)] ? U : 2;\n",
        "type T = A extends { b: renders? B } ? 1 : 2;\n",
        "type T = A extends renders* B ? renders? C : 2;\n",
    ] {
        assert_format(80, source, source);
    }
}

#[test]
fn lines_break_by_the_width_of_the_authored_text() {
    // Each header is exactly as wide as the first width allows.
    for (width, source, expected) in [
        (35, "component Card(title: string) @{ a }", "component Card(title: string) @{\n  a;\n}\n"),
        (
            31,
            "component Card(title: string) @{ a }",
            "component Card(\n  title: string,\n) @{\n  a;\n}\n",
        ),
        (32, "component Card(title: string) @{ a }", "component Card(title: string) @{\n  a;\n}\n"),
        (
            49,
            "component Card(a: string) renders? (B | C.D) @{ a }",
            "component Card(a: string) renders? (B | C.D) @{\n  a;\n}\n",
        ),
        (
            47,
            "component Card(a: string) renders? (B | C.D) @{ a }",
            "component Card(a: string) renders? (B | C.D) @{\n  a;\n}\n",
        ),
        (
            46,
            "component Card(a: string) renders? (B | C.D) @{ a }",
            "component Card(\n  a: string,\n) renders? (B | C.D) @{\n  a;\n}\n",
        ),
        (
            47,
            "component Card('data-x' as x?: string) { a }",
            "component Card(\"data-x\" as x?: string) {\n  a;\n}\n",
        ),
        (
            39,
            "component Card('data-x' as x?: string) { a }",
            "component Card(\n  \"data-x\" as x?: string,\n) {\n  a;\n}\n",
        ),
        (22, "type A = renders* Bcde;", "type A =\n  renders* Bcde;\n"),
        (23, "type A = renders* Bcde;", "type A = renders* Bcde;\n"),
        (
            50,
            "type T = Aaa extends (renders? B) ? Ccccc : Ddddd;",
            "type T = Aaa extends (renders? B) ? Ccccc : Ddddd;\n",
        ),
        (
            49,
            "type T = Aaa extends (renders? B) ? Ccccc : Ddddd;",
            "type T = Aaa extends (renders? B)\n  ? Ccccc\n  : Ddddd;\n",
        ),
    ] {
        assert_format(width, source, expected);
    }
}

#[test]
fn a_header_has_layouts_of_its_own() {
    for (source, expected) in [
        // A function's parentheses would hug the type.
        (
            "component A(props: {\n a: string }) {}",
            "component A(\n  props: {\n    a: string;\n  },\n) {}\n",
        ),
        // A function would have the pattern on one line.
        (
            "component A(p as { a, b: { c } }: P) {}",
            "component A(\n  p as {\n    a,\n    b: { c },\n  }: P,\n) {}\n",
        ),
        (
            "component A(p as { a, b: { c } }: P = {}) {}",
            "component A(p as { a, b: { c } }: P = {}) {}\n",
        ),
        // The type of a rest prop takes no trailing comma.
        (
            "component Aaaaaaaaaaaaaaaaaaaaaaa(bbbbbbbbbbbbbbbbb: Ccccccccccc, ...rest: Dddddddddd) {}",
            "component Aaaaaaaaaaaaaaaaaaaaaaa(\n  bbbbbbbbbbbbbbbbb: Ccccccccccc,\n  ...rest: Dddddddddd\n) {}\n",
        ),
    ] {
        assert_format(80, source, expected);
    }
}

#[test]
fn comments_keep_their_place() {
    for (source, expected) in [
        ("component A(/* none */) {}", "component A(/* none */) {}\n"),
        (
            "component A(a: string, // one\n b: string /* two */) /* three */ renders /* four */ B /* five */ {}",
            "component A(\n  a: string, // one\n  b: string /* two */,\n) /* three */ renders /* four */ B /* five */ {}\n",
        ),
        (
            "component A(\n// first\na: string,\n// last\n) {}",
            "component A(\n  // first\n  a: string,\n  // last\n) {}\n",
        ),
        (
            "component A(a /* 1 */ as /* 2 */ b /* 3 */ ?: string) {}",
            "component A(a /* 1 */ as /* 2 */ b? /* 3 */ : string) {}\n",
        ),
        (
            "component A(a // 1\n as // 2\n b: string) {}",
            "component A(\n  a // 1\n  as // 2\n  b: string,\n) {}\n",
        ),
        ("component A() renders // why\nB {}", "component A() renders // why\nB {}\n"),
        // Outside a clause, no line can end between `renders` and what it takes.
        ("type T = renders (// why\nA);", "type T = renders (\n  // why\n  A\n);\n"),
        ("type T = renders (/* why */\nA);", "type T = renders (\n  /* why */\n  A\n);\n"),
        ("type T = renders (// why\nA | B);", "type T = renders (\n  // why\n  A | B\n);\n"),
        ("type T = renders /* why */ A;", "type T = renders /* why */ A;\n"),
    ] {
        assert_format(80, source, expected);
    }
}

#[test]
fn code_after_an_ignore_comment_stays_as_it_is() {
    for source in [
        "// prettier-ignore\ncomponent   A( 'a'  as b ?:  string, c /* d */ ? : E ) renders?  ( F )  @{  a  }\n",
        "// prettier-ignore\ncomponent A( p as { a,  b: {c} }: P )  {  }\n",
        "// prettier-ignore\ncomponent A( p:   { a: string } )  {  }\n",
        "component A(\n  // prettier-ignore\n  a  as  b:   renders*  (// why\n C  | D),\n) {}\n",
        "// prettier-ignore\ntype T = A extends ( renders?  B )  ? 1 : 2;\n",
        "// prettier-ignore\ntype T = [ renders  (/* a */\n B),  renders 'svg' ];\n",
    ] {
        assert_format(80, source, source);
    }
}

#[test]
fn a_component_in_a_prop_is_printed() {
    let source = concat!(
        "component A(\n",
        "  a: A = () => {\n",
        "    component B(b: B) renders C @{\n",
        "      <b />;\n",
        "    }\n",
        "  },\n",
        "  c as {\n",
        "    d = () => {\n",
        "      component D() {}\n",
        "    },\n",
        "  }: C,\n",
        ") renders (B | D) {}\n",
    );
    assert_format(80, source, source);
}

#[test]
fn quotes_and_line_endings_follow_the_options() {
    let engine = EngineFormatOptions { single_quote: Some(true), ..Default::default() };
    let options = FileFormatOptions { engine, insert_final_newline: None };
    assert_format_with(
        &options,
        "component A(\"data-x\" as a: string, \"it's\" as b: string) renders \"svg\" {}",
        "component A('data-x' as a: string, \"it's\" as b: string) renders 'svg' {}\n",
    );
    let source = "component A(\r\n  a // why\r\n  as b: { c: string },\r\n) {}\r\n";
    let engine = EngineFormatOptions { end_of_line: Some("crlf".to_owned()), ..Default::default() };
    let options = FileFormatOptions { engine, insert_final_newline: None };
    assert_format_with(&options, source, source);
}

#[test]
fn component_and_renders_are_names_wherever_core_reads_them_as_names() {
    for source in [
        concat!(
            "import component, { type renders } from \"a\";\n",
            "component(renders(a));\n",
            "const c = a ? renders(b) : component;\n",
            "const d = { a: renders(b), renders(e) {} };\n",
            "type A = component | renders;\n",
            "type B = A extends renders ? 1 : 2;\n",
            "for (let i = 0; i < renders(a) || b > c; i++) {}\n",
        ),
        // Two comparisons.
        "a < renders(x) > y;\n",
        "a < renders(x + 1) > y;\n",
        // The words are read each on its own.
        "x = renders(a);\ntype A = { b: renders C };\n",
        "f<renders (B | C)>(renders(d));\n",
    ] {
        assert_format(80, source, source);
    }
    // As for `a < b > (c)`, these are type arguments.
    assert_format(80, "x = a < renders(x) > (y);", "x = a<renders x>(y);\n");
}

#[test]
fn a_source_that_core_rejects_is_refused_with_its_message() {
    for (source, message) in [
        (
            "component a() {}",
            "invalid TSRX at byte 10: A component's name starts with a capital letter, and 'a' doesn't.",
        ),
        ("component A(b) {}", "invalid TSRX at byte 12: A component parameter needs a type."),
        (
            "type A = renders B[];",
            "invalid TSRX at byte 17: 'renders' takes a component's name, a type parameter, 'svg', or a union of these in parentheses.",
        ),
        (
            "component A(): B {}",
            "invalid TSRX at byte 13: A component has no return type. To say what it renders, write 'renders Header' after its parameters, without a colon.",
        ),
    ] {
        let error = format_text(Path::new("App.tsrx"), source).unwrap_err();
        assert_eq!(error.to_string(), message, "{source:?}");
    }
    // Only a `.tsrx` file has the syntax.
    assert!(format_text(Path::new("app.tsx"), "component A() {}").is_err());
}
