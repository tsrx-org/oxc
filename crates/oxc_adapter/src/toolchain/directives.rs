//! The comments that turn a rule off, read in a source that OXC can't parse.
//!
//! OXC finds them in the source it lints. A projection that moves code to another line needs their
//! places in the authored source, and OXC has no public way to read them alone. So the authored
//! comments go into an otherwise blank module, each at its own offset.

use std::{ops::Range, path::Path, sync::Arc};

use oxc_allocator::Allocator;
use oxc_linter::{ContextSubHost, ContextSubHostOptions, DisableDirectives, ModuleRecord};
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::Span;

use super::engine::LintEngine;
use crate::SourceKind;

/// The comments of an authored source, and what they turn off.
#[derive(Debug)]
pub struct AuthoredDirectives {
    /// Every comment, in source order.
    pub comments: Vec<Range<u32>>,
    directives: Option<DisableDirectives>,
}

impl AuthoredDirectives {
    /// Reads the comments of `source`. `projected` is its projection, and `map` maps a range of
    /// that to the source.
    #[must_use]
    pub fn read(
        engine: &LintEngine,
        path: &Path,
        source: &str,
        projected: &str,
        map: impl Fn(Range<u32>) -> Option<Range<u32>>,
    ) -> Self {
        let allocator = Allocator::default();
        let source_type = SourceKind::TypeScriptReact.source_type();
        let parsed = Parser::new(&allocator, projected, source_type).parse();
        let mut comments = parsed
            .program
            .comments
            .iter()
            .filter_map(|comment| map(comment.span.start..comment.span.end))
            .collect::<Vec<_>>();
        comments.sort_unstable_by_key(|comment| comment.start);

        let mut blank = source
            .bytes()
            .map(|byte| if matches!(byte, b'\n' | b'\r') { byte } else { b' ' })
            .collect::<Vec<_>>();
        for comment in &comments {
            let comment = comment.start as usize..comment.end as usize;
            blank[comment.clone()].copy_from_slice(&source.as_bytes()[comment]);
        }
        let directives = String::from_utf8(blank).ok().and_then(|blank| {
            let allocator = Allocator::default();
            let parsed = Parser::new(&allocator, &blank, source_type).parse();
            let semantic = SemanticBuilder::new_linter().build(&parsed.program).semantic;
            let record = Arc::new(ModuleRecord::new(path, &parsed.module_record, &semantic));
            let mut options = ContextSubHostOptions::default();
            options.respect_eslint_disable_directives =
                engine.config_store.respect_eslint_disable_directives();
            let hosts = vec![ContextSubHost::new(semantic, record, 0, options)];
            engine
                .linter
                .run_with_disable_directives::<false>(path, hosts, &allocator, None, None)
                .1
        });
        Self { comments, directives }
    }

    /// Whether a comment turns `rule` off for a report at `span`.
    #[must_use]
    pub fn disable(&self, rule: &str, span: Range<u32>) -> bool {
        self.directives
            .as_ref()
            .is_some_and(|directives| directives.contains(rule, Span::new(span.start, span.end)))
    }
}
