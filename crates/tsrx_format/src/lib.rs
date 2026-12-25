//! Native TSRX formatting orchestration over canonical Oxfmt.

mod error;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use oxc_adapter::{
    DynamicTagContract, FormatError as EngineFormatError, FormatOptions as EngineFormatOptions,
    FormatRequest, SourceKind,
};
use serde::Deserialize;
use serde_json::Value;
use tsrx_syntax::{copied_renders_type, lift_formatted, project_for_format, scan_for_parser};

pub use error::{ConfigScope, FormatError, GlobField};
pub use oxc_adapter::OXC_REVISION;

/// Deliberate embedded-CSS boundary for this release.
///
/// `<style>` payloads never leave the current process and stay byte-exact until canonical OXC
/// CSS can share the pinned allocator graph without a downstream Cargo patch.
pub const EMBEDDED_CSS_MODE: &str = "KEEP_RAW";
pub const EMBEDDED_CSS_PARSE_COUNT: u32 = 0;
pub const EMBEDDED_CSS_FORMAT_NS: u64 = 0;
pub const EMBEDDED_CSS_USES_SUBPROCESS: bool = false;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatMode {
    Direct,
    Projected,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FormatTimings {
    pub scan_ns: u64,
    pub projection_ns: u64,
    pub parse_ns: u64,
    pub format_ns: u64,
    /// Canonical embedded-language formatting time; zero while raw CSS is preserved verbatim.
    pub embedded_format_ns: u64,
    pub lift_ns: u64,
    /// Time spent deciding whether a second pass is needed (see [`settle_format`]).
    pub check_ns: u64,
}

impl FormatTimings {
    fn add(&mut self, other: &Self) {
        self.scan_ns = self.scan_ns.saturating_add(other.scan_ns);
        self.projection_ns = self.projection_ns.saturating_add(other.projection_ns);
        self.parse_ns = self.parse_ns.saturating_add(other.parse_ns);
        self.format_ns = self.format_ns.saturating_add(other.format_ns);
        self.embedded_format_ns = self.embedded_format_ns.saturating_add(other.embedded_format_ns);
        self.lift_ns = self.lift_ns.saturating_add(other.lift_ns);
        self.check_ns = self.check_ns.saturating_add(other.check_ns);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatMetadata {
    pub native: bool,
    pub engine: &'static str,
    pub oxc_revision: &'static str,
    pub mode: FormatMode,
    /// Formatter passes taken to settle the output; one unless a pass expanded an object literal
    /// that was written flat (see [`settle_format`]).
    pub pass_count: u32,
    /// OXC parses across every pass; the pipeline parses each pass exactly once, so this always
    /// equals `pass_count`.
    pub parse_count: u32,
    /// Extra parses of the output spent deciding whether another pass is needed: one per pass
    /// that changed the file.
    pub check_parse_count: u32,
    /// Zero while style payloads use the checked raw-preservation path.
    pub embedded_parse_count: u32,
    pub is_tsrx: bool,
    pub projection_bytes: usize,
    pub marker_count: usize,
    pub style_count: usize,
    pub timings: FormatTimings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatOutput {
    pub code: String,
    pub changed: bool,
    pub metadata: FormatMetadata,
}

/// One discovered/compiled Oxfmt-compatible JSON configuration reused across a batch or editor.
pub struct FormatSession {
    cwd: PathBuf,
    config_root: PathBuf,
    config_path: Option<PathBuf>,
    config_load_ns: u64,
    base: FileFormatOptions,
    overrides: Vec<FormatOverride>,
    ignore: Option<Gitignore>,
}

#[derive(Debug, Clone, Default)]
struct FileFormatOptions {
    engine: EngineFormatOptions,
    insert_final_newline: Option<bool>,
}

struct FormatOverride {
    files: GlobSet,
    exclude_files: GlobSet,
    options: FileFormatOptions,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawOxfmtrc {
    #[serde(flatten)]
    options: RawFormatOptions,
    overrides: Vec<RawFormatOverride>,
    ignore_patterns: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawFormatOverride {
    files: Vec<String>,
    exclude_files: Vec<String>,
    options: RawFormatOptions,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawFormatOptions {
    #[serde(rename = "$schema")]
    schema: Option<Value>,
    use_tabs: Option<bool>,
    tab_width: Option<u8>,
    end_of_line: Option<String>,
    print_width: Option<u16>,
    single_quote: Option<bool>,
    jsx_single_quote: Option<bool>,
    quote_props: Option<String>,
    trailing_comma: Option<String>,
    semi: Option<bool>,
    arrow_parens: Option<String>,
    bracket_spacing: Option<bool>,
    bracket_same_line: Option<bool>,
    object_wrap: Option<String>,
    single_attribute_per_line: Option<bool>,
    embedded_language_formatting: Option<String>,
    html_whitespace_sensitivity: Option<String>,
    insert_final_newline: Option<bool>,
    /// Oxfmt's `true | false | object` import-sorting option, kept as JSON until the adapter
    /// parses it into its own revision-independent shape. Canonical Oxfmt still accepts the
    /// original `experimentalSortImports` spelling, so this reads both.
    #[serde(alias = "experimentalSortImports")]
    sort_imports: Option<Value>,
    sort_tailwindcss: Option<Value>,
    /// Oxfmt's `true | false | object` doc-comment option, kept as JSON until the adapter parses
    /// it into its own revision-independent shape.
    jsdoc: Option<Value>,
    experimental_operator_position: Option<Value>,
    experimental_ternaries: Option<Value>,
    prose_wrap: Option<Value>,
    sort_package_json: Option<Value>,
    svelte: Option<Value>,
    vue_indent_script_and_style: Option<Value>,
    #[serde(flatten)]
    unknown: BTreeMap<String, Value>,
}

impl FormatSession {
    /// Discover or explicitly load one JSON/JSONC Oxfmt configuration.
    ///
    /// # Errors
    ///
    /// Returns an error for conflicts, invalid config, JS/TS config modules, unsupported
    /// TSRX-affecting options, or malformed glob/ignore patterns.
    pub fn new(cwd: &Path, explicit_config: Option<&Path>) -> Result<Self, FormatError> {
        Self::new_with_config_base(cwd, explicit_config, None)
    }

    /// Load a materialized config while resolving relative paths from its authored directory.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid base or any invalid/unsupported formatter configuration.
    pub fn new_with_config_base(
        cwd: &Path,
        explicit_config: Option<&Path>,
        config_base: Option<&Path>,
    ) -> Result<Self, FormatError> {
        let started = Instant::now();
        let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
        if config_base.is_some() && explicit_config.is_none() {
            return Err(FormatError::BaseWithoutMaterializedConfig);
        }
        reject_editorconfig(&cwd, explicit_config)?;
        let config_path = resolve_oxfmt_config(&cwd, explicit_config)?;
        let (base, overrides, ignore_patterns, config_root) = if let Some(path) = &config_path {
            let raw = read_oxfmt_config(path)?;
            let base = raw.options.resolve(ConfigScope::Root)?;
            let overrides = raw
                .overrides
                .into_iter()
                .enumerate()
                .map(|(index, raw)| FormatOverride::new(raw, index))
                .collect::<Result<Vec<_>, _>>()?;
            let root = if let Some(config_base) = config_base {
                resolve_existing_config_base(&cwd, config_base)?
            } else {
                path.parent().unwrap_or(&cwd).to_path_buf()
            };
            (base, overrides, raw.ignore_patterns, root)
        } else {
            (FileFormatOptions::default(), Vec::new(), Vec::new(), cwd.clone())
        };
        let ignore = build_ignore(&config_root, &ignore_patterns)?;
        Ok(Self {
            cwd,
            config_root,
            config_path,
            config_load_ns: elapsed_ns(started),
            base,
            overrides,
            ignore,
        })
    }

    #[must_use]
    pub fn config_path(&self) -> Option<&Path> {
        self.config_path.as_deref()
    }

    #[must_use]
    pub fn config_load_ns(&self) -> u64 {
        self.config_load_ns
    }

    #[must_use]
    pub fn config_loads(&self) -> u32 {
        u32::from(self.config_path.is_some())
    }

    #[must_use]
    pub fn should_ignore(&self, path: &Path) -> bool {
        let path = self.absolute_path(path);
        let path = path.canonicalize().unwrap_or(path);
        if !path.starts_with(&self.config_root) {
            return false;
        }
        self.ignore
            .as_ref()
            .is_some_and(|ignore| ignore.matched_path_or_any_parents(path, false).is_ignore())
    }

    /// Format one loaded source with the options resolved for its authored path.
    ///
    /// # Errors
    ///
    /// Returns no partial output for configuration, projection, parser, formatter, or lift errors.
    pub fn format_text(&self, path: &Path, source: &str) -> Result<FormatOutput, FormatError> {
        let options = self.options_for(path);
        format_text_with_options(path, source, Some(&options))
    }

    fn absolute_path(&self, path: &Path) -> PathBuf {
        if path.is_absolute() { path.to_path_buf() } else { self.cwd.join(path) }
    }

    fn options_for(&self, path: &Path) -> FileFormatOptions {
        let absolute = self.absolute_path(path);
        let relative = absolute.strip_prefix(&self.config_root).unwrap_or(&absolute);
        let candidate = relative.to_string_lossy();
        let mut options = self.base.clone();
        for r#override in &self.overrides {
            if r#override.files.is_match(candidate.as_ref())
                && !r#override.exclude_files.is_match(candidate.as_ref())
            {
                options.merge(&r#override.options);
            }
        }
        options
    }
}

fn resolve_existing_config_base(cwd: &Path, base: &Path) -> Result<PathBuf, FormatError> {
    let base = if base.is_absolute() { base.to_path_buf() } else { cwd.join(base) };
    let base = base
        .canonicalize()
        .map_err(|error| FormatError::UnresolvableBase { path: base.clone(), error })?;
    if !base.is_dir() {
        return Err(FormatError::BaseNotDirectory { path: base });
    }
    Ok(base)
}

impl FileFormatOptions {
    fn merge(&mut self, other: &Self) {
        macro_rules! merge {
            ($($field:ident),+ $(,)?) => {
                $(if other.engine.$field.is_some() {
                    self.engine.$field.clone_from(&other.engine.$field);
                })+
            };
        }
        merge!(
            use_tabs,
            tab_width,
            end_of_line,
            print_width,
            single_quote,
            jsx_single_quote,
            quote_props,
            trailing_comma,
            semi,
            arrow_parens,
            bracket_spacing,
            bracket_same_line,
            object_wrap,
            single_attribute_per_line,
            embedded_language_formatting,
            html_whitespace_sensitivity,
            jsdoc,
            sort_imports,
        );
        if other.insert_final_newline.is_some() {
            self.insert_final_newline = other.insert_final_newline;
        }
    }
}

impl FormatOverride {
    fn new(raw: RawFormatOverride, index: usize) -> Result<Self, FormatError> {
        if raw.files.is_empty() {
            return Err(FormatError::OverrideWithoutFiles { index });
        }
        let scope = ConfigScope::Override { index };
        Ok(Self {
            files: build_globs(&raw.files, scope, GlobField::Files)?,
            exclude_files: build_globs(&raw.exclude_files, scope, GlobField::ExcludeFiles)?,
            options: raw.options.resolve(scope)?,
        })
    }
}

impl RawFormatOptions {
    fn resolve(self, scope: ConfigScope) -> Result<FileFormatOptions, FormatError> {
        let Self {
            schema,
            use_tabs,
            tab_width,
            end_of_line,
            print_width,
            single_quote,
            jsx_single_quote,
            quote_props,
            trailing_comma,
            semi,
            arrow_parens,
            bracket_spacing,
            bracket_same_line,
            object_wrap,
            single_attribute_per_line,
            embedded_language_formatting,
            html_whitespace_sensitivity,
            insert_final_newline,
            sort_imports,
            sort_tailwindcss,
            jsdoc,
            experimental_operator_position,
            experimental_ternaries,
            prose_wrap,
            sort_package_json,
            svelte,
            vue_indent_script_and_style,
            unknown,
        } = self;
        let _language_irrelevant =
            (schema, prose_wrap, sort_package_json, svelte, vue_indent_script_and_style);
        if let Some((option, _)) = unknown.into_iter().next() {
            return Err(FormatError::UnknownOption { option, scope });
        }
        reject_enabled_value(scope, "sortTailwindcss", sort_tailwindcss)?;
        if embedded_language_formatting.is_some() {
            return Err(FormatError::EmbeddedLanguageFormattingUnavailable { scope });
        }
        if experimental_operator_position.is_some() || experimental_ternaries.is_some() {
            return Err(FormatError::ExperimentalOptions { scope });
        }
        let mut engine = EngineFormatOptions {
            use_tabs,
            tab_width,
            end_of_line,
            print_width,
            single_quote,
            jsx_single_quote,
            quote_props,
            trailing_comma,
            semi,
            arrow_parens,
            bracket_spacing,
            bracket_same_line,
            object_wrap,
            single_attribute_per_line,
            embedded_language_formatting: None,
            html_whitespace_sensitivity,
            jsdoc: None,
            sort_imports: None,
        };
        // The adapter owns both of these options' shapes, so an unusable value is reported in the
        // same wording a bad value for any other Oxfmt option gets, and named with the block it
        // was authored in the way every other refusal here is.
        if let Some(jsdoc) = jsdoc {
            engine
                .set_jsdoc(&jsdoc)
                .map_err(|error| FormatError::invalid_option_value(scope, error))?;
        }
        if let Some(sort_imports) = sort_imports {
            engine
                .set_sort_imports(&sort_imports)
                .map_err(|error| FormatError::invalid_option_value(scope, error))?;
        }
        Ok(FileFormatOptions { engine, insert_final_newline })
    }
}

fn reject_enabled_value(
    scope: ConfigScope,
    option: &'static str,
    value: Option<Value>,
) -> Result<(), FormatError> {
    if value.is_some_and(|value| !value.is_null() && value != Value::Bool(false)) {
        return Err(FormatError::UnavailableOption { option, scope });
    }
    Ok(())
}

fn build_globs(
    patterns: &[String],
    scope: ConfigScope,
    field: GlobField,
) -> Result<GlobSet, FormatError> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        builder.add(Glob::new(pattern).map_err(|error| FormatError::InvalidGlob {
            scope,
            field,
            pattern: pattern.clone(),
            detail: error.to_string(),
        })?);
    }
    builder.build().map_err(|error| FormatError::UnbuildableGlobSet {
        scope,
        field,
        detail: error.to_string(),
    })
}

fn build_ignore(root: &Path, patterns: &[String]) -> Result<Option<Gitignore>, FormatError> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut builder = GitignoreBuilder::new(root);
    for pattern in patterns {
        builder.add_line(None, pattern).map_err(|error| FormatError::InvalidIgnorePattern {
            pattern: pattern.clone(),
            detail: error.to_string(),
        })?;
    }
    builder
        .build()
        .map(Some)
        .map_err(|error| FormatError::UnbuildableIgnore { detail: error.to_string() })
}

fn resolve_oxfmt_config(
    cwd: &Path,
    explicit: Option<&Path>,
) -> Result<Option<PathBuf>, FormatError> {
    if let Some(path) = explicit {
        let path = if path.is_absolute() { path.to_path_buf() } else { cwd.join(path) };
        if is_js_config(&path) {
            return Err(FormatError::ExplicitJsConfigModule);
        }
        return Ok(Some(path.canonicalize().unwrap_or(path)));
    }

    let mut directory = cwd.to_path_buf();
    loop {
        let entries = fs::read_dir(&directory)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let path = entry.path();
                let name = path.file_name()?.to_str()?;
                matches!(
                    name,
                    ".oxfmtrc.json"
                        | ".oxfmtrc.jsonc"
                        | "oxfmt.config.js"
                        | "oxfmt.config.mjs"
                        | "oxfmt.config.cjs"
                        | "oxfmt.config.ts"
                        | "oxfmt.config.mts"
                        | "oxfmt.config.cts"
                )
                .then_some(path)
            })
            .collect::<Vec<_>>();
        match entries.as_slice() {
            [] => {}
            [path] if is_js_config(path) => {
                return Err(FormatError::DiscoveredJsConfigModule);
            }
            [path] => return Ok(Some(path.canonicalize().unwrap_or_else(|_| path.clone()))),
            _ => {
                let names = entries
                    .iter()
                    .filter_map(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .collect();
                return Err(FormatError::ConflictingConfigFiles { directory, names });
            }
        }
        if !directory.pop() {
            return Ok(None);
        }
    }
}

fn reject_editorconfig(cwd: &Path, explicit: Option<&Path>) -> Result<(), FormatError> {
    if explicit.is_some_and(|path| path.file_name().is_some_and(|name| name == ".editorconfig")) {
        return Err(FormatError::EditorConfigRejected);
    }
    let mut directory = cwd.to_path_buf();
    loop {
        let path = directory.join(".editorconfig");
        if path.is_file() {
            return Err(FormatError::EditorConfigDiscovered { path });
        }
        if !directory.pop() {
            return Ok(());
        }
    }
}

fn is_js_config(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("js" | "mjs" | "cjs" | "ts" | "mts" | "cts")
    )
}

fn read_oxfmt_config(path: &Path) -> Result<RawOxfmtrc, FormatError> {
    let mut source =
        fs::read_to_string(path).map_err(|error| FormatError::unreadable_config(path, error))?;
    json_strip_comments::strip(&mut source).map_err(|error| FormatError::InvalidJsonc {
        path: path.to_path_buf(),
        detail: error.to_string(),
    })?;
    serde_json::from_str(&source).map_err(|error| FormatError::InvalidConfig {
        path: path.to_path_buf(),
        detail: error.to_string(),
    })
}

/// Formats source already owned by a caller without filesystem I/O.
///
/// Ordinary JavaScript/TypeScript source goes directly to canonical Oxfmt. `.tsrx` source is
/// scanned once, projected once with checked structural markers, parsed/formatted once by Oxfmt,
/// and lifted once. Style payloads stay byte-identical behind checked opaque markers until OXC's
/// CSS formatter is consumable without a downstream Cargo patch. A failure returns no partial
/// output and cannot mutate the caller's source.
///
/// # Errors
///
/// Returns an error for unsupported extensions, unsupported TSRX grammar, invalid projected TSX,
/// canonical Oxfmt failures, or any marker/source-fidelity violation.
pub fn format_text(path: &Path, source: &str) -> Result<FormatOutput, FormatError> {
    format_text_with_options(path, source, None)
}

/// The most formatter passes [`settle_format`] takes before it returns what it has.
///
/// The drift this settles (tsrx-org/oxc#93, oxc-project/oxc#23852) resolves on the second pass;
/// the cap keeps a pathological input from looping.
const MAX_FORMAT_PASSES: u32 = 3;

fn format_text_with_options(
    path: &Path,
    source: &str,
    options: Option<&FileFormatOptions>,
) -> Result<FormatOutput, FormatError> {
    // Oxfmt reads a lone CR in JSX text as a space, not a line break, which changes the text. A
    // CR is a line break wherever it can stand outside a literal, so it is formatted as a LF.
    if !contains_bare_carriage_return(source) {
        return settle_format(source, |input| format_once(path, input, options));
    }
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let mut output = settle_format(&normalized, |input| format_once(path, input, options))?;
    output.changed = output.code != source;
    Ok(output)
}

/// Formats again when the first pass could have changed what the next one reads, so one
/// `--write` leaves nothing for `--check`.
///
/// The formatter is not idempotent on every input: with the default `objectWrap: "preserve"`,
/// an object literal that the first pass breaks leaves a newline after `{` that the second pass
/// reads as an authored expansion, and an enclosing member chain can then pick a different
/// layout. An expanded object never collapses under `preserve`, so that can only happen when
/// the formatted text holds more pre-expanded objects than its input did
/// ([`oxc_adapter::count_expanded_objects`]). An unchanged file costs one pass, a changed file
/// one pass and one parse of its output, and only a file whose pass expanded a flat object is
/// formatted again. Pass metadata and timings are summed over the passes taken, and `changed`
/// compares the final output with the original source.
fn settle_format(
    source: &str,
    mut format: impl FnMut(&str) -> Result<(FormatOutput, DriftProbe), FormatError>,
) -> Result<FormatOutput, FormatError> {
    let (mut output, mut probe) = format(source)?;
    // Oxfmt reads a lone CR inside JSX text as ordinary whitespace rather than a line break, so
    // re-formatting CR-terminated output inserts `{" "}` around expression children (verified on
    // the pinned stock binary with plain `.tsx`). Settling would bake that upstream misread into
    // the first pass, so CR-terminated output is returned as the single pass produced it.
    if contains_bare_carriage_return(&output.code) {
        return Ok(output);
    }
    while output.changed && output.metadata.pass_count < MAX_FORMAT_PASSES {
        let started = Instant::now();
        let may_drift = probe.may_drift();
        output.metadata.check_parse_count += 1;
        output.metadata.timings.check_ns =
            output.metadata.timings.check_ns.saturating_add(elapsed_ns(started));
        if !may_drift {
            break;
        }
        let (next, next_probe) = format(&output.code)?;
        probe = next_probe;
        output.metadata.pass_count += 1;
        output.metadata.parse_count += next.metadata.parse_count;
        output.metadata.embedded_parse_count += next.metadata.embedded_parse_count;
        output.metadata.timings.add(&next.metadata.timings);
        if !next.changed {
            break;
        }
        output.code = next.code;
        output.changed = output.code != source;
    }
    Ok(output)
}

/// What one pass leaves behind for [`settle_format`] to decide whether another is needed: the
/// legal TSX the engine printed and how many pre-expanded objects its input held.
struct DriftProbe {
    formatted: String,
    source_kind: SourceKind,
    tsrx: bool,
    expanded_before: u32,
}

impl DriftProbe {
    /// One parse of the formatted text. Text that does not parse back is treated as drifting so
    /// the next pass surfaces the real error.
    fn may_drift(&self) -> bool {
        match oxc_adapter::count_expanded_objects(&self.formatted, self.source_kind, self.tsrx) {
            Ok(after) => after > self.expanded_before,
            Err(_) => true,
        }
    }
}

/// Whether `text` contains a `\r` that is not part of a `\r\n` pair.
fn contains_bare_carriage_return(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes
        .iter()
        .enumerate()
        .any(|(index, byte)| *byte == b'\r' && bytes.get(index + 1) != Some(&b'\n'))
}

fn format_once(
    path: &Path,
    source: &str,
    options: Option<&FileFormatOptions>,
) -> Result<(FormatOutput, DriftProbe), FormatError> {
    let is_tsrx = path.extension().is_some_and(|extension| extension == "tsrx");
    if !is_tsrx {
        return format_direct(path, source, options);
    }

    let mut timings = FormatTimings::default();
    let started = Instant::now();
    let overlay = scan_for_parser(source)?;
    timings.scan_ns = elapsed_ns(started);

    let started = Instant::now();
    let projection = project_for_format(source, &overlay)?;
    timings.projection_ns = elapsed_ns(started);

    let engine = oxc_adapter::format(&FormatRequest {
        parse_source: projection.source(),
        source_kind: SourceKind::TypeScriptReact,
        dynamic_tags: projection.dynamic_contract().map(|(prefix, count, original_offsets)| {
            DynamicTagContract { prefix, count, original_offsets }
        }),
        options: options.map(|options| &options.engine),
        tsrx: true,
    });
    if matches!(engine, Ok(_) | Err(EngineFormatError::Parse { .. }))
        && let Some(error) =
            copied_renders_type(source, &overlay, engine.is_ok(), oxc_adapter::parses_projection)
    {
        return Err(error.into());
    }
    let engine = engine?;
    timings.parse_ns = engine.timings.parse_ns;
    timings.format_ns = engine.timings.format_ns;

    let style_count = projection.style_count();

    let started = Instant::now();
    let code = lift_formatted(&engine.code, source, &projection)?;
    let code = apply_final_newline(code, options);
    timings.lift_ns = elapsed_ns(started);

    let output = FormatOutput {
        changed: code != source,
        code,
        metadata: FormatMetadata {
            native: true,
            engine: "oxc_formatter",
            oxc_revision: OXC_REVISION,
            mode: FormatMode::Projected,
            pass_count: 1,
            parse_count: engine.parse_count,
            check_parse_count: 0,
            embedded_parse_count: EMBEDDED_CSS_PARSE_COUNT,
            is_tsrx: true,
            projection_bytes: projection.source().len(),
            marker_count: projection.marker_count(),
            style_count,
            timings,
        },
    };
    let probe = DriftProbe {
        formatted: engine.code,
        source_kind: SourceKind::TypeScriptReact,
        tsrx: true,
        expanded_before: engine.expanded_objects,
    };
    Ok((output, probe))
}

fn format_direct(
    path: &Path,
    source: &str,
    options: Option<&FileFormatOptions>,
) -> Result<(FormatOutput, DriftProbe), FormatError> {
    let source_kind = SourceKind::from_path(path)?;
    let engine = oxc_adapter::format(&FormatRequest {
        parse_source: source,
        source_kind,
        dynamic_tags: None,
        options: options.map(|options| &options.engine),
        tsrx: false,
    })?;
    let code = apply_final_newline(engine.code, options);
    let output = FormatOutput {
        changed: code != source,
        code,
        metadata: FormatMetadata {
            native: true,
            engine: "oxc_formatter",
            oxc_revision: OXC_REVISION,
            mode: FormatMode::Direct,
            pass_count: 1,
            parse_count: engine.parse_count,
            check_parse_count: 0,
            embedded_parse_count: EMBEDDED_CSS_PARSE_COUNT,
            is_tsrx: false,
            projection_bytes: 0,
            marker_count: 0,
            style_count: 0,
            timings: FormatTimings {
                parse_ns: engine.timings.parse_ns,
                format_ns: engine.timings.format_ns,
                ..FormatTimings::default()
            },
        },
    };
    let probe = DriftProbe {
        formatted: output.code.clone(),
        source_kind,
        tsrx: false,
        expanded_before: engine.expanded_objects,
    };
    Ok((output, probe))
}

fn apply_final_newline(mut code: String, options: Option<&FileFormatOptions>) -> String {
    if options.and_then(|options| options.insert_final_newline) == Some(false) {
        while code.ends_with('\n') || code.ends_with('\r') {
            code.pop();
        }
    }
    code
}

fn elapsed_ns(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::{
        ConfigScope, EMBEDDED_CSS_FORMAT_NS, EMBEDDED_CSS_MODE, EMBEDDED_CSS_PARSE_COUNT,
        EMBEDDED_CSS_USES_SUBPROCESS, EngineFormatOptions, FileFormatOptions, FormatMode,
        RawFormatOptions, format_text, format_text_with_options,
    };

    /// The options one `.oxfmtrc.json` carrying only a `jsdoc` value resolves to.
    fn jsdoc_options(value: &Value) -> FileFormatOptions {
        let mut engine = EngineFormatOptions::default();
        engine.set_jsdoc(value).expect("a usable jsdoc option");
        FileFormatOptions { engine, insert_final_newline: None }
    }

    /// The options one `.oxfmtrc.json` carrying only a `sortImports` value resolves to.
    fn sort_imports_options(value: &Value) -> FileFormatOptions {
        let mut engine = EngineFormatOptions::default();
        engine.set_sort_imports(value).expect("a usable sortImports option");
        FileFormatOptions { engine, insert_final_newline: None }
    }

    /// The options one whole authored root configuration resolves to.
    ///
    /// This goes through the same deserialize-then-resolve path a discovered `.oxfmtrc.json`
    /// takes, so a test can pin how several options compose rather than how one behaves alone.
    fn root_options(config: &Value) -> FileFormatOptions {
        serde_json::from_value::<RawFormatOptions>(config.clone())
            .expect("a readable Oxfmt configuration")
            .resolve(ConfigScope::Root)
            .expect("a usable Oxfmt configuration")
    }

    /// The error one authored options block is refused with, in the scope it was authored in.
    fn scoped_error(config: &Value, scope: ConfigScope) -> String {
        serde_json::from_value::<RawFormatOptions>(config.clone())
            .expect("a readable Oxfmt configuration")
            .resolve(scope)
            .expect_err("an unusable Oxfmt configuration")
            .to_string()
    }

    /// The error one authored root configuration is refused with.
    fn root_error(config: &Value) -> String {
        scoped_error(config, ConfigScope::Root)
    }

    #[test]
    fn jsx_text_comments_keep_their_own_lines_and_meaning() {
        // `@tsrx/core` 0.5 reads a JavaScript comment in JSX text as a comment, the `{}` child
        // TSX writes as `{/* note */}`. Oxfmt formats each one as that child, and the lift takes
        // the braces off again, so a `//` keeps its own line and `b` never joins it.
        let source = concat!(
            "export function App({ a, b }) @{\n",
            "\t<div>\n",
            "\t\ta\n",
            "\t\t// note\n",
            "\t\tb /* inline */ c\n",
            "\t\t// <b>x</b>\n",
            "\t\t/* {a} */\n",
            "\t\t<i>y</i>\n",
            "\t</div>\n",
            "}\n",
            "\n",
            "export function Plain() {\n",
            "\treturn <p>a /* x */ b<b /> // c\n",
            "\t\td</p>;\n",
            "}\n",
        );
        let first = format_text(Path::new("App.tsrx"), source).unwrap();
        assert_eq!(
            first.code,
            concat!(
                "export function App({ a, b }) @{\n",
                "  <div>\n",
                "    a\n",
                "    // note\n",
                "    b /* inline */ c\n",
                "    // <b>x</b>\n",
                "    /* {a} */\n",
                "    <i>y</i>\n",
                "  </div>;\n",
                "}\n",
                "\n",
                "export function Plain() {\n",
                "  return (\n",
                "    <p>\n",
                "      a /* x */ b<b /> // c\n",
                "      d\n",
                "    </p>\n",
                "  );\n",
                "}\n",
            )
        );
        let second = format_text(Path::new("App.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);
    }

    #[test]
    fn jsx_text_comments_keep_authored_spaces_and_line_endings() {
        // Bugbot on tsrx-org/oxc#119: the lift took an authored `{" "}` beside a comment for
        // Oxfmt's spacer and dropped the space, and wrote comment runs back with LF line breaks
        // in a CRLF file. The lift now only takes the braces off, in the file's line ending.
        let source = "export function App() @{\n\t<p className=\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"><b>qqqqqqqqqqqqqqqqqqqqqqq</b>{\" \"}/* a */ xxxxxxxxxxxxxxxxxxxxx{\" \"}<i>y</i></p>\n}\n";
        let first = format_text(Path::new("App.tsrx"), source).unwrap();
        assert_eq!(
            first.code,
            "export function App() @{\n  <p className=\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\">\n    <b>qqqqqqqqqqqqqqqqqqqqqqq</b> /* a */ xxxxxxxxxxxxxxxxxxxxx <i>y</i>\n  </p>;\n}\n"
        );
        assert_eq!(format_text(Path::new("App.tsrx"), &first.code).unwrap().code, first.code);

        let source = "export function App() @{\r\n\t<p>\r\n\t\ta /* one\r\n\t\ttwo */ b\r\n\t\t// c\r\n\t</p>\r\n}\r\n";
        let options = root_options(&json!({ "endOfLine": "crlf" }));
        let first =
            format_text_with_options(Path::new("App.tsrx"), source, Some(&options)).unwrap();
        assert!(first.code.contains("// c\r\n"), "{:?}", first.code);
        assert_eq!(first.code.matches('\n').count(), first.code.matches("\r\n").count());
        let second =
            format_text_with_options(Path::new("App.tsrx"), &first.code, Some(&options)).unwrap();
        assert_eq!(second.code, first.code);

        // tsrx-org/oxc#126 review: a comment stays on the line the author wrote it on where
        // Oxfmt broke it off, and a CR-only file keeps its text.
        for (source, expected) in [
            (
                "export function App({ x }) @{\n\t<div>\n\t\t@if (x) {\n\t\t\t<i />\n\t\t} // e\n\t\t/* a *//* b */\n\t\t/*\n\t\t * x\n\t\t */\n\t\ty\n\t</div>\n}\n",
                "export function App({ x }) @{\n  <div>\n    @if (x) {\n      <i />;\n    } // e\n    /* a *//* b */\n    /*\n     * x\n     */\n    y\n  </div>;\n}\n",
            ),
            (
                "export function App() @{\r\t<p>\r\t\ta // c\r\t\tb\r\t</p>\r}\r",
                "export function App() @{\n  <p>\n    a // c\n    b\n  </p>;\n}\n",
            ),
        ] {
            let first = format_text(Path::new("App.tsrx"), source).unwrap();
            assert_eq!(first.code, expected);
            assert_eq!(format_text(Path::new("App.tsrx"), &first.code).unwrap().code, expected);
        }
    }

    #[test]
    fn slashes_glued_to_a_jsx_text_block_comment_stay_text() {
        // `@tsrx/core` reads `//` right after `*/` as text. Where Oxfmt broke the line between
        // them, the `//` started a line and became a comment, so `// two three` stopped rendering.
        let source = "export function App() @{\n  <p>one /* x */// two three</p>\n}\n";
        let options = root_options(&json!({ "printWidth": 18 }));
        let first =
            format_text_with_options(Path::new("App.tsrx"), source, Some(&options)).unwrap();
        assert!(first.code.contains("/* x */// two"), "{}", first.code);
        let second =
            format_text_with_options(Path::new("App.tsrx"), &first.code, Some(&options)).unwrap();
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn a_space_before_a_jsx_text_comment_keeps_its_spacer_on_its_own_line() {
        // A space after an opening tag and before a comment is a text child. Oxfmt prints it as
        // `{" "}` on its own line, and the lift turned that into a plain space at the start of a
        // line, which JSX drops, so `<div> /* c */<b />` lost its space.
        for (source, expected) in [
            (
                "export function App() @{\n  <div> /* c */\n    <b />\n  </div>\n}\n",
                "export function App() @{\n  <div>\n    {\" \"}\n    /* c */\n    <b />\n  </div>;\n}\n",
            ),
            (
                "export function App() @{\n  <div> // c\n    <b />\n  </div>\n}\n",
                "export function App() @{\n  <div>\n    {\" \"}\n    // c\n    <b />\n  </div>;\n}\n",
            ),
        ] {
            let first = format_text(Path::new("App.tsrx"), source).unwrap();
            assert_eq!(first.code, expected);
            assert_eq!(format_text(Path::new("App.tsrx"), &first.code).unwrap().code, expected);
        }
    }

    #[test]
    fn a_gt_and_an_unowned_branch_keyword_in_jsx_text_format_as_text() {
        // tsrx-org/oxc#145 and #146: `@tsrx/core` reads a `>` in JSX text, and an `@else` no
        // control owns, as text. The projection writes a private-use stand-in for each `>` that
        // Oxfmt keeps as a word of the text, even where it wraps the line before one, and the
        // lift writes the `>` back. A private-use character the author wrote is left alone.
        let source = concat!(
            "export function App() @{\n",
            "\t<div>\n",
            "\t\t<p>a > b</p>\n",
            "\t\t<p>></p>\n",
            "\t\t<code>@else</code> <code>@empty</code> me@catch.com\n",
            "\t\t@if (x) {\n",
            "\t\t\t<p>c > d</p>\n",
            "\t\t} @else {\n",
            "\t\t\t<p>@pending > none</p>\n",
            "\t\t}\n",
            "\t\t<p>a very long line of text with many words that will surely need to wrap > past the print width > limit</p>\n",
            "\t</div>\n",
            "}\n",
            "\n",
            "export function Plain() {\n",
            "\treturn <p>\u{e000} a > b</p>;\n",
            "}\n",
        );
        let first = format_text(Path::new("App.tsrx"), source).unwrap();
        assert_eq!(
            first.code,
            concat!(
                "export function App() @{\n",
                "  <div>\n",
                "    <p>a > b</p>\n",
                "    <p>></p>\n",
                "    <code>@else</code> <code>@empty</code> me@catch.com\n",
                "    @if (x) {\n",
                "      <p>c > d</p>;\n",
                "    } @else {\n",
                "      <p>@pending > none</p>;\n",
                "    }\n",
                "    <p>\n",
                "      a very long line of text with many words that will surely need to wrap > past the print width\n",
                "      > limit\n",
                "    </p>\n",
                "  </div>;\n",
                "}\n",
                "\n",
                "export function Plain() {\n",
                "  return <p>\u{e000} a > b</p>;\n",
                "}\n",
            )
        );
        let second = format_text(Path::new("App.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);
    }

    #[test]
    fn shorthand_attributes_print_back_as_shorthand_in_every_jsx() {
        // tsrx-org/oxc#147 and #148: `{name}` is `name={name}` on a dynamic tag and in plain JSX,
        // as `@tsrx/core` reads it, and prints back as written: trivia inside its braces follows
        // Oxfmt's container layout, and a reserved word such as `{class}` keeps its name.
        let source = concat!(
            "export function Heading({ tag, id, href }) @{\n",
            "\t<div>\n",
            "\t\t<{tag} {id} />\n",
            "\t\t<{tag} class=\"h\" { id }>{id}</{tag}>\n",
            "\t\t<a{href} {/* note */ href} {class} {this} />\n",
            "\t</div>\n",
            "}\n",
            "\n",
            "export function link({ href }) {\n",
            "\treturn <a {href} data-x={1} />;\n",
            "}\n",
            "\n",
            "const arrow = (href) => <a {href} />;\n",
        );
        let first = format_text(Path::new("App.tsrx"), source).unwrap();
        assert_eq!(
            first.code,
            concat!(
                "export function Heading({ tag, id, href }) @{\n",
                "  <div>\n",
                "    <{tag} {id} />\n",
                "    <{tag} class=\"h\" {id}>\n",
                "      {id}\n",
                "    </{tag}>\n",
                "    <a {href} {/* note */ href} {class} {this} />\n",
                "  </div>;\n",
                "}\n",
                "\n",
                "export function link({ href }) {\n",
                "  return <a {href} data-x={1} />;\n",
                "}\n",
                "\n",
                "const arrow = (href) => <a {href} />;\n",
            )
        );
        let second = format_text(Path::new("App.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);
    }

    #[test]
    fn component_syntax_is_refused_and_never_printed_as_something_else() {
        for (source, offset, construct) in [
            ("export component Foo() @{ <a /> }", 7, "`component` declaration"),
            ("type A = renders? B;", 9, "`renders` type"),
            ("x = a as renders* B;", 9, "`renders` type"),
            ("class A { b: renders (C) }", 13, "`renders` type"),
            // OXC reads these as something else: a property and a call signature, and two
            // comparisons.
            ("type A = { b: renders (C) };", 14, "`renders` type"),
            ("f<renders (B | C)>(d);", 2, "`renders` type"),
            // The first word is a name, whichever order the two come in.
            ("x = renders(a); type A = { b: renders (C) };", 30, "`renders` type"),
            ("type A = { b: renders (C) }; x = renders(a);", 14, "`renders` type"),
            ("x = renders(a); type A = renders (B)", 25, "`renders` type"),
        ] {
            let error = format_text(Path::new("App.tsrx"), source).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("unsupported TSRX {construct} at byte {offset}"),
                "{source:?}"
            );
        }
    }

    #[test]
    fn component_and_renders_format_as_names() {
        let source = concat!(
            "import component, { type renders } from \"a\";\n",
            "component(renders(a));\n",
            "const c = a ? renders(b) : component;\n",
            "const d = { a: renders(b), renders(e) {} };\n",
            "type A = component | renders;\n",
            "type B = A extends renders ? 1 : 2;\n",
            "for (let i = 0; i < renders(a) || b > c; i++) {}\n",
        );
        let formatted = format_text(Path::new("App.tsrx"), source).unwrap();
        assert_eq!(formatted.code, source);
    }

    #[test]
    fn type_arguments_and_signature_type_parameters_format_and_converge() {
        // tsrx-org/oxc#153: type arguments on an element, and #152: a call signature's and a
        // function type's type parameters, which a byte scanner could read as markup.
        let source = concat!(
            "interface Trigger {\n",
            "\t<P>(props: P): void;\n",
            "\tnew <P>(props: P): Trigger;\n",
            "}\n",
            "type Props<P = unknown> = P;\n",
            "type Render = <P>(props: P) => void;\n",
            "export function App() @{\n",
            "\t<main>\n",
            "\t\t<List<string> items={items} />\n",
            "\t\t<List<string>>{'a'}</List>\n",
            "\t</main>\n",
            "}\n",
        );
        let first = format_text(Path::new("App.tsrx"), source).unwrap();
        assert_eq!(
            first.code,
            concat!(
                "interface Trigger {\n",
                "  <P>(props: P): void;\n",
                "  new <P>(props: P): Trigger;\n",
                "}\n",
                "type Props<P = unknown> = P;\n",
                "type Render = <P>(props: P) => void;\n",
                "export function App() @{\n",
                "  <main>\n",
                "    <List<string> items={items} />\n",
                "    <List<string>>{\"a\"}</List>\n",
                "  </main>;\n",
                "}\n",
            )
        );
        let second = format_text(Path::new("App.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);

        // Bugbot on tsrx-org/oxc#160: a typed element that leads its line after a statement
        // without a `;` is markup, not a comparison.
        let source = "export function App() @{\n\tconst x = 1\n\t<List<string> />\n}\n";
        let first = format_text(Path::new("App.tsrx"), source).unwrap();
        assert_eq!(
            first.code,
            "export function App() @{\n  const x = 1;\n  <List<string> />;\n}\n"
        );
    }

    #[test]
    fn sort_imports_orders_a_tsrx_import_chunk_and_converges() {
        let source = concat!(
            "import { z } from \"zebra\";\n",
            "// this note belongs to apple\n",
            "import { a } from \"apple\";\n",
            "export function Card() @{<p>{a}{z}</p>}\n",
        );
        let options = sort_imports_options(&json!(true));
        let first =
            format_text_with_options(Path::new("Card.tsrx"), source, Some(&options)).unwrap();
        assert_eq!(first.metadata.mode, FormatMode::Projected);
        assert_eq!(first.metadata.parse_count, first.metadata.pass_count);
        // The comment is attached to the import it was authored above, so it travels with it.
        assert!(
            first.code.starts_with(concat!(
                "// this note belongs to apple\n",
                "import { a } from \"apple\";\n",
                "import { z } from \"zebra\";\n",
            )),
            "{}",
            first.code
        );
        // The projection markers are gone and the component body survived the reorder.
        assert!(!first.code.contains("_t"), "{}", first.code);
        assert!(first.code.contains("export function Card() @{"), "{}", first.code);

        let second =
            format_text_with_options(Path::new("Card.tsrx"), &first.code, Some(&options)).unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);

        // Without the option the authored order is left exactly as it was written.
        let untouched = format_text(Path::new("Card.tsrx"), source).unwrap();
        assert!(untouched.code.starts_with("import { z } from \"zebra\";\n"), "{}", untouched.code);
    }

    #[test]
    fn sort_imports_reorders_each_import_chunk_between_components_on_its_own() {
        let source = concat!(
            "import { z } from \"zebra\";\n",
            "import { a } from \"apple\";\n",
            "export function Card() @{<p>{a}{z}</p>}\n",
            "import { m } from \"middle\";\n",
            "import { b } from \"beta\";\n",
            "export function Other() @{<p>{m}{b}</p>}\n",
        );
        let options = sort_imports_options(&json!(true));
        let formatted =
            format_text_with_options(Path::new("Two.tsrx"), source, Some(&options)).unwrap();
        // Each run of consecutive imports sorts within itself; the second run never climbs above
        // the component authored between them.
        assert!(
            formatted.code.starts_with(concat!(
                "import { a } from \"apple\";\n",
                "import { z } from \"zebra\";\n",
                "export function Card() @{\n",
            )),
            "{}",
            formatted.code
        );
        assert!(
            formatted.code.contains(concat!(
                "}\n",
                "import { b } from \"beta\";\n",
                "import { m } from \"middle\";\n",
                "export function Other() @{\n",
            )),
            "{}",
            formatted.code
        );
        assert!(!formatted.code.contains("_t"), "{}", formatted.code);

        let again =
            format_text_with_options(Path::new("Two.tsrx"), &formatted.code, Some(&options))
                .unwrap();
        assert_eq!(again.code, formatted.code);
    }

    #[test]
    fn sort_imports_leaves_side_effect_imports_anchored_and_groups_type_imports() {
        let source = concat!(
            "import \"./reset.css\";\n",
            "import type { Shape } from \"./shape\";\n",
            "import { z } from \"zebra\";\n",
            "import { a } from \"apple\";\n",
            "export function Card() @{<p>{a}{z}</p>}\n",
        );
        let options = sort_imports_options(&json!(true));
        let formatted =
            format_text_with_options(Path::new("Side.tsrx"), source, Some(&options)).unwrap();
        // Side-effect imports are not sorted by default, so the stylesheet keeps its authored
        // position while the value imports sort and the type import lands in its own group.
        assert!(
            formatted.code.starts_with(concat!(
                "import \"./reset.css\";\n",
                "import { a } from \"apple\";\n",
                "import { z } from \"zebra\";\n",
                "\n",
                "import type { Shape } from \"./shape\";\n",
            )),
            "{}",
            formatted.code
        );
        assert!(!formatted.code.contains("_t"), "{}", formatted.code);

        let again =
            format_text_with_options(Path::new("Side.tsrx"), &formatted.code, Some(&options))
                .unwrap();
        assert_eq!(again.code, formatted.code);
    }

    #[test]
    fn the_sort_imports_object_form_selects_sub_options_and_reports_unusable_ones() {
        let source = concat!(
            "import { B } from \"Beta\";\n",
            "import { a } from \"alpha\";\n",
            "export function Card() @{<p>{a}{B}</p>}\n",
        );
        // Case-sensitive descending order with one flat group and no blank line between groups.
        let tuned = format_text_with_options(
            Path::new("Case.tsrx"),
            source,
            Some(&sort_imports_options(&json!({
                "ignoreCase": false,
                "newlinesBetween": false,
                "groups": ["external", "unknown"],
            }))),
        )
        .unwrap();
        assert!(
            tuned.code.starts_with(concat!(
                "import { B } from \"Beta\";\n",
                "import { a } from \"alpha\";\n",
            )),
            "{}",
            tuned.code
        );

        // `false` is a value, not an absent option, so it leaves the authored order alone.
        let disabled = format_text_with_options(
            Path::new("Case.tsrx"),
            source,
            Some(&sort_imports_options(&json!(false))),
        )
        .unwrap();
        assert!(disabled.code.starts_with("import { B } from \"Beta\";\n"), "{}", disabled.code);

        // Every refusal quotes canonical Oxfmt's own sentence for the same configuration.
        let unusable = |value: Value| {
            format_text_with_options(
                Path::new("Case.tsrx"),
                source,
                Some(&sort_imports_options(&value)),
            )
            .unwrap_err()
            .to_string()
        };
        assert!(
            unusable(json!({ "groups": ["nope"] }))
                .contains("unknown group name `nope` in `groups`"),
            "{}",
            unusable(json!({ "groups": ["nope"] }))
        );
        let marker_first = unusable(json!({ "groups": [{ "newlinesBetween": true }, "external"] }));
        assert!(marker_first.contains("cannot appear at the start of `groups`"), "{marker_first}");
        let marker_last = unusable(json!({ "groups": ["external", { "newlinesBetween": true }] }));
        assert!(marker_last.contains("cannot appear at the end of `groups`"), "{marker_last}");
        let incompatible = unusable(json!({ "partitionByNewline": true }));
        assert!(
            incompatible.contains(
                "`partitionByNewline: true` and `newlinesBetween: true` cannot be used together"
            ),
            "{incompatible}"
        );
        let selector = unusable(
            json!({ "customGroups": [{ "groupName": "mine", "elementNamePattern": ["x"], "selector": "nope" }] }),
        );
        assert!(
            selector.contains("unknown selector: `nope` in customGroups: `mine`"),
            "{selector}"
        );

        // A misspelled sub-option and a value of the wrong shape are refused rather than ignored.
        let mut engine = EngineFormatOptions::default();
        let misspelled =
            engine.set_sort_imports(&json!({ "ignorecase": true })).unwrap_err().to_string();
        assert!(misspelled.contains("unknown field `ignorecase`"), "{misspelled}");
        let bad_order = engine.set_sort_imports(&json!({ "order": "up" })).unwrap_err().to_string();
        assert!(bad_order.contains("expected `asc` or `desc`"), "{bad_order}");
        let bad_shape = engine.set_sort_imports(&json!("always")).unwrap_err().to_string();
        assert!(bad_shape.contains("sortImports"), "{bad_shape}");
    }

    // tsrx-org/oxc#64. Under `semi: false` Oxfmt prints `;` in front of a statement that starts
    // with `<`, and the projection writes the same `;` wherever TSRX read a statement boundary that
    // legal TSX cannot. TSRX has no hazard there: a committed markup opening that leads its line
    // begins a statement. The lift drops exactly those guards and nothing else.
    #[test]
    fn semi_false_prints_no_guard_before_a_line_leading_markup_statement() {
        let options = root_options(
            &json!({ "semi": false, "useTabs": true, "tabWidth": 2, "singleQuote": true }),
        );
        // The issue's decisive case: the markup is the first statement of its block, so no token
        // precedes it and no ASI hazard is constructible.
        let block_initial = concat!(
            "export function BlockInitial(props: { n: number }) @{\n",
            "\t@if (props.n) {\n",
            "\t\t<span>only statement in this block</span>\n",
            "\t}\n",
            "}\n",
        );
        let formatted =
            format_text_with_options(Path::new("BlockInitial.tsrx"), block_initial, Some(&options))
                .unwrap();
        assert_eq!(formatted.code, block_initial);
        assert!(!formatted.changed);

        // Every control body, after a sibling statement the house style leaves unterminated.
        let after_sibling = concat!(
            "export function Branch(props: { n: number }) @{\n",
            "\tconst d = get()\n",
            "\t@if (props.n) {\n",
            "\t\t<span>{d}</span>\n",
            "\t} @else {\n",
            "\t\t<span>fallback</span>\n",
            "\t}\n",
            "}\n",
            "\n",
            "export function Loop(props: { items: string[] }) @{\n",
            "\tconst label = get()\n",
            "\t@for (const x of props.items) {\n",
            "\t\t<i>\n",
            "\t\t\t{label}\n",
            "\t\t\t{x}\n",
            "\t\t</i>\n",
            "\t}\n",
            "}\n",
            "\n",
            "export function Pick(props: { n: number }) @{\n",
            "\tconst label = get()\n",
            "\t@switch (props.n) {\n",
            "\t\t@case 1: {\n",
            "\t\t\t<b>{label}</b>\n",
            "\t\t}\n",
            "\t}\n",
            "}\n",
            "\n",
            "function get() {\n",
            "\treturn 'x'\n",
            "}\n",
        );
        let formatted =
            format_text_with_options(Path::new("Controls.tsrx"), after_sibling, Some(&options))
                .unwrap();
        assert_eq!(formatted.code, after_sibling);

        // The same source authored with the guards the old output printed converges on the
        // guard-free form, so a corpus formatted before this fix reformats clean.
        let guarded = after_sibling
            .replace("\t\t<span", "\t\t;<span")
            .replace("\t\t<i>", "\t\t;<i>")
            .replace("\t\t\t<b>", "\t\t\t;<b>");
        assert_eq!(guarded.matches(";<").count(), 4, "{guarded}");
        let formatted =
            format_text_with_options(Path::new("Controls.tsrx"), &guarded, Some(&options)).unwrap();
        assert_eq!(formatted.code, after_sibling);
        assert!(formatted.changed);
    }

    #[test]
    fn semi_false_converges_over_consecutive_markup_statements() {
        // Two markup statements in a row, with nothing between them once the guards are gone.
        // Legal TSX reads adjacent elements there, so the projection has to write the `;` the
        // formatter output no longer carries, or the second pass would not even parse.
        let options = root_options(&json!({ "semi": false, "printWidth": 48, "tabWidth": 4 }));
        let source = concat!(
            "export function View({label}:{label:string}) @{ const message=\"hello\"; ",
            "<button title=\"world\">{label}{message}</button>; ",
            "<style>.button{color:red}</style>; }\n",
        );
        let first =
            format_text_with_options(Path::new("View.tsrx"), source, Some(&options)).unwrap();
        let expected = concat!(
            "export function View({\n",
            "    label,\n",
            "}: {\n",
            "    label: string\n",
            "}) @{\n",
            "    const message = \"hello\"\n",
            "    <button title=\"world\">\n",
            "        {label}\n",
            "        {message}\n",
            "    </button>\n",
            "    <style>.button{color:red}</style>\n",
            "}\n",
        );
        assert_eq!(first.code, expected);
        let second =
            format_text_with_options(Path::new("View.tsrx"), &first.code, Some(&options)).unwrap();
        assert_eq!(second.code, expected);
        assert!(!second.changed);

        // Same-line neighbours converge to the same shape.
        let inline = "export function Pair() @{ <a /> <b /> }\n";
        let first =
            format_text_with_options(Path::new("Pair.tsrx"), inline, Some(&options)).unwrap();
        assert_eq!(first.code, "export function Pair() @{\n    <a />\n    <b />\n}\n");
        let second =
            format_text_with_options(Path::new("Pair.tsrx"), &first.code, Some(&options)).unwrap();
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn semi_false_lifts_guards_inside_nested_markup_statements() {
        // A markup statement inside a callback that is itself a child of a markup statement, and
        // the same inside a render attribute. The enclosing element is recorded before its
        // children are scanned, so the guard list stays in source order and every guard goes.
        let options = root_options(&json!({ "semi": false }));
        let nested = concat!(
            "export function Outer() @{\n",
            "  <div>\n",
            "    {() => {\n",
            "      <span />\n",
            "    }}\n",
            "  </div>\n",
            "  <List\n",
            "    render={() => {\n",
            "      <i />\n",
            "    }}\n",
            "  />\n",
            "}\n",
        );
        let first =
            format_text_with_options(Path::new("Outer.tsrx"), nested, Some(&options)).unwrap();
        assert!(!first.code.contains(";<"), "{}", first.code);
        assert!(first.code.contains("      <span />\n"), "{}", first.code);
        assert!(first.code.contains("      <i />\n"), "{}", first.code);
        let second =
            format_text_with_options(Path::new("Outer.tsrx"), &first.code, Some(&options)).unwrap();
        assert_eq!(second.code, first.code);

        // The same shape under `semi: true` keeps its trailing semicolons and gains no guard.
        let options = root_options(&json!({ "semi": true }));
        let first =
            format_text_with_options(Path::new("Outer.tsrx"), nested, Some(&options)).unwrap();
        assert!(first.code.contains("      <span />;\n"), "{}", first.code);
        assert!(first.code.contains("      <i />;\n"), "{}", first.code);
        assert!(!first.code.contains(";<"), "{}", first.code);
    }

    #[test]
    fn semi_false_lifts_guards_under_every_line_ending() {
        // The scanner treats a bare CR as a line terminator, so the guard pass has to as well:
        // `endOfLine: "cr"` output is one line per statement exactly like LF output.
        let source = "export function Pair() @{\n  <a />\n  <b />\n}\n";
        for (end_of_line, terminator) in [("lf", "\n"), ("crlf", "\r\n"), ("cr", "\r")] {
            let options = root_options(&json!({ "semi": false, "endOfLine": end_of_line }));
            let first =
                format_text_with_options(Path::new("Pair.tsrx"), source, Some(&options)).unwrap();
            let t = terminator;
            let expected = format!("export function Pair() @{{{t}  <a />{t}  <b />{t}}}{t}");
            assert_eq!(first.code, expected, "{end_of_line}");
            let second =
                format_text_with_options(Path::new("Pair.tsrx"), &first.code, Some(&options))
                    .unwrap();
            assert_eq!(second.code, expected, "{end_of_line}");
        }
    }

    #[test]
    fn semi_false_keeps_every_guard_that_is_not_a_line_leading_markup_statement() {
        let options = root_options(&json!({ "semi": false, "useTabs": true }));
        // `[` and `(` are hazards in TSRX exactly as in JavaScript, and a markup statement that
        // follows them still needs nothing.
        let hazards = concat!(
            "export function Hazards() @{\n",
            "\tconst a = get()\n",
            "\t;[a].forEach(use)\n",
            "\t;(a as number).toFixed()\n",
            "\t<p>{a}</p>\n",
            "}\n",
        );
        let formatted =
            format_text_with_options(Path::new("Hazards.tsrx"), hazards, Some(&options)).unwrap();
        assert_eq!(formatted.code, hazards);

        // A `;` that is content rather than a guard: text before a child element, and a line of a
        // template literal. Neither opening is at statement position, so neither is touched.
        let content = concat!(
            "export function Content() @{\n",
            "\tconst raw = `\n",
            ";<b>raw</b>\n",
            "`\n",
            "\t<p>\n",
            "\t\t;<b>{raw}</b>\n",
            "\t</p>\n",
            "}\n",
        );
        let formatted =
            format_text_with_options(Path::new("Content.tsrx"), content, Some(&options)).unwrap();
        assert!(formatted.code.contains("`\n;<b>raw</b>\n`"), "{}", formatted.code);
        assert_eq!(formatted.code.matches(";<b>{raw}</b>").count(), 1, "{}", formatted.code);
        let again =
            format_text_with_options(Path::new("Content.tsrx"), &formatted.code, Some(&options))
                .unwrap();
        assert_eq!(again.code, formatted.code);

        // A markup statement that opens inside a plain function body rather than a `@{` container
        // is a statement in TSRX too, so it loses its guard the same way.
        let plain = concat!(
            "function plain() {\n",
            "\tconst a = get()\n",
            "\t<p>{a}</p>\n",
            "\treturn null\n",
            "}\n",
        );
        let formatted =
            format_text_with_options(Path::new("Plain.tsrx"), plain, Some(&options)).unwrap();
        assert_eq!(formatted.code, plain);

        // `semi: true` is what it was: a trailing semicolon per statement and no guard.
        let options = root_options(&json!({ "semi": true, "useTabs": true }));
        let formatted =
            format_text_with_options(Path::new("Hazards.tsrx"), hazards, Some(&options)).unwrap();
        assert!(formatted.code.contains("\t<p>{a}</p>;\n"), "{}", formatted.code);
        assert!(formatted.code.contains("\t[a].forEach(use);\n"), "{}", formatted.code);
        assert!(!formatted.code.contains(";<"), "{}", formatted.code);
    }

    #[test]
    fn a_root_config_composes_sort_imports_with_jsdoc_and_semi_and_still_refuses_tailwind() {
        // The configuration the issue reports as failing: three options at once, one of which was
        // refused outright before either of them was implemented.
        let options = root_options(&json!({ "semi": false, "sortImports": true, "jsdoc": true }));
        let source = concat!(
            "import { z } from \"zebra\";\n",
            "import { a } from \"apple\";\n",
            "/**    counts   things   */\n",
            "export function Card({ok}:{ok:boolean}) @{@if(ok){<p>{a}{z}</p>}}\n",
        );
        let first =
            format_text_with_options(Path::new("Card.tsrx"), source, Some(&options)).unwrap();
        assert!(
            first.code.starts_with(concat!(
                "import { a } from \"apple\"\n",
                "import { z } from \"zebra\"\n",
                "/** Counts things */\n",
            )),
            "{}",
            first.code
        );
        assert!(first.code.contains("@if (ok) {"), "{}", first.code);
        assert!(!first.code.contains("_t"), "{}", first.code);
        let second =
            format_text_with_options(Path::new("Card.tsrx"), &first.code, Some(&options)).unwrap();
        assert_eq!(second.code, first.code);

        // Canonical Oxfmt's original spelling of the option reaches the same engine.
        let aliased = root_options(&json!({ "semi": false, "experimentalSortImports": true }));
        let via_alias =
            format_text_with_options(Path::new("Card.tsrx"), source, Some(&aliased)).unwrap();
        assert!(via_alias.code.starts_with("import { a } from \"apple\"\n"), "{}", via_alias.code);

        // The one option still outside the pinned formatter boundary is refused exactly as before.
        let refused = root_error(&json!({ "sortTailwindcss": true }));
        assert!(refused.contains("`sortTailwindcss` is not available for TSRX"), "{refused}");
    }

    #[test]
    fn an_unusable_sort_imports_or_jsdoc_value_names_the_block_it_was_authored_in() {
        // The same bad value has to read differently depending on where it was written, the way
        // every other refusal in this crate already does.
        let sort_imports = json!({ "sortImports": { "order": "up" } });
        let at_root = root_error(&sort_imports);
        let in_override = scoped_error(&sort_imports, ConfigScope::Override { index: 3 });
        assert!(at_root.contains("invalid Oxfmt sortImports"), "{at_root}");
        assert!(at_root.contains("expected `asc` or `desc`"), "{at_root}");
        assert!(at_root.ends_with(" in root Oxfmt config"), "{at_root}");
        assert!(in_override.ends_with(" in Oxfmt override 3"), "{in_override}");
        assert_ne!(at_root, in_override);

        // A misspelled `jsdoc` sub-option travels the same path.
        let jsdoc = json!({ "jsdoc": { "commentlinestrategy": "multiline" } });
        let jsdoc_at_root = root_error(&jsdoc);
        let jsdoc_in_override = scoped_error(&jsdoc, ConfigScope::Override { index: 0 });
        assert!(jsdoc_at_root.contains("unknown field `commentlinestrategy`"), "{jsdoc_at_root}");
        assert!(jsdoc_at_root.ends_with(" in root Oxfmt config"), "{jsdoc_at_root}");
        assert!(jsdoc_in_override.ends_with(" in Oxfmt override 0"), "{jsdoc_in_override}");
    }

    #[test]
    fn jsdoc_reflows_a_doc_comment_over_tsrx_control_flow_and_converges() {
        let source = concat!(
            "/**\n",
            "*    counts   things\n",
            "*   @param {number}   start    the first value\n",
            "* @returns {number} the next value\n",
            "*/\n",
            "export function View({start,ready}:{start:number;ready:boolean}) @{",
            "@if(ready){<p>{start}</p>}@else{<span>no</span>}}\n",
        );
        let options = jsdoc_options(&json!(true));
        let first =
            format_text_with_options(Path::new("Doc.tsrx"), source, Some(&options)).unwrap();
        assert_eq!(first.metadata.mode, FormatMode::Projected);
        assert_eq!(first.metadata.parse_count, first.metadata.pass_count);
        assert!(
            first.code.contains(concat!(
                "/**\n",
                " * Counts things\n",
                " *\n",
                " * @param {number} start The first value\n",
                " * @returns {number} The next value\n",
                " */\n",
            )),
            "{}",
            first.code
        );
        assert!(first.code.contains("@if (ready) {"), "{}", first.code);
        assert!(first.code.contains("} @else {"), "{}", first.code);
        assert!(!first.code.contains("_t"), "{}", first.code);

        let second =
            format_text_with_options(Path::new("Doc.tsrx"), &first.code, Some(&options)).unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);

        // Without the option the same comment is left exactly as it was authored.
        let untouched = format_text(Path::new("Doc.tsrx"), source).unwrap();
        assert!(untouched.code.contains("counts   things"), "{}", untouched.code);
    }

    #[test]
    fn the_jsdoc_object_form_selects_sub_options_and_reports_unusable_ones() {
        let source = "/**    counts   things   */\nexport function View() @{<p>hi</p>}\n";
        let dotted = format_text_with_options(
            Path::new("Doc.tsrx"),
            source,
            Some(&jsdoc_options(&json!({ "descriptionWithDot": true }))),
        )
        .unwrap();
        assert!(dotted.code.starts_with("/** Counts things. */"), "{}", dotted.code);

        let multiline = format_text_with_options(
            Path::new("Doc.tsrx"),
            source,
            Some(&jsdoc_options(&json!({ "commentLineStrategy": "multiline" }))),
        )
        .unwrap();
        assert!(multiline.code.starts_with("/**\n * Counts things\n */"), "{}", multiline.code);

        let disabled = format_text_with_options(
            Path::new("Doc.tsrx"),
            source,
            Some(&jsdoc_options(&json!(false))),
        )
        .unwrap();
        assert!(disabled.code.starts_with("/**    counts   things   */"), "{}", disabled.code);

        // An unusable enum string is reported in canonical Oxfmt's own wording.
        let error = format_text_with_options(
            Path::new("Doc.tsrx"),
            source,
            Some(&jsdoc_options(&json!({ "lineWrappingStyle": "wrap" }))),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("jsdoc lineWrappingStyle `wrap`"), "{error}");
        assert!(error.contains("greedy"), "{error}");
        assert!(error.contains("balance"), "{error}");

        // A misspelled sub-option is refused rather than silently ignored.
        let mut engine = EngineFormatOptions::default();
        let rejected =
            engine.set_jsdoc(&json!({ "capitalizeDescription": true })).unwrap_err().to_string();
        assert!(rejected.contains("capitalizeDescription"), "{rejected}");
        let rejected = engine.set_jsdoc(&json!("always")).unwrap_err().to_string();
        assert!(rejected.contains("jsdoc"), "{rejected}");
    }

    #[test]
    fn jsdoc_leaves_projection_markers_and_raw_style_payloads_alone() {
        let payload = "/**   raw   doc  */ .card{color:red}";
        let source = format!(
            "export function View({{ok}}:{{ok:boolean}}) @{{<main><style>{payload}</style>\
             @if(ok){{<p>hi</p>}}</main>}}\n"
        );
        let options = jsdoc_options(&json!(true));
        let first =
            format_text_with_options(Path::new("Style.tsrx"), &source, Some(&options)).unwrap();
        assert_eq!(first.metadata.style_count, 1);
        assert_eq!(first.metadata.embedded_parse_count, 0);
        // The style payload is a checked opaque region, so a JSDoc-shaped comment inside it is
        // still not code and stays byte-identical.
        assert!(first.code.contains(payload), "{}", first.code);
        assert!(!first.code.contains("_t"), "{}", first.code);

        let second =
            format_text_with_options(Path::new("Style.tsrx"), &first.code, Some(&options)).unwrap();
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn jsdoc_reflows_a_comment_hoisted_out_of_a_dynamic_closing_tag() {
        let source = concat!(
            "export function View({Tag,ok}:{Tag:string;ok:boolean}) @{",
            "<main>@if(ok){<{Tag}>hi</{Tag /**   inner   doc  */}>}</main>}\n",
        );
        let first = format_text_with_options(
            Path::new("Dyn.tsrx"),
            source,
            Some(&jsdoc_options(&json!(true))),
        )
        .unwrap();
        // The comment written inside the closing tag's braces is hoisted in front of the tag as
        // a comment-only expression child, where `jsdoc` reflows it like any other doc comment.
        assert_eq!(first.code.matches("{/** Inner doc */}").count(), 1, "{}", first.code);
        assert_eq!(first.metadata.pass_count, 1);
        assert!(first.code.contains("<{Tag}>"), "{}", first.code);
        assert!(first.code.contains("</{Tag}>"), "{}", first.code);
        assert!(!first.code.contains("_t"), "{}", first.code);
        let second = format_text_with_options(
            Path::new("Dyn.tsrx"),
            &first.code,
            Some(&jsdoc_options(&json!(true))),
        )
        .unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);
    }

    /// Formatting runs the parser scan, so a decorator whose name only begins with a control
    /// keyword has to survive it. The escaped spellings are the ones that regressed: `\` ends no
    /// identifier, so a raw-byte keyword boundary read `@for` out of `@forπ` and rejected the
    /// file for a missing `(`. A `.tsrx` file has to format exactly as the same bytes do as `.tsx`.
    #[test]
    fn decorators_named_after_control_keywords_format_like_ordinary_tsx() {
        for source in [
            "@if\u{03c0}\nclass Decorated{method( ){return 1}}\n",
            "@for\\u03c0\nclass Decorated{method( ){return 1}}\n",
            "@try\\u{1D49C}\nclass Decorated{method( ){return 1}}\n",
        ] {
            let through_tsrx = format_text(Path::new("Decorated.tsrx"), source)
                .unwrap_or_else(|error| panic!("{source:?}: {error}"));
            let canonical = format_text(Path::new("Decorated.tsx"), source)
                .unwrap_or_else(|error| panic!("{source:?}: {error}"));
            assert_eq!(through_tsrx.code, canonical.code, "{source:?}");
        }
    }

    #[test]
    fn embedded_css_boundary_is_keep_raw_without_hidden_work() {
        let payload = "/* spacing is authored */ .card{color:oklch(62% .2 25);  margin:0  1rem}";
        let source =
            format!("export function View() @{{<main><style>{payload}</style><p>Hi</p></main>}}\n");
        let output = format_text(Path::new("View.tsrx"), &source).unwrap();

        assert_eq!(EMBEDDED_CSS_MODE, "KEEP_RAW");
        assert_eq!(EMBEDDED_CSS_PARSE_COUNT, 0);
        assert_eq!(EMBEDDED_CSS_FORMAT_NS, 0);
        const { assert!(!EMBEDDED_CSS_USES_SUBPROCESS) };
        assert!(output.code.contains(payload));
        assert_eq!(output.metadata.style_count, 1);
        assert_eq!(output.metadata.embedded_parse_count, EMBEDDED_CSS_PARSE_COUNT);
        assert_eq!(output.metadata.timings.embedded_format_ns, EMBEDDED_CSS_FORMAT_NS);
    }

    #[test]
    fn formats_tsrx_with_one_parse_and_converges() {
        let source = "export function View({ready}:{ready:boolean}) @{ @if(ready){<p>Crème 🚀</p>;}@else{<span>no</span>;} }\n";
        let first = format_text(Path::new("View.tsrx"), source).unwrap();
        assert_eq!(first.metadata.mode, FormatMode::Projected);
        assert_eq!(first.metadata.parse_count, first.metadata.pass_count);
        assert_eq!(first.metadata.embedded_parse_count, 0);
        assert_eq!(first.metadata.marker_count, 3);
        assert!(first.metadata.projection_bytes > source.len());
        assert!(first.code.contains("function View({ ready }: { ready: boolean }) @{"));
        assert!(first.code.contains("@if (ready) {"));
        assert!(first.code.contains("} @else {"));

        let second = format_text(Path::new("View.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);
    }

    #[test]
    fn formats_parser_only_code_blocks_and_shorthand() {
        let source = concat!(
            "export function View(props:Props) @{\n",
            "const title=@{const prefix='Hi';`${prefix} ${props.name}`};\n",
            "const {value=1,...rest}=props;\n",
            "const [first,...tail]=props.items;\n",
            "<main {title}><script>if (ready) console.log(\"raw\");</script>",
            "@{const label=rest.label;<p>{label}{value}{first}{tail.length}</p>}</main>\n",
            "}\n",
        );
        let first = format_text(Path::new("View.tsrx"), source).unwrap();
        assert!(first.code.contains("const title = @{"), "{}", first.code);
        assert!(first.code.contains("const { value = 1, ...rest } = props;"), "{}", first.code);
        assert!(first.code.contains("const [first, ...tail] = props.items;"), "{}", first.code);
        assert!(first.code.contains("<main {title}>"), "{}", first.code);
        assert!(first.code.contains("if (ready) console.log(\"raw\");"), "{}", first.code);
        assert!(first.code.contains("@{"), "{}", first.code);
        assert!(!first.code.contains("_t"), "{}", first.code);

        let second = format_text(Path::new("View.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);
    }

    #[test]
    fn ordinary_tsx_has_zero_tsrx_work() {
        let source = "export const view=<main>hello</main>\n";
        let output = format_text(Path::new("View.tsx"), source).unwrap();
        assert_eq!(output.metadata.mode, FormatMode::Direct);
        assert_eq!(output.metadata.parse_count, output.metadata.pass_count);
        assert_eq!(output.metadata.embedded_parse_count, 0);
        assert_eq!(output.metadata.timings.scan_ns, 0);
        assert_eq!(output.metadata.timings.projection_ns, 0);
        assert_eq!(output.metadata.timings.lift_ns, 0);
        assert_eq!(output.metadata.projection_bytes, 0);
        assert_eq!(output.metadata.marker_count, 0);
    }

    #[test]
    fn direct_control_lift_preserves_utf8_bytes_and_converges() {
        let source = "export function View({ok}:{ok:boolean}) @{<main>@if(ok){<p>Crème 🚀 ❚</p>}@else{<i>否</i>}</main>}\n";
        let first = format_text(Path::new("View.tsrx"), source).unwrap();
        assert!(first.code.contains("Crème 🚀 ❚"));
        assert!(first.code.contains("否"));
        let second = format_text(Path::new("View.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
    }

    /// tsrx-org/oxc#93: with `objectWrap: "preserve"`, the first pass over this source breaks
    /// the object argument and expands the outer optional chain, and a second pass over that
    /// output collapses the chain again. The settle pass returns the collapsed form at once, on
    /// both the projected `.tsrx` route and the direct `.ts` route.
    #[test]
    fn settles_a_member_chain_whose_object_argument_breaks_on_the_first_pass() {
        let source = concat!(
            "const params = new URLSearchParams(location.search);\n",
            "document.querySelector(\"#load\")?.addEventListener(\"click\", () => service.load(\n",
            "  { ...(params.has(\"page\") ? { startingPage: params.get(\"page\") } : {}), ",
            "...(params.get(\"extra\") === \"1\" ? { showMetadata: true, reserveActionSpace: true } : {}) },\n",
            "  params.get(\"mode\") ?? \"fresh\",\n",
            ").catch((error) => console.error(error)));\n",
        );
        let options = root_options(&json!({ "printWidth": 100 }));
        for name in ["repro.tsrx", "repro.ts"] {
            let first = format_text_with_options(Path::new(name), source, Some(&options)).unwrap();
            assert!(first.changed);
            // The first pass expanded the object argument, so its output was checked and
            // formatted again; the second pass expanded nothing new, so it was only checked.
            assert_eq!(first.metadata.pass_count, 2, "{name}");
            assert_eq!(first.metadata.parse_count, 2, "{name}");
            assert_eq!(first.metadata.check_parse_count, 2, "{name}");
            assert!(
                first.code.starts_with(concat!(
                    "const params = new URLSearchParams(location.search);\n",
                    "document.querySelector(\"#load\")?.addEventListener(\"click\", () =>\n",
                    "  service\n",
                    "    .load(\n",
                )),
                "{name}: {}",
                first.code
            );

            let second =
                format_text_with_options(Path::new(name), &first.code, Some(&options)).unwrap();
            assert_eq!(second.code, first.code, "{name}");
            assert!(!second.changed, "{name}");
            assert_eq!(second.metadata.pass_count, 1, "{name}");
            assert_eq!(second.metadata.parse_count, 1, "{name}");
            assert_eq!(second.metadata.check_parse_count, 0, "{name}");
        }
    }

    /// A change that expands no object literal is checked with one parse of the output and
    /// takes exactly one formatting pass; an unchanged file is not even checked.
    #[test]
    fn a_change_that_expands_no_object_takes_one_pass() {
        let source = "export function View( ) @{ <p>hi</p>; }\n";
        let first = format_text(Path::new("View.tsrx"), source).unwrap();
        assert!(first.changed);
        assert_eq!(first.metadata.pass_count, 1);
        assert_eq!(first.metadata.parse_count, 1);
        assert_eq!(first.metadata.check_parse_count, 1);

        let second = format_text(Path::new("View.tsrx"), &first.code).unwrap();
        assert!(!second.changed);
        assert_eq!(second.metadata.pass_count, 1);
        assert_eq!(second.metadata.parse_count, 1);
        assert_eq!(second.metadata.check_parse_count, 0);
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn switch_and_source_order_try_format_with_one_parse_and_converge() {
        let source = concat!(
            "export function View({value}:{value:number}) @{<main>",
            "@switch(value){@case 0:{@try{<b/>}@pending{<i/>}",
            "@catch(error:Error,reset:()=>void){<button onClick={reset}>{error.message}</button>}}",
            "@default:{<em/>}}</main>}\n"
        );
        let first = format_text(Path::new("View.tsrx"), source).unwrap();
        assert_eq!(first.metadata.parse_count, first.metadata.pass_count);
        assert_eq!(first.metadata.embedded_parse_count, 0);
        assert_eq!(first.metadata.style_count, 0);
        assert!(first.code.contains("@switch (value)"));
        assert!(first.code.contains("} @pending {"));
        assert!(first.code.contains("} @catch (error: Error, reset: () => void) {"));
        let second = format_text(Path::new("View.tsrx"), &first.code).unwrap();
        assert_eq!(second.metadata.parse_count, second.metadata.pass_count);
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn expression_control_preserves_template_raw_indentation() {
        let source = "export function View({ok}:{ok:boolean}) @{const value=@if(ok){`first\n  raw 🚀`}@else{`second\n    否`};<p>{value}</p>;}\n";
        let first = format_text(Path::new("View.tsrx"), source).unwrap();
        assert!(first.code.contains("`first\n  raw 🚀`"));
        assert!(first.code.contains("`second\n    否`"));
        let second = format_text(Path::new("View.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn dynamic_tags_and_raw_css_preservation_format_natively_and_converge() {
        let source = "export function View({tag}:{tag:string}) @{<main><{tag}>Hi</{tag}><style>.card{color:red}</style></main>}\n";
        let first = format_text(Path::new("List.tsrx"), source).unwrap();
        assert_eq!(first.metadata.parse_count, first.metadata.pass_count);
        assert_eq!(first.metadata.embedded_parse_count, 0);
        assert_eq!(first.metadata.style_count, 1);
        assert!(first.code.contains("<{tag}>"));
        assert!(first.code.contains("</{tag}>"));
        assert!(first.code.contains(".card{color:red}"));
        let second = format_text(Path::new("List.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);
    }

    #[test]
    fn preserves_dynamic_closing_comments_and_converges() {
        let source = concat!(
            "export function View({Tag}:{Tag:string}) @{",
            "<main>",
            "@if (true) {<>",
            "<{Tag}>block</{Tag /* closing block */}>",
            "<{Tag}>line</{Tag // closing line\n}>",
            "</>}",
            "</main>",
            "}\n",
        );
        let first = format_text(Path::new("Comments.tsrx"), source).unwrap();
        // Each hoisted comment is an expression child, not JSX text that would render.
        assert_eq!(first.code.matches("{/* closing block */}").count(), 1, "{}", first.code);
        assert_eq!(first.code.matches("// closing line\n").count(), 1, "{}", first.code);
        assert!(!first.code.contains("line// closing line"), "{}", first.code);
        assert!(first.code.contains("</{Tag}>"));
        let second = format_text(Path::new("Comments.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn dynamic_regex_braces_use_checked_end_sentinels_and_converge() {
        let source = concat!(
            "export function View({ok,Tag}:{ok:boolean;Tag:string}) @{",
            "<{ok ? /\\{/ : Tag} />",
            "}\n",
        );
        let first = format_text(Path::new("Regex.tsrx"), source).unwrap();
        assert!(first.code.contains("<{ok ? /\\{/ : Tag} />;"));
        assert!(first.code.contains("\n}\n"), "{}", first.code);
        let second = format_text(Path::new("Regex.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn self_closing_style_elements_format_beside_raw_style_payloads() {
        // A self-closing `<style />` has no payload and no projection marker. Before tsrx-org/oxc#180
        // the lift still waited for one, so the file was refused with "Oxfmt changed TSRX scaffold 0".
        let source = concat!(
            "export const bundle = <style apply={[a, b]} />;\n",
            "export function View() @{<><style apply={theme} /><style>.x{color:red}</style>",
            "<div><style children={STYLES} /></div></>}\n",
            "export function Plain() { return <div><style dangerouslySetInnerHTML={{ __html: css }} /></div>; }\n"
        );
        let first = format_text(Path::new("SelfClosing.tsrx"), source).unwrap();
        assert!(first.code.contains("<style apply={[a, b]} />"), "{}", first.code);
        assert!(first.code.contains("<style apply={theme} />"), "{}", first.code);
        assert!(first.code.contains("<style>.x{color:red}</style>"), "{}", first.code);
        assert!(first.code.contains("<style children={STYLES} />"), "{}", first.code);
        assert!(
            first.code.contains("<style dangerouslySetInnerHTML={{ __html: css }} />"),
            "{}",
            first.code
        );
        let second = format_text(Path::new("SelfClosing.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn imports_inside_a_module_block_format_as_the_tsrx_parser_accepts_them() {
        // TSRX `module server { … }` blocks import their own dependencies. Before tsrx-org/oxc#181
        // OXC's TS1147 for a namespace import refused the whole file.
        let source = concat!(
            "module server {\n",
            "import { commitOrder } from './server-domain.ts';\n",
            "import   type { Order } from './domain.ts';\n",
            "export async function placeOrder(request: Order) { return commitOrder(request) }\n",
            "}\n\n",
            "import { placeOrder } from 'server';\n",
            "export function App() @{ <button onClick={() => placeOrder({})}>Order</button> }\n"
        );
        let first = format_text(Path::new("Server.tsrx"), source).unwrap();
        assert!(
            first.code.contains("  import { commitOrder } from \"./server-domain.ts\";\n"),
            "{}",
            first.code
        );
        assert!(
            first.code.contains("  import type { Order } from \"./domain.ts\";\n"),
            "{}",
            first.code
        );
        assert!(first.code.contains("import { placeOrder } from \"server\";"), "{}", first.code);
        assert_eq!(first.metadata.pass_count, 1, "{}", first.code);
        let second = format_text(Path::new("Server.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);
    }

    #[test]
    fn raw_elements_that_break_keep_their_payload_on_every_pass() {
        let source = concat!(
            "export function View() @{\n",
            "  <div>\n",
            "    <script type=\"text/plain\" data-kind=\"static\">const a = 1;</script>\n",
            "    <style data-a=\"1\" data-b=\"2\">.a{color:red}</style>\n",
            "  </div>\n",
            "}\n",
        );
        let first = format_text(Path::new("Raw.tsrx"), source).unwrap();
        assert!(first.code.contains(">const a = 1;</script>"), "{}", first.code);
        assert!(first.code.contains(">.a{color:red}</style>"), "{}", first.code);
        let second = format_text(Path::new("Raw.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);
    }

    #[test]
    fn block_comment_continuation_lines_keep_their_indent_inside_a_for_body() {
        let source = concat!(
            "export function View({ items }: { items: { id: number }[] }) @{\n",
            "  <ul>\n",
            "    @for (const item of items; key item.id) {\n",
            "      {\n",
            "        /* first line\n",
            "    second line */\n",
            "      }\n",
            "      <li />\n",
            "    }\n",
            "  </ul>\n",
            "}\n",
        );
        let first = format_text(Path::new("Comment.tsrx"), source).unwrap();
        assert!(first.code.contains("\n    second line */"), "{}", first.code);
        let second = format_text(Path::new("Comment.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);
    }

    #[test]
    fn module_block_imports_stay_a_parse_error_outside_tsrx() {
        let source = "module server {\n  import { x } from './x.ts';\n}\n";
        let error = format_text(Path::new("Server.tsx"), source).unwrap_err().to_string();
        assert!(error.contains("Import declarations in a namespace"), "{error}");
    }

    #[test]
    fn repeated_dynamic_style_markers_converge_past_single_digit_ordinals() {
        let mut source = String::from("export function View({Tag}:{Tag:string}) @{<main>");
        for _ in 0..32 {
            source
                .push_str("<{Tag}><{Tag} /><style>/* raw {label} */ .x{color:red}</style></{Tag}>");
        }
        source.push_str("</main>}\n");
        let first = format_text(Path::new("Repeated.tsrx"), &source).unwrap();
        assert_eq!(first.metadata.style_count, 32);
        assert_eq!(first.metadata.embedded_parse_count, 0);
        assert_eq!(first.code.matches("<{Tag}>").count(), 32);
        assert_eq!(first.code.matches("<{Tag} />").count(), 32);
        assert_eq!(first.code.matches("/* raw {label} */").count(), 32);
        let second = format_text(Path::new("Repeated.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn wide_keyed_header_survives_the_formatter_breaking_its_scaffold_call() {
        // A `key` expression wide enough that the projected header call cannot fit the
        // print width. The formatter then breaks that call across lines and writes a
        // trailing comma after its last argument, which the checked lift has to read
        // back. Before this was handled the whole file was refused with
        // "Oxfmt changed TSRX scaffold 0" and left byte-identical.
        let source = concat!(
            "export function View({rows}:{rows:Row[]}) @{<ul>",
            "@for(const row of rows;key row.aVeryLongPropertyNameSegment",
            "aVeryLongPropertyNameSegmentaVeryLongPropertyNameSegment)",
            "{<li>{row.label}</li>}</ul>}\n"
        );
        let first = format_text(Path::new("Wide.tsrx"), source).unwrap();
        assert!(
            first.code.contains(
                "key row.aVeryLongPropertyNameSegmentaVeryLongPropertyNameSegment\
                 aVeryLongPropertyNameSegment"
            ),
            "{}",
            first.code
        );
        assert!(!first.code.contains("_t"), "{}", first.code);
        let second = format_text(Path::new("Wide.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);
    }

    #[test]
    fn wide_indexed_header_survives_the_formatter_breaking_its_scaffold_call() {
        let source = concat!(
            "export function View({rows}:{rows:Row[]}) @{<ul>",
            "@for(const row of rows;index positionOfThisRowWithinTheCollection",
            "ThatIsBeingIteratedOverHere)",
            "{<li>{row.label}</li>}</ul>}\n"
        );
        let first = format_text(Path::new("Indexed.tsrx"), source).unwrap();
        assert!(
            first
                .code
                .contains("index positionOfThisRowWithinTheCollectionThatIsBeingIteratedOverHere"),
            "{}",
            first.code
        );
        let second = format_text(Path::new("Indexed.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn keyed_header_inside_a_try_arm_formats_at_a_wider_tab_width() {
        // The shape three real files hit: a keyed `@for` two element levels inside a
        // `@try` arm. At the default two-space indent the projected header still fits
        // the print width; at four the same header runs long, the formatter breaks its
        // scaffold call, and the lift has to read the break back. Indent width alone
        // decided whether the file could be formatted at all.
        let source = concat!(
            "export default function Page({rows}:{rows:Row[]}) @{\n",
            "\t<div data-page>\n",
            "\t\t@try {\n",
            "\t\t\t<ContextFrame>\n",
            "\t\t\t\t<ul>\n",
            "\t\t\t\t\t@for (const row of rows; key row.id) {\n",
            "\t\t\t\t\t\t<li data-row>{row.label}</li>\n",
            "\t\t\t\t\t}\n",
            "\t\t\t\t</ul>\n",
            "\t\t\t</ContextFrame>\n",
            "\t\t} @pending {\n",
            "\t\t\t<p>loading</p>\n",
            "\t\t} @catch {\n",
            "\t\t\t<p>failed</p>\n",
            "\t\t}\n",
            "\t</div>\n",
            "}\n",
        );
        let options = FileFormatOptions {
            engine: EngineFormatOptions {
                use_tabs: Some(true),
                tab_width: Some(4),
                ..EngineFormatOptions::default()
            },
            insert_final_newline: None,
        };
        let first =
            format_text_with_options(Path::new("Page.tsrx"), source, Some(&options)).unwrap();
        assert_eq!(first.metadata.mode, FormatMode::Projected);
        assert!(first.code.contains("@for (const row of rows; key row.id) {"), "{}", first.code);
        assert!(first.code.contains("} @pending {"), "{}", first.code);
        assert!(first.code.contains("} @catch {"), "{}", first.code);
        assert!(first.code.contains("<ContextFrame>"), "{}", first.code);
        assert!(!first.code.contains("_t"), "{}", first.code);

        let second =
            format_text_with_options(Path::new("Page.tsrx"), &first.code, Some(&options)).unwrap();
        assert_eq!(second.code, first.code);
        assert!(!second.changed);
    }

    #[test]
    fn multiline_attribute_strings_keep_their_text_inside_control_flow() {
        let source = concat!(
            "export function View({ ok }: { ok: boolean }) @{\n",
            "  <main>\n",
            "    @if (ok) {\n",
            "      <b\n",
            "        title=\"one\n",
            "          two\"\n",
            "      />\n",
            "    }\n",
            "    @try {\n",
            "      <b title='three\n",
            "          four' />\n",
            "    } @pending {\n",
            "      <i />\n",
            "    }\n",
            "  </main>\n",
            "}\n",
        );
        let first = format_text(Path::new("Attr.tsrx"), source).unwrap();
        assert!(first.code.contains("\"one\n          two\""), "{}", first.code);
        assert!(first.code.contains("\"three\n          four\""), "{}", first.code);
        let second = format_text(Path::new("Attr.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn multiline_attribute_strings_keep_their_text_under_every_end_of_line() {
        // Bugbot on tsrx-org/oxc#210: under `endOfLine: "cr"` a multi-line attribute string holds
        // only `\r`, and its continuation lines must keep their indent as under LF.
        let source = concat!(
            "export function View({ ok }: { ok: boolean }) @{\n",
            "  <main>\n",
            "    @if (ok) {\n",
            "      <b\n",
            "        title=\"one\n",
            "          two\"\n",
            "      />\n",
            "    }\n",
            "  </main>\n",
            "}\n",
        );
        let lf = format_text(Path::new("Attr.tsrx"), source).unwrap().code;
        for (end_of_line, newline) in [("crlf", "\r\n"), ("cr", "\r")] {
            let options = root_options(&json!({ "endOfLine": end_of_line }));
            let first =
                format_text_with_options(Path::new("Attr.tsrx"), source, Some(&options)).unwrap();
            assert_eq!(first.code, lf.replace('\n', newline), "{end_of_line}");
            let second =
                format_text_with_options(Path::new("Attr.tsrx"), &first.code, Some(&options))
                    .unwrap();
            assert_eq!(second.code, first.code, "{end_of_line}");
        }
    }

    #[test]
    fn multiline_attribute_strings_on_generic_elements_keep_their_text_inside_control_flow() {
        // The `>` closing the type arguments, and the `=>` inside them, do not end the tag.
        let source = concat!(
            "export function View({ ok }: { ok: boolean }) @{\n",
            "  <main>\n",
            "    @if (ok) {\n",
            "      <List<string>\n",
            "        title=\"one\n",
            "          two\"\n",
            "      />\n",
            "      <Run<() => void>\n",
            "        label=\"three\n",
            "          four\"\n",
            "      />\n",
            "    }\n",
            "  </main>\n",
            "}\n",
        );
        let first = format_text(Path::new("Generic.tsrx"), source).unwrap();
        assert!(first.code.contains("\"one\n          two\""), "{}", first.code);
        assert!(first.code.contains("\"three\n          four\""), "{}", first.code);
        let second = format_text(Path::new("Generic.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn a_less_than_then_name_equals_quote_in_jsx_text_still_dedents() {
        // Text cannot hold a raw `<`, so `a <b c="x` reaches the formatter as `{"<"}` or `&lt;`.
        // Neither opens a tag, so the wrapped `c="…` line is text and takes the dedent.
        for less_than in ["{\"<\"}", "&lt;"] {
            let source = format!(
                concat!(
                    "export function View({{ ok }}: {{ ok: boolean }}) @{{\n",
                    "  <main>\n",
                    "    @if (ok) {{\n",
                    "      <p>\n",
                    "        a {}b c=\"x some quoted value that is long enough to wrap the line here and more words follow\" then\n",
                    "        continue\n",
                    "      </p>\n",
                    "    }}\n",
                    "  </main>\n",
                    "}}\n",
                ),
                less_than
            );
            let first = format_text(Path::new("Text.tsrx"), &source).unwrap();
            let wrapped = first.code.lines().find(|line| line.contains("words follow")).unwrap();
            assert!(
                wrapped.starts_with("        ") && !wrapped.starts_with("         "),
                "{}",
                first.code
            );
            let second = format_text(Path::new("Text.tsrx"), &first.code).unwrap();
            assert_eq!(second.code, first.code);
        }
    }

    #[test]
    fn a_quote_after_an_equals_sign_in_jsx_text_still_dedents() {
        // JSX text reading `x = "…"` is not an attribute string: once Oxfmt wraps it, the next
        // line takes the control-flow dedent like any other text line.
        let source = concat!(
            "export function View({ ok }: { ok: boolean }) @{\n",
            "  <main>\n",
            "    @if (ok) {\n",
            "      <p>\n",
            "        Set the option to x = \"some quoted value that is long enough to wrap the line here and more words follow\" then\n",
            "        continue\n",
            "      </p>\n",
            "    }\n",
            "  </main>\n",
            "}\n",
        );
        let first = format_text(Path::new("Text.tsrx"), source).unwrap();
        let wrapped = first.code.lines().find(|line| line.contains("words follow")).unwrap();
        assert!(
            wrapped.starts_with("        ") && !wrapped.starts_with("         "),
            "{}",
            first.code
        );
        let second = format_text(Path::new("Text.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn a_glued_name_equals_quote_in_jsx_text_still_dedents() {
        // JSX text reading `x="…"` looks like an attribute but is text: once Oxfmt wraps it, the
        // next line takes the control-flow dedent like any other text line.
        let source = concat!(
            "export function View({ ok }: { ok: boolean }) @{\n",
            "  <main>\n",
            "    @if (ok) {\n",
            "      <p>\n",
            "        Set the option to x=\"some quoted value that is long enough to wrap the line here and more words follow\" then\n",
            "        continue\n",
            "      </p>\n",
            "    }\n",
            "  </main>\n",
            "}\n",
        );
        let first = format_text(Path::new("Text.tsrx"), source).unwrap();
        for needle in ["words follow", "continue"] {
            let line = first.code.lines().find(|line| line.contains(needle)).unwrap();
            assert!(
                line.starts_with("        ") && !line.starts_with("         "),
                "{}",
                first.code
            );
        }
        let second = format_text(Path::new("Text.tsrx"), &first.code).unwrap();
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn case_and_default_expression_containers_stay_containers() {
        // `@tsrx/core` reads a `{ … }` consequent of an `@case` or `@default` body as a
        // template expression container and rejects a `;` inside it (TSRX1007). The
        // formatter printed each one as a block statement, ending the expression with `;`.
        let source = concat!(
            "export function Asset(props: Props) @{\n",
            "  @switch (props.tag) {\n",
            "    @case 'style': {\n",
            "      {createElement('style', {\n",
            "        ...props.attrs,\n",
            "        dangerouslySetInnerHTML: { __html: props.children ?? '' },\n",
            "      })}\n",
            "    }\n",
            "    @case 'title': { {props.title} }\n",
            "    @default: {\n",
            "      <i />\n",
            "      {props.fallback}\n",
            "    }\n",
            "  }\n",
            "}\n",
        );
        for options in [root_options(&json!({})), root_options(&json!({ "semi": false }))] {
            let first =
                format_text_with_options(Path::new("Asset.tsrx"), source, Some(&options)).unwrap();
            assert_eq!(first.metadata.mode, FormatMode::Projected);
            assert!(first.code.contains("      {createElement(\"style\", {\n"), "{}", first.code);
            assert!(first.code.contains("\n      })}\n"), "{}", first.code);
            assert!(first.code.contains("\n      {props.title}\n"), "{}", first.code);
            assert!(first.code.contains("\n      {props.fallback}\n"), "{}", first.code);
            assert!(!first.code.contains("_t"), "{}", first.code);
            let second =
                format_text_with_options(Path::new("Asset.tsrx"), &first.code, Some(&options))
                    .unwrap();
            assert_eq!(second.code, first.code);
        }
    }

    #[test]
    fn a_comment_before_a_case_body_expression_container_keeps_it_a_container() {
        // The consequent check looked back only past whitespace, so a comment before the `{`
        // hid it and the container was printed as a block ending in `;` again.
        let source = concat!(
            "export function Asset(props: Props) @{\n",
            "  @switch (props.tag) {\n",
            "    @case 'title': {\n",
            "      /* title */\n",
            "      {props.title}\n",
            "    }\n",
            "    @default: {\n",
            "      <i />\n",
            "      // fallback\n",
            "      {props.fallback}\n",
            "    }\n",
            "  }\n",
            "}\n",
        );
        let options = root_options(&json!({}));
        let first =
            format_text_with_options(Path::new("Asset.tsrx"), source, Some(&options)).unwrap();
        assert!(first.code.contains("/* title */\n      {props.title}\n"), "{}", first.code);
        assert!(first.code.contains("// fallback\n      {props.fallback}\n"), "{}", first.code);
        let second =
            format_text_with_options(Path::new("Asset.tsrx"), &first.code, Some(&options)).unwrap();
        assert_eq!(second.code, first.code);
    }

    #[test]
    fn line_and_block_comments_before_case_body_expression_containers_keep_them_containers() {
        // Each position that starts a consequent (the body opening, a `;`, a `}`, a markup
        // element), followed by a line or block comment on the same line and then the `{`.
        let source = concat!(
            "export function Asset(props: Props) @{\n",
            "  @switch (props.tag) {\n",
            "    @case 'a': { // open line\n",
            "      {props.a}\n",
            "    }\n",
            "    @case 'b': { /* open block */ {props.b} }\n",
            "    @case 'c': {\n",
            "      const cc = props.c; /* after semi */ {cc}\n",
            "    }\n",
            "    @case 'd': {\n",
            "      const dd = props.d; // after semi\n",
            "      {dd}\n",
            "    }\n",
            "    @case 'e': {\n",
            "      if (props.e) { log(); } /* after brace */ {props.e}\n",
            "    }\n",
            "    @default: {\n",
            "      <i /> /* after markup */ {props.fallback}\n",
            "      <b /> // after markup\n",
            "      {props.other}\n",
            "    }\n",
            "  }\n",
            "}\n",
        );
        for options in [root_options(&json!({})), root_options(&json!({ "semi": false }))] {
            let first =
                format_text_with_options(Path::new("Asset.tsrx"), source, Some(&options)).unwrap();
            assert_eq!(first.metadata.mode, FormatMode::Projected);
            for expression in
                ["props.a", "props.b", "cc", "dd", "props.e", "props.fallback", "props.other"]
            {
                assert!(
                    first.code.contains(&format!("{{{expression}}}")),
                    "{expression}: {}",
                    first.code
                );
                assert!(
                    !first.code.contains(&format!("{expression};")),
                    "{expression}: {}",
                    first.code
                );
            }
            assert!(!first.code.contains("_t"), "{}", first.code);
            let second =
                format_text_with_options(Path::new("Asset.tsrx"), &first.code, Some(&options))
                    .unwrap();
            assert_eq!(second.code, first.code);
        }
    }

    #[test]
    fn a_unicode_line_terminator_before_a_case_body_expression_container_keeps_it_a_container() {
        // U+2028 and U+2029 end a line for ASI just like LF, so the `{` after them starts a
        // consequent, which `@tsrx/core` reads as an expression container.
        for terminator in ['\u{2028}', '\u{2029}'] {
            let source = format!(
                "export function Asset(props: Props) @{{\n  @switch (props.tag) {{\n    @case 'a': {{\n      const aa = props.a{terminator}{{aa}}\n    }}\n  }}\n}}\n"
            );
            for options in [root_options(&json!({})), root_options(&json!({ "semi": false }))] {
                let first =
                    format_text_with_options(Path::new("Asset.tsrx"), &source, Some(&options))
                        .unwrap();
                assert_eq!(first.metadata.mode, FormatMode::Projected);
                assert!(first.code.contains("{aa}"), "{}", first.code);
                assert!(!first.code.contains("aa;"), "{}", first.code);
                assert!(!first.code.contains("_t"), "{}", first.code);
                let second =
                    format_text_with_options(Path::new("Asset.tsrx"), &first.code, Some(&options))
                        .unwrap();
                assert_eq!(second.code, first.code);
            }
        }
    }

    #[test]
    fn case_body_expression_containers_lift_the_same_under_every_end_of_line() {
        // The lift finds Oxfmt's ASI guard, the container's line, and its indent by line breaks,
        // which are CR alone under `endOfLine: "cr"`.
        let source = concat!(
            "export function Asset(props: Props) @{\n",
            "  @switch (props.tag) {\n",
            "    @case 'style': {\n",
            "      const aa = props.a\n",
            "      {createElement('style', {\n",
            "        ...props.attrs,\n",
            "        dangerouslySetInnerHTML: { __html: props.children ?? '' },\n",
            "      })}\n",
            "    }\n",
            "    @default: {\n",
            "      <i />\n",
            "      {[props.fallback]}\n",
            "    }\n",
            "  }\n",
            "}\n",
        );
        for semi in [true, false] {
            let lf = root_options(&json!({ "semi": semi }));
            let expected =
                format_text_with_options(Path::new("Asset.tsrx"), source, Some(&lf)).unwrap().code;
            assert!(expected.contains("\n      })}\n"), "{expected}");
            assert!(expected.contains("\n      {[props.fallback]}\n"), "{expected}");
            for (end_of_line, terminator) in [("crlf", "\r\n"), ("cr", "\r")] {
                let options = root_options(&json!({ "semi": semi, "endOfLine": end_of_line }));
                let first =
                    format_text_with_options(Path::new("Asset.tsrx"), source, Some(&options))
                        .unwrap();
                assert_eq!(first.code, expected.replace('\n', terminator), "{end_of_line}");
                let second =
                    format_text_with_options(Path::new("Asset.tsrx"), &first.code, Some(&options))
                        .unwrap();
                assert_eq!(second.code, first.code, "{end_of_line}");
            }
        }
    }

    #[test]
    fn a_comment_in_a_dynamic_tag_expression_stays_in_the_opening_tag() {
        // The closing tag was written back from the formatted opening expression, comments and
        // all, and the next pass moved the closing tag's copy into the children as `{/* c */}`.
        for (source, expected) in [
            (
                "const a = <{Comp /* c */}>text</{Comp}>;\n",
                "const a = (\n  <{Comp /* c */}>\n    text\n  </{Comp}>\n);\n",
            ),
            ("const a = <{/* c */ Comp}></{Comp}>;\n", "const a = <{/* c */ Comp}></{Comp}>;\n"),
            (
                "const a = <{a /* x */.b}>text</{a /* x */.b}>;\n",
                "const a = (\n  <{a /* x */.b}>\n    text\n  </{a /* x */.b}>\n);\n",
            ),
            (
                "const a = <{Comp /* a /* b */}>text</{Comp}>;\n",
                "const a = (\n  <{Comp /* a /* b */}>\n    text\n  </{Comp}>\n);\n",
            ),
            (
                "const a = <{// c\nComp}>text</{Comp}>;\n",
                "const a = (\n  <{// c\n      Comp}\n  >\n    text\n  </{Comp}>\n);\n",
            ),
            (
                "const a = <{Comp // c\n}>text</{Comp}>;\n",
                "const a = (\n  <{Comp // c\n    }\n  >\n    text\n  </{Comp}>\n);\n",
            ),
            (
                "const a = <{Comp /* a /* b */ /* c */}>text</{Comp}>;\n",
                "const a = (\n  <{Comp /* a /* b */ /* c */}>\n    text\n  </{Comp}>\n);\n",
            ),
        ] {
            let first = format_text(Path::new("App.tsrx"), source).unwrap();
            assert_eq!(first.code, expected);
            assert_eq!(format_text(Path::new("App.tsrx"), &first.code).unwrap().code, expected);
        }
    }

    #[test]
    fn comment_markers_inside_a_dynamic_tag_expression_are_not_comments() {
        // Bugbot on tsrx-org/oxc#198: a `//` or `/*` in a regex, string, or template literal was
        // read as a comment, which cut the expression written into the closing tag.
        for (source, expected) in [
            (
                "const a = <{pick(typeof /\\//) /* c */}>text</{pick(typeof /\\//)}>;\n",
                "const a = (\n  <{pick(typeof /\\//) /* c */}>\n    text\n  </{pick(typeof /\\//)}>\n);\n",
            ),
            (
                "const a = <{tags[\"//\"] // c\n}>text</{tags[\"//\"]}>;\n",
                "const a = (\n  <{tags[\"//\"] // c\n    }\n  >\n    text\n  </{tags[\"//\"]}>\n);\n",
            ),
            (
                "const a = <{tags[`${\"`\"}/*`] /* c */}>text</{tags[`${\"`\"}/*`]}>;\n",
                "const a = (\n  <{tags[`${\"`\"}/*`] /* c */}>\n    text\n  </{tags[`${\"`\"}/*`]}>\n);\n",
            ),
        ] {
            let first = format_text(Path::new("App.tsrx"), source).unwrap();
            assert_eq!(first.code, expected);
            assert_eq!(format_text(Path::new("App.tsrx"), &first.code).unwrap().code, expected);
        }
    }
}
