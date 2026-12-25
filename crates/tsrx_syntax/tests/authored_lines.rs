//! A disable comment is about a line, and OXC and TypeScript read it in a projection. So the
//! projections that are linted keep the authored lines, whatever they write around the code.

use tsrx_syntax::{project_for_lint, project_for_types, scan_for_parser};

/// The one-based line of each `at_…` name.
fn lines_of_names(source: &str) -> Vec<(&str, usize)> {
    source
        .lines()
        .enumerate()
        .flat_map(|(index, line)| {
            line.match_indices("at_").map(move |(start, _)| {
                let name = &line[start..];
                let end = name
                    .find(|character: char| !character.is_ascii_alphanumeric() && character != '_')
                    .unwrap_or(name.len());
                (&name[..end], index + 1)
            })
        })
        .collect()
}

#[test]
fn controls_and_comments_keep_the_authored_lines() {
    let source = concat!(
        "const View = (at_props) => <ul>\n",
        "  {/* at_comment */}\n",
        "  @if (at_if) { <b /> } @else { <i title={at_else} /> }\n",
        "  @for (const item of at_for) { <li>{item}</li> }\n",
        "  @switch (at_switch) { @case 1: { <b /> } }\n",
        "  @try { <p /> } @pending { <q /> } @catch (at_catch) { <s /> }\n",
        "  // at_line_comment\n",
        "  // at_second_line_comment\n",
        "\n",
        "  <em title={at_blank_line} /> // at_trailing_comment\n",
        "  at_text // at_comment_after_text\n",
        "  at_more_text\n",
        "  /* at_block_comment */ <u />\n",
        "</ul>;\n",
        "const pick = () => { return @try { <b title={at_expression} /> } @catch { <i /> }; };\n",
        "at_end();\n",
    );
    for source in [source.to_owned(), source.replace('\n', "\r\n")] {
        let overlay = scan_for_parser(&source).unwrap();
        let lint = project_for_lint(&source, &overlay).unwrap();
        let types = project_for_types(&source, &overlay).unwrap();
        for projected in [lint.source(), types.source()] {
            assert_eq!(lines_of_names(projected), lines_of_names(&source), "{projected}");
        }
    }
}

/// The projections put the parts of an annotated header together again.
#[test]
fn a_header_on_several_lines_stays_on_them() {
    let source = concat!(
        "const view = <ul>\n",
        "  @for (\n",
        "    const at_item\n",
        "    of at_items;\n",
        "    index at_index;\n",
        "    key at_key\n",
        "  ) { <li title={at_body} />\n",
        "  }\n",
        "</ul>;\n",
        "at_end();\n",
    );
    let overlay = scan_for_parser(source).unwrap();
    let lint = project_for_lint(source, &overlay).unwrap();
    assert_eq!(lines_of_names(lint.source()), lines_of_names(source), "{}", lint.source());

    // The type lane has the index and the key in the body.
    let types = project_for_types(source, &overlay).unwrap();
    let types = lines_of_names(types.source());
    assert_eq!(types[..2], [("at_item", 3), ("at_items", 4)]);
}
