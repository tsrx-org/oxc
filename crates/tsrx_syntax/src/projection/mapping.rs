use std::ops::Range;

use crate::{
    model::ByteSpan,
    projection_view::{ProjectionSegment, ProjectionView, map_endpoint, project_authored_start},
};

/// Legal TSX plus an affine map for ranges copied byte-for-byte from authored TSRX.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedProjection {
    pub(super) projected: String,
    pub(super) segments: Vec<ProjectionSegment>,
    pub(super) dynamic_prefix: Option<String>,
    pub(super) dynamic_count: u32,
    pub(super) dynamic_offsets: Vec<u32>,
    pub(super) synthetic_generator_spans: Vec<ByteSpan>,
    pub(super) synthetic_callee_spans: Vec<(u32, u32)>,
    /// The header of each component, in source order.
    pub(super) component_headers: Vec<ComponentHeader>,
}

/// One component up to its body, which the projection writes as a function's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ComponentHeader {
    /// Where the projection has it.
    pub(super) start: u32,
    pub(super) end: u32,
    pub(super) authored: ByteSpan,
}

/// The lengths of `component` and of the `function` the projection writes for it.
pub(super) const AUTHORED_KEYWORD: u32 = 9;
pub(super) const PROJECTED_KEYWORD: u32 = 8;

/// Legal TSX for TypeScript-Go plus an authored-byte map.
///
/// This is deliberately distinct from [`MappedProjection`]. The syntax-lint projection only has
/// to satisfy OXC's parser and built-in rules; the type projection also declares its synthetic
/// helpers so they cannot erase surrounding TypeScript types or create false missing-name errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeProjection {
    pub(super) projected: String,
    pub(super) segments: Vec<ProjectionSegment>,
    /// Projected span of each `return` that ends a function body `@{ … }`, in source order.
    pub(super) body_returns: Vec<ByteSpan>,
}

impl TypeProjection {
    #[must_use]
    pub fn source(&self) -> &str {
        &self.projected
    }

    #[must_use]
    pub fn view(&self) -> ProjectionView<'_> {
        ProjectionView { source: &self.projected, segments: &self.segments }
    }

    /// Maps a diagnostic whose first and last bytes are both anchored in authored source.
    ///
    /// TypeScript diagnostics can span synthetic control scaffolding between two authored tokens.
    /// The endpoints must still map monotonically; diagnostics wholly inside generated helpers are
    /// rejected.
    #[must_use]
    pub fn map_range(&self, range: Range<u32>) -> Option<Range<u32>> {
        if range.start > range.end {
            return None;
        }
        if range.is_empty() {
            return self.map_endpoint(range.start, true).map(|point| point..point);
        }
        let start = self.map_endpoint(range.start, true)?;
        let end = self
            .map_endpoint(range.end, false)
            .or_else(|| self.map_end_before_body_return(range.clone()))?;
        (start <= end).then_some(start..end)
    }

    /// Maps the end of a range that runs from authored code into the `return` the projection
    /// wrote to end a function body, onto the last authored byte before that `return`.
    ///
    /// TypeScript reports a run of unreachable statements as one range. After an authored
    /// `return` or `throw`, the run takes in the synthetic `return` too, so without this the
    /// whole report, authored statements included, would have no authored end and be dropped.
    /// Trailing whitespace is left out, so the range ends where the last authored statement does.
    fn map_end_before_body_return(&self, range: Range<u32>) -> Option<u32> {
        let body_return = self
            .body_returns
            .iter()
            .find(|span| (span.start + 1..=span.end).contains(&range.end))?;
        if range.start >= body_return.start {
            return None;
        }
        let authored = self.projected.get(range.start as usize..body_return.start as usize)?;
        let trimmed = u32::try_from(authored.trim_end().len()).ok()?;
        if trimmed == 0 {
            return None;
        }
        self.map_endpoint(range.start + trimmed, false)
    }

    /// Maps a fix only when the complete edit is one unchanged affine authored segment.
    #[must_use]
    pub fn map_fix_range(&self, range: Range<u32>) -> Option<Range<u32>> {
        map_single_segment(&self.segments, range, true)
    }

    fn map_endpoint(&self, point: u32, start: bool) -> Option<u32> {
        map_endpoint(&self.segments, point, start)
    }
}

impl MappedProjection {
    #[must_use]
    pub fn source(&self) -> &str {
        &self.projected
    }

