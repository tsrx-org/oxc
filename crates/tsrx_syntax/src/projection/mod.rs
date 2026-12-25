mod builder;
mod components;
mod format;
mod lift;
mod lint;
mod mapping;
mod marker;
mod types;

use std::borrow::Cow;

use crate::{diagnostics::ProjectionError, model::Overlay};

pub use components::copied_renders_type;
pub use format::{FormatProjection, project_for_format};
pub use lift::lift_formatted;
pub use lint::{project, project_for_lint};
pub use mapping::{MappedProjection, TypeProjection};
pub use types::project_for_types;

fn parser_overlay<'a>(
    source: &str,
    overlay: &'a Overlay,
) -> Result<Cow<'a, Overlay>, ProjectionError> {
    marker::validate_overlay_source(source, overlay)?;
    let overlay = if overlay.has_parser_metadata() {
        Cow::Borrowed(overlay)
    } else {
        Cow::Owned(crate::scan_for_parser(source)?)
    };
    components::refuse_component_syntax(source, &overlay)?;
    Ok(overlay)
}
