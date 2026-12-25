use crate::model::ByteSpan;

/// One unchanged affine segment between projected TSX and authored TSRX.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectionSegment {
    pub projected: ByteSpan,
    pub original_start: u32,
    pub fixable: bool,
}

impl ProjectionSegment {
    /// Whether the segment has the authored byte at `point`.
    pub(crate) const fn copies(&self, point: u32) -> bool {
        self.original_start <= point
            && point - self.original_start < self.projected.end - self.projected.start
    }
}

/// Allocation-free borrowed access to one legal-TSX projection and its source map.
#[derive(Debug, Clone, Copy)]
pub struct ProjectionView<'a> {
    pub source: &'a str,
    pub segments: &'a [ProjectionSegment],
}

/// Maps one end of a projected span to authored source, or `None` where a projection wrote the
/// byte that starts or ends there.
#[must_use]
pub fn map_endpoint(segments: &[ProjectionSegment], point: u32, is_start: bool) -> Option<u32> {
    let index = segments.partition_point(|segment| {
        if is_start { segment.projected.start <= point } else { segment.projected.start < point }
    });
    let segment = segments.get(index.checked_sub(1)?)?;
    let contains = if is_start {
        segment.projected.start <= point && point < segment.projected.end
    } else {
        segment.projected.start < point && point <= segment.projected.end
    };
    contains.then(|| segment.original_start + (point - segment.projected.start))
}

/// The projected offset of the authored byte at `point`, for a projection that copies the source in
/// order.
#[must_use]
pub fn project_authored_start(segments: &[ProjectionSegment], point: u32) -> Option<u32> {
    let index = segments.partition_point(|segment| segment.original_start <= point);
    let segment = segments.get(index.checked_sub(1)?)?;
    let original_end = segment.original_start + (segment.projected.end - segment.projected.start);
    (point < original_end).then(|| segment.projected.start + (point - segment.original_start))
}
