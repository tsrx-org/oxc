//! Comments that turn off a report in a component's header.
//!
//! The projections write a header's types behind its names, so a comment may not be on the line
//! before the type it is about, as it is in the authored source. These reports are checked against
//! the authored source instead. The type lane's are all checked here, because the syntax lane's
//! projection doesn't have the code of a header in source order, which finding a report in it needs.

use std::path::Path;

use oxc_adapter::{AuthoredDirectives, EngineDiagnostic, EngineSpan};

use crate::{pipeline::PreparedSource, session::LintSession};

/// TypeScript's code for a `@ts-expect-error` without an error.
const UNUSED_EXPECT_ERROR: &str = "typescript(TS2578)";

pub(crate) struct ComponentComments<'a> {
    source: &'a str,
    prepared: &'a PreparedSource,
    directives: AuthoredDirectives,
}

impl<'a> ComponentComments<'a> {
    /// `None` for a source without a component, or without a comment that turns a report off.
    pub(crate) fn new(
        session: &LintSession,
        path: &Path,
        source: &'a str,
        prepared: &'a PreparedSource,
    ) -> Option<Self> {
        let projection = prepared.projection.as_ref().filter(|it| it.has_components())?;
        if !["lint-disable", "@ts-"].iter().any(|word| source.contains(word)) {
            return None;
        }
        let map = |range| projection.map_range(range);
        let directives =
            AuthoredDirectives::read(&session.engine, path, source, projection.source(), map);
        Some(Self { source, prepared, directives })
    }

    fn is_in_header(&self, label: &EngineSpan) -> bool {
        self.prepared
            .projection
            .as_ref()
            .is_some_and(|projection| projection.is_in_component_header(label.offset))
    }

    fn disables(&self, diagnostic: &EngineDiagnostic, label: &EngineSpan) -> bool {
        diagnostic.rule.as_ref().is_some_and(|rule| {
            self.directives.disable(rule, label.offset..label.offset + label.length)
        })
    }

    /// Drops the syntax lane's reports that a comment turns off.
    pub(crate) fn retain_syntax(&self, diagnostics: &mut Vec<EngineDiagnostic>) {
        diagnostics.retain(|diagnostic| {
            !diagnostic
                .labels
                .first()
                .is_some_and(|label| self.is_in_header(label) && self.disables(diagnostic, label))
        });
    }

    /// Drops the type lane's reports that a comment turns off, and TypeScript's report on such a
    /// comment.
    pub(crate) fn retain_types(&self, diagnostics: &mut Vec<EngineDiagnostic>) {
        let mut used = Vec::new();
        diagnostics.retain(|diagnostic| {
            // Its own range is a rule's last label.
            let Some(label) = diagnostic.labels.last() else {
                return true;
            };
            if diagnostic.rule.is_some() {
                return !self.disables(diagnostic, label);
            }
            if diagnostic.code == UNUSED_EXPECT_ERROR || !self.is_in_header(label) {
                return true;
            }
            let comment = self.typescript_comment(label.offset);
            used.extend(comment);
            comment.is_none()
        });
        diagnostics.retain(|diagnostic| {
            diagnostic.code != UNUSED_EXPECT_ERROR
                || !diagnostic.labels.iter().any(|label| {
                    used.iter().any(|&end| label.offset < end && end <= label.offset + label.length)
                })
        });
    }

    /// The end of the `@ts-expect-error` or `@ts-ignore` comment for the line of `offset`. As in
    /// TypeScript, only blank lines and line comments can be between them.
    fn typescript_comment(&self, offset: u32) -> Option<u32> {
        let mut line_start = self.line_start(offset as usize);
        while line_start > 0 {
            let line_end = line_start - 1;
            line_start = self.line_start(line_end);
            let comment = self.directives.comments.iter().find(|comment| {
                (line_start..=line_end).contains(&(comment.end as usize))
                    && is_typescript_directive(
                        &self.source[comment.start as usize..comment.end as usize],
                    )
            });
            if let Some(comment) = comment {
                return Some(comment.end);
            }
            let line = self.source[line_start..line_end].trim();
            if !line.is_empty() && !line.starts_with("//") {
                return None;
            }
        }
        None
    }

    fn line_start(&self, offset: usize) -> usize {
        self.source[..offset].rfind('\n').map_or(0, |end| end + 1)
    }
}

/// Whether TypeScript reads `comment` as one that expects or ignores an error. A block comment has
/// to say so on its last line.
fn is_typescript_directive(comment: &str) -> bool {
    let text = comment.strip_prefix("//").map_or_else(
        || {
            let last = comment.lines().next_back().unwrap_or_default().trim_start();
            last.trim_start_matches(['/', '*'])
        },
        |text| text.strip_prefix('/').unwrap_or(text),
    );
    let text = text.trim_start();
    text.starts_with("@ts-expect-error") || text.starts_with("@ts-ignore")
}

#[cfg(test)]
mod tests {
    use super::is_typescript_directive;

    #[test]
    fn typescript_directives_are_read_as_typescript_reads_them() {
        for comment in [
            "// @ts-expect-error: why",
            "///@ts-ignore",
            "/* @ts-ignore */",
            "/**\n * why\n * @ts-expect-error */",
        ] {
            assert!(is_typescript_directive(comment), "{comment}");
        }
        for comment in
            ["// see @ts-ignore", "//// @ts-ignore", "/* @ts-ignore\n */", "// @ts-nocheck"]
        {
            assert!(!is_typescript_directive(comment), "{comment}");
        }
    }
}
