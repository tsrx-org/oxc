//! Linting `component` declarations and `renders` types: a component is a function of one props
//! object to a rule, and every report and fix is on the authored source.

use std::{fs, path::Path};

use tsrx_lint::{LintError, LintSession, Output, PluginLabel, PluginProjection};

fn session(rules: &str) -> LintSession {
    let config = format!(
        r#"{{ "plugins": ["typescript", "react", "unicorn", "import"], "categories": {{ "correctness": "off" }}, "rules": {{ {rules} }} }}"#
    );
    LintSession::new_with_config_source(Path::new("/demo"), Some(&config), &[], false)
        .expect("an in-memory config compiles without reading the filesystem")
}

fn all(rules: &[&str]) -> LintSession {
    session(&rules.iter().map(|rule| format!(r#""{rule}": "error""#)).collect::<Vec<_>>().join(","))
}

/// Each report's rule with the authored text it is about.
fn reports<'s>(output: &Output, source: &'s str) -> Vec<(String, &'s str)> {
    let mut found = output
        .diagnostics
        .iter()
        .map(|report| {
            let span = &report.labels[0].span;
            let text = &source[span.offset as usize..(span.offset + span.length) as usize];
            (span.offset, report.rule.clone(), text)
        })
        .collect::<Vec<_>>();
    found.sort();
    found.into_iter().map(|(_, rule, text)| (rule, text)).collect()
}

#[track_caller]
fn assert_reports(session: &LintSession, source: &str, expected: &[(&str, &str)]) {
    let output = session.lint_text(Path::new("/demo/View.tsrx"), source).unwrap();
    let found = reports(&output, source);
    let found = found.iter().map(|(rule, text)| (rule.as_str(), *text)).collect::<Vec<_>>();
    assert_eq!(found, expected, "{source}");
}

#[test]
fn props_are_not_positional_parameters() {
    assert_reports(
        &session(
            r#""max-params": ["error", 1], "default-param-last": "error",
            "typescript/no-inferrable-types": "error", "func-style": "error",
            "typescript/explicit-function-return-type": "error",
            "typescript/explicit-module-boundary-types": "error", "no-unused-vars": "error""#,
        ),
        "export component A(a: string = 'x', b: number = 1, c: string, 'd-e' as f?: T, g as { h, i }: G, ...j: J) {\n\
         \x20 return <p title={a}>{c}{h}</p>;\n\
         }\n",
        &[
            ("no-unused-vars", "b"),
            ("no-unused-vars", "f"),
            ("no-unused-vars", "i"),
            ("no-unused-vars", "j"),
        ],
    );
}

#[test]
fn a_component_is_a_function_component_to_the_rules() {
    assert_reports(
        &all(&[
            "no-shadow",
            "no-param-reassign",
            "no-func-assign",
            "no-useless-rename",
            "no-inner-declarations",
            "react/rules-of-hooks",
            "react/exhaustive-deps",
            "react/no-object-type-as-default-prop",
            "react/no-unstable-nested-components",
            "import/no-default-export",
        ]),
        concat!(
            "component Card(title: string, items: string[] = [], a as a: number) {\n",
            "  { let title = 1; use(title); }\n",
            "  if (a) { useState(0); }\n",
            "  useEffect(() => { use(title); }, []);\n",
            "  title = 'x';\n",
            "  component Inner() { return <b />; }\n",
            "  return <Inner a={items} />;\n",
            "}\n",
            "Card = 1;\n",
            "{ component InBlock() { return null; } }\n",
            "export default component Last() { return null; }\n",
        ),
        &[
            ("no-object-type-as-default-prop", "[]"),
            ("no-useless-rename", "a as a"),
            ("no-shadow", "title"),
            ("rules-of-hooks", "useState(0)"),
            ("exhaustive-deps", "title"),
            ("no-param-reassign", "title"),
            ("no-unstable-nested-components", "component Inner() { return <b />; }"),
            ("no-func-assign", "Card"),
            ("no-inner-declarations", "component"),
            ("no-default-export", "default"),
        ],
    );
}

#[test]
fn types_and_render_types_are_linted_where_they_are_written() {
    assert_reports(
        &all(&[
            "typescript/no-explicit-any",
            "typescript/array-type",
            "typescript/consistent-type-imports",
            "no-undef",
            "no-unused-vars",
        ]),
        concat!(
            "import { Header, type Row, Unused } from './parts';\n",
            "import { Only } from './only';\n",
            "export component List<T, U>(rows: Array<Row>, any: { of: any }, slot?: renders* (Header | T)) renders? Only {\n",
            "  return any.of(rows, slot);\n",
            "}\n",
            "export type Slot = renders 'svg' | renders Missing;\n",
        ),
        &[
            ("consistent-type-imports", "import { Header, type Row, Unused } from './parts';"),
            ("no-unused-vars", "Unused"),
            ("consistent-type-imports", "import { Only } from './only';"),
            ("no-unused-vars", "U"),
            ("array-type", "Array<Row>"),
            ("no-explicit-any", "any"),
            ("no-undef", "Missing"),
        ],
    );
}

#[test]
fn comments_turn_a_report_in_a_header_off_as_they_stand_in_the_source() {
    assert_reports(
        &all(&["typescript/no-explicit-any", "no-unused-vars"]),
        concat!(
            "export component One(\n",
            "  // eslint-disable-next-line typescript/no-explicit-any\n",
            "  a: any,\n",
            "  b: any | 'b', // oxlint-disable-line no-explicit-any, no-unused-vars\n",
            "  c: any | 'c',\n",
            "  /* eslint-disable typescript/no-explicit-any */\n",
            "  d: any | 'd',\n",
            "  /* eslint-enable typescript/no-explicit-any */\n",
            "  e: {\n",
            "    // eslint-disable-next-line typescript/no-explicit-any\n",
            "    f: any;\n",
            "    g: any;\n",
            "  },\n",
            ") { return <b>{a}{d}{e}</b>; }\n",
            "// eslint-disable-next-line\n",
            "export component Two(a: any,\n",
            "  b: any) { return a; }\n",
        ),
        &[
            ("no-unused-vars", "c"),
            ("no-explicit-any", "any"),
            ("no-explicit-any", "any"),
            ("no-unused-vars", "b"),
            ("no-explicit-any", "any"),
        ],
    );
}

#[test]
fn fixes_change_authored_text_only() {
    let directory =
        std::env::temp_dir().join(format!("tsrx-lint-component-syntax-{}", std::process::id()));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    fs::write(
        directory.join(".oxlintrc.json"),
        r#"{ "plugins": ["typescript", "unicorn"], "rules": { "no-var": "error",
            "typescript/array-type": "error", "unicorn/no-useless-undefined": "error",
            "typescript/no-inferrable-types": "error", "no-useless-rename": "error",
            "typescript/consistent-type-imports": "error" } }"#,
    )
    .unwrap();
    let file = directory.join("View.tsrx");
    fs::write(
        &file,
        concat!(
            "import { Header } from './parts';\n",
            "export component Card(a as a: Array<string>, b: string = undefined, c: number = 1) renders Header {\n",
            "  var d = a;\n",
            "  const { e: e } = b;\n",
            "  return <Header>{d}{e}{c}</Header>;\n",
            "}\n",
        ),
    )
    .unwrap();
    let session = LintSession::new(&directory, None, &[], true).unwrap();
    session.lint_files(std::slice::from_ref(&file)).unwrap();
    // Without its default, `b` would be another prop, so that fix is left out.
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        concat!(
            "import { Header } from './parts';\n",
            "export component Card(a as a: string[], b: string = undefined, c: number = 1) renders Header {\n",
            "  const d = a;\n",
            "  const { e } = b;\n",
            "  return <Header>{d}{e}{c}</Header>;\n",
            "}\n",
        )
    );
    fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn a_header_that_core_rejects_is_one_error_at_its_place() {
    let source = "var a = 1;\ncomponent card(b: string) {}\n";
    let error = all(&["no-var"]).lint_text(Path::new("/demo/View.tsrx"), source).unwrap_err();
    assert!(matches!(error, LintError::Projection(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "invalid TSRX at byte 21: A component's name starts with a capital letter, and 'card' doesn't."
    );
    for source in ["type A = renders B[];", "component A(b) {}", "component A(): B {}"] {
        let result = all(&["no-var"]).lint_text(Path::new("/demo/View.tsrx"), source);
        assert!(matches!(result, Err(LintError::Projection(_))), "{source}: {result:?}");
    }
}

#[test]
fn the_words_lint_as_names() {
    let source = "import component, { type renders } from 'a';\n\
                  var a = component(1), b = renders(a);\n\
                  const c = a ? renders(b) : component, d = { a: renders(b), renders(e) { return e; } };\n\
                  export type A = component | renders;\n\
                  for (let i = 0; i < renders(a) || b > (c); i++) {}\n\
                  export const f = a < renders(b) > c;\n\
                  export { c, d };\n";
    assert_reports(&all(&["no-var"]), source, &[("no-var", "var")]);
}

#[test]
fn a_javascript_plugin_sees_a_function_and_its_reports_are_mapped() {
    let source =
        "export component Card(title: string, b as c: any) renders Header { return title; }\n";
    let projection = PluginProjection::new(source).unwrap();
    let projected = projection.source();
    assert!(projected.contains("function Card({title, b : c}: {title: string;b: any;})"));
    let map = |text: &str| {
        let offset = u32::try_from(projected.find(text).unwrap()).unwrap();
        let length = u32::try_from(text.len()).unwrap();
        projection.map_labels(&[PluginLabel { offset, length }]).map(|labels| {
            let [label] = labels[..] else { panic!("one label") };
            &source[label.offset as usize..(label.offset + label.length) as usize]
        })
    };
    let end = projected.trim_end().len();
    assert_eq!(map("Card"), Some("Card"));
    assert_eq!(map("function"), Some("component"));
    assert_eq!(map("function Card"), Some("component Card"));
    assert_eq!(map("b : c"), Some("b as c"));
    assert_eq!(map("any"), Some("any"));
    assert_eq!(map(&projected[projected.find("function").unwrap()..end]), Some(&source[7..82]));
    assert_eq!(map("({title"), Some("(title"));
    // The props object and its type have no authored place.
    assert_eq!(map("{title, b : c}"), None);
    assert_eq!(map("{title: string;b: any;}"), None);
}