    #[must_use]
    pub fn view(&self) -> ProjectionView<'_> {
        ProjectionView { source: &self.projected, segments: &self.segments }
    }

    /// Maps a projected range only when every byte belongs to one unchanged authored segment.
    #[must_use]
    pub fn map_range(&self, range: Range<u32>) -> Option<Range<u32>> {
        self.map_range_with(range, false)
    }

    /// Maps a projected fix only when it is affine and cannot invalidate a paired dynamic name.
    #[must_use]
    pub fn map_fix_range(&self, range: Range<u32>) -> Option<Range<u32>> {
        self.map_range_with(range, true)
    }

    /// Where this projection has an authored range, for a source without components.
    ///
    /// Only its first and last bytes have to be copied source.
    #[must_use]
    pub fn project_range(&self, authored: &Range<u32>) -> Option<Range<u32>> {
        let start = project_authored_start(&self.segments, authored.start)?;
        if authored.is_empty() {
            return Some(start..start);
        }
        let last = project_authored_start(&self.segments, authored.end - 1)?;
        Some(start..last + 1)
    }

    fn map_range_with(&self, range: Range<u32>, require_fixable: bool) -> Option<Range<u32>> {
        map_single_segment(&self.segments, range, require_fixable)
    }

    /// Whether the source has a component.
    #[must_use]
    pub const fn has_components(&self) -> bool {
        !self.component_headers.is_empty()
    }

    /// Whether an authored offset is in a component before its body.
    #[must_use]
    pub fn is_in_component_header(&self, offset: u32) -> bool {
        self.component_headers
            .iter()
            .any(|header| header.authored.start <= offset && offset < header.authored.end)
    }

    /// Maps a projected range that a component's header keeps out of one segment: a part of the
    /// header, a component, or code with components in it.
    ///
    /// Everything outside the headers must be unchanged authored source.
    #[must_use]
    pub fn map_component_range(&self, range: Range<u32>) -> Option<Range<u32>> {
        let mut headers = self
            .component_headers
            .iter()
            .filter(|header| header.start < range.end && range.start < header.end)
            .peekable();
        headers.peek()?;
        let opening = self.component_headers.iter().find(|header| header.start == range.start);
        let start = match opening {
            Some(header) if range.end == header.start + PROJECTED_KEYWORD => {
                let start = header.authored.start;
                return Some(start..start + AUTHORED_KEYWORD);
            }
            Some(header) => header.authored.start,
            None => map_endpoint(&self.segments, range.start, true)?,
        };
        let end = map_endpoint(&self.segments, range.end, false)?;
        let mut length = range.end - range.start;
        let mut measured = range.start;
        for header in headers {
            if header.start <= range.start && range.end <= header.end {
                return (start < end).then_some(start..end);
            }
            if header.start < range.start || header.end >= range.end {
                return None;
            }
            // A component in a default is a part of the header around it.
            if header.start >= measured {
                length -= header.end - header.start;
                length += header.authored.end - header.authored.start;
                measured = header.end;
            }
        }
        (end.checked_sub(start)? == length).then_some(start..end)
    }

    /// Returns the collision-free synthetic dynamic-tag namespace and expected tag count.
    #[must_use]
    pub fn dynamic_contract(&self) -> Option<(&str, u32, &[u32])> {
        if self.dynamic_count == 0 {
            return None;
        }
        self.dynamic_prefix
            .as_deref()
            .map(|prefix| (prefix, self.dynamic_count, self.dynamic_offsets.as_slice()))
    }

    /// Collision-free marker namespace used by the parser-only reconstruction lane.
    #[must_use]
    pub fn parser_marker_prefix(&self) -> Option<&str> {
        self.dynamic_prefix.as_deref()
    }

    /// Returns true when an authored range belongs to a generator introduced only as projection
    /// scaffolding. Generator-specific built-in diagnostics in these ranges are synthetic.
    #[must_use]
    pub fn is_synthetic_generator_range(&self, range: Range<u32>) -> bool {
        self.synthetic_generator_spans.iter().any(|span| span.intersects(range.start, range.end))
    }

    /// Projected byte spans of helper callees introduced by this projection.
    #[must_use]
    pub fn synthetic_callee_spans(&self) -> &[(u32, u32)] {
        &self.synthetic_callee_spans
    }
}

fn map_single_segment(
    segments: &[ProjectionSegment],
    range: Range<u32>,
    require_fixable: bool,
) -> Option<Range<u32>> {
    if range.start > range.end {
        return None;
    }
    segments.iter().find_map(|segment| {
        if require_fixable && !segment.fixable {
            return None;
        }
        let inside = if range.is_empty() {
            segment.projected.start < range.start && range.start < segment.projected.end
        } else {
            segment.projected.start <= range.start && range.end <= segment.projected.end
        };
        inside.then(|| {
            let start = segment.original_start + (range.start - segment.projected.start);
            start..start + (range.end - range.start)
        })
    })
}

#[cfg(all(test, target_pointer_width = "64"))]
mod layout_tests {
    use std::mem::size_of;

    use crate::projection_view::ProjectionSegment;

    #[test]
    fn map_segment_layout_remains_compact() {
        assert_eq!(size_of::<ProjectionSegment>(), 16);
    }
}
