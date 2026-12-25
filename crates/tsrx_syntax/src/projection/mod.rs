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

pub use format::{
    FormatProjection, FormatProjectionOptions, project_for_format, project_for_format_with_options,
};
pub use lift::{
    ComponentSites, FunctionSite, OperatorSite, ParameterSite, lift_components, lift_formatted,
};
pub use lint::{project, project_for_lint};
pub use mapping::{MappedProjection, TypeProjection};
pub use types::{project_for_types, readable_types};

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
    components::require_settled(&overlay)?;
    Ok(overlay)
}
