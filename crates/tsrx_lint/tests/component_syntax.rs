//! A file with a `component` declaration or a `renders` type is one named, positioned error that
//! says what isn't supported, and the rest of the batch lints. A file that uses the words as names
//! lints as before.

use std::{fs, path::Path};

use tsrx_lint::{LintError, LintSession};

const CONFIG: &str = r#"{ "rules": { "no-var": "error" } }"#;

fn session() -> LintSession {
    LintSession::new_with_config_source(Path::new("/demo"), Some(CONFIG), &[], false)
        .expect("an in-memory config compiles without reading the filesystem")
}

#[test]
fn a_component_or_a_renders_type_is_refused_by_name() {
    for (source, offset, construct) in [
        ("var a = 1;\nexport component Foo() @{ <a /> }\n", 18, "`component` declaration"),
        ("type A = renders? B;\n", 9, "`renders` type"),
        ("var a = b as renders* C;\n", 13, "`renders` type"),
        ("var a = f<renders (B | C)>(d);\n", 10, "`renders` type"),
        // OXC reads a property and a call signature in the first, and rejects the second.
        ("type A = { b: renders (C) };\n", 14, "`renders` type"),
        ("type A = renders (B)\nvar b = renders(a);\n", 9, "`renders` type"),
    ] {
        let error = session().lint_text(Path::new("/demo/View.tsrx"), source).unwrap_err();
        assert!(matches!(error, LintError::Projection(_)), "{source:?}: {error:?}");
        assert_eq!(
            error.to_string(),
            format!("unsupported TSRX {construct} at byte {offset}"),
            "{source:?}"
        );
    }
}

#[test]
fn the_rest_of_a_batch_lints_and_the_refused_file_is_left_alone() {
    let directory =
        std::env::temp_dir().join(format!("tsrx-lint-component-syntax-{}", std::process::id()));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join(".oxlintrc.json"), CONFIG).unwrap();
    let refused = directory.join("refused.tsrx");
    let plain = directory.join("plain.tsrx");
    let source = "var a = 1;\nexport component Foo() @{ <a /> }\n";
    fs::write(&refused, source).unwrap();
    fs::write(&plain, "var component = renders(1);\nexport { component };\n").unwrap();

    let session = LintSession::new(&directory, None, &[], true).unwrap();
    let outputs = session.lint_files(&[refused.clone(), plain.clone()]).unwrap();
    let [failed, linted] = &outputs[..] else { panic!("both files report") };
    let [diagnostic] = &failed.diagnostics[..] else { panic!("one error: {failed:?}") };
    assert!(diagnostic.filename.ends_with("refused.tsrx"), "{}", diagnostic.filename);
    assert_eq!(diagnostic.severity, "error");
    assert_eq!(diagnostic.message, "unsupported TSRX `component` declaration at byte 18");
    assert_eq!(diagnostic.labels[0].span.offset, 18);
    assert!(linted.diagnostics.is_empty(), "{:?}", linted.diagnostics);
    assert_eq!(fs::read_to_string(&refused).unwrap(), source);
    assert_eq!(
        fs::read_to_string(&plain).unwrap(),
        "const component = renders(1);\nexport { component };\n"
    );
    fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn the_words_lint_as_names() {
    let source = "import component, { type renders } from 'a';\n\
                  var a = component(1), b = renders(a);\n\
                  const c = a ? renders(b) : component, d = { a: renders(b), renders(e) { return e; } };\n\
                  export type A = component | renders;\n\
                  for (let i = 0; i < renders(a) || b > (c); i++) {}\n\
                  export { c, d };\n";
    let output = session().lint_text(Path::new("/demo/View.tsrx"), source).unwrap();
    let codes = output.diagnostics.iter().map(|item| item.code.as_str()).collect::<Vec<_>>();
    assert_eq!(codes, ["eslint(no-var)"]);
}
