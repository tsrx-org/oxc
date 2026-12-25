//! A comment that turns a rule off for a line is about the authored line, also where the linted
//! projection writes its own code between the two.

use std::path::Path;

use tsrx_lint::LintSession;

/// Lints `source`, where a comment is about each `console.log(0)` and none about a
/// `console.log(1)`.
fn assert_only_uncovered(source: &str) {
    let output = LintSession::new_with_config_source(
        Path::new("/demo"),
        Some(r#"{ "categories": { "correctness": "off" }, "rules": { "no-console": "error" } }"#),
        &[],
        false,
    )
    .expect("an in-memory config compiles without reading the filesystem")
    .lint_text(Path::new("/demo/View.tsrx"), source)
    .expect("the source lints");
    let mut reported =
        output.diagnostics.iter().map(|it| it.labels[0].span.offset as usize).collect::<Vec<_>>();
    reported.sort_unstable();
    let uncovered = source.match_indices("console.log(1)").map(|(at, _)| at).collect::<Vec<_>>();
    assert_eq!(reported, uncovered, "{source}");
}

const CONTROLS: [&str; 6] = [
    "@if (console.log(N)) { <b /> }",
    "@for (const item of console.log(N)) { <b>{item}</b> }",
    "@for (const item of console.log(N); index i; key item) { <b title={i} /> }",
    "@switch (console.log(N)) { @default: { <b /> } }",
    "@try { <b title={console.log(N)} /> } @catch { <i /> }",
    "<b title={console.log(N)} />",
];

#[test]
fn a_comment_covers_the_next_line_of_markup() {
    for control in CONTROLS {
        let covered = control.replace('N', "0");
        let uncovered = control.replace('N', "1");
        for comment in [
            "{/* eslint-disable-next-line no-console */}",
            "/* oxlint-disable-next-line */",
            "// eslint-disable-next-line no-console",
            "text // oxlint-disable-next-line",
        ] {
            for newline in ["\n", "\r\n"] {
                let source = [
                    "const view = <ul>",
                    &uncovered,
                    comment,
                    &covered,
                    &uncovered,
                    "// a comment",
                    comment,
                    &format!("  {covered} // another comment"),
                    &uncovered,
                    "</ul>;",
                    "",
                ];
                assert_only_uncovered(&source.join(newline));
            }
        }
    }
}

#[test]
fn a_comment_covers_the_next_line_of_code() {
    for control in &CONTROLS[..5] {
        let covered = control.replace('N', "0");
        let uncovered = control.replace('N', "1");
        assert_only_uncovered(&format!(
            "const pick = (ok) => {{\n  \
               // eslint-disable-next-line no-console\n  \
               const first = ok && {covered};\n  \
               const second = ok && {uncovered};\n  \
               // eslint-disable-next-line no-console\n  \
               return {covered};\n\
             }};\n\
             function View() @{{\n  \
               {uncovered}\n  \
               // eslint-disable-next-line no-console\n  \
               {covered}\n  \
               {uncovered}\n\
             }}\n",
        ));
    }
}

#[test]
fn a_comment_covers_its_own_line_in_a_control() {
    assert_only_uncovered(
        "const pick = () => {\n  \
           console.log(1);\n  \
           return [console.log(0), @try { /* oxlint-disable-line no-console */\n    \
             <b title={console.log(1)} />\n  \
           } @catch { <i /> }];\n\
         };\n\
         const view = <ul>\n  \
           <b title={console.log(1)} />\n  \
           {console.log(0)} @if (console.log(0)) { // eslint-disable-line\n    \
             <b title={console.log(1)} />\n  \
           }\n\
         </ul>;\n",
    );
}

/// Only the first line of the header is the comment's next line.
#[test]
fn a_comment_does_not_cover_the_rest_of_a_header_on_several_lines() {
    assert_only_uncovered(
        "const view = <ul>\n  \
           {/* eslint-disable-next-line no-console */}\n  \
           @for (const item of console.log(0);\n    \
             key console.log(1)\n  \
           ) {\n    \
             <b>{item}</b>\n  \
           }\n  \
           {/* eslint-disable-next-line no-console */}\n  \
           @for (\n    \
             const item\n    \
             of console.log(1);\n    \
             key console.log(0)) { // eslint-disable-line\n    \
             <b>{item}</b>\n  \
           }\n\
         </ul>;\n",
    );
}
