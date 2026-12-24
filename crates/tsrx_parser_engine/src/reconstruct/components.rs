//! Turning the functions and `keyof` types that stood for `component` declarations and `renders`
//! types back into the authored nodes, once every span is authored again.

use tsrx_syntax::{
    ByteSpan, ComponentParameter, ComponentParameterKind, ComponentSyntax, authored_name,
};
use tsrx_tape_schema::{
    FlatTape, ListRecord, ListValueRecord, ObjectRecord, RecordIndex, ValueRef,
};

use crate::{TsrxParseError, lexical::FinalizationIndex};

use super::{
    access::{
        field_value, has_type, list_field, object_field, object_type, scalar_field, scalar_u32,
    },
    edits::append_node_head,
    nullable_object,
    spans::slice_authored,
};

/// Rewrites each reachable stand-in, and returns whether each entry of `components.parameters` is
/// a parameter of the tree.
pub(crate) fn reconstruct_components(
    tape: &mut FlatTape,
    authored: &str,
    components: &ComponentSyntax,
    finalization_index: &FinalizationIndex,
) -> Result<Vec<bool>, TsrxParseError> {
    let mut found = vec![false; components.parameters.len()];
    if components.edits.is_empty() {
        return Ok(found);
    }
    let mut functions = Vec::with_capacity(components.declarations.len());
    let mut operators = Vec::with_capacity(components.renders.len());
    for (index, _) in finalization_index.reachable_span_fields() {
        let raw = u32::try_from(index).map_err(|_| {
            TsrxParseError::ResourceExhausted("object index exceeds the 32-bit tape limit")
        })?;
        let object = RecordIndex::new(raw);
        match object_type(tape, object) {
            Some(r#""FunctionDeclaration""#) => {
                if let Some(id) = nullable_object(tape, object, "id")? {
                    let start = scalar_u32(tape, id, "start")?;
                    if let Ok(declaration) = components
                        .declarations
                        .binary_search_by_key(&start, |declaration| declaration.name.start)
                    {
                        functions.push((declaration, object));
                    }
                }
            }
            Some(r#""TSTypeOperator""#) => {
                let start = scalar_u32(tape, object, "start")?;
                if let Ok(renders) =
                    components.renders.binary_search_by_key(&start, |renders| renders.word)
                    && components.renders[renders].reading.is_operator()
                    && scalar_field(tape, object, "operator")? == r#""keyof""#
                {
                    operators.push((renders, object));
                }
            }
            _ => {}
        }
    }
    for (renders, object) in operators {
        let operator = tape.push_json_string_scalar(components.renders[renders].sign.operator())?;
        set_field(tape, object, "operator", operator)?;
    }
    for (declaration, function) in functions {
        restore_declaration(tape, authored, components, declaration, function, &mut found)?;
    }
    Ok(found)
}

fn restore_declaration(
    tape: &mut FlatTape,
    authored: &str,
    components: &ComponentSyntax,
    declaration: usize,
    function: RecordIndex,
    found: &mut [bool],
) -> Result<(), TsrxParseError> {
    let id = object_field(tape, function, "id")?;
    let params = list_field(tape, function, "params")?;
    let body = field_value(tape, function, "body")?;
    let start = scalar_u32(tape, function, "start")?;
    let end = scalar_u32(tape, function, "end")?;
    // A JavaScript-shaped tree has none of a function's types, so its component has none either.
    let types = tape
        .field_index(function, "returnType")
        .is_some()
        .then(|| -> Result<_, TsrxParseError> {
            let renders = match nullable_object(tape, function, "returnType")? {
                Some(annotation) => Some(field_value(tape, annotation, "typeAnnotation")?),
                None => None,
            };
            Ok((field_value(tape, function, "typeParameters")?, renders))
        })
        .transpose()?;
    let ranges = tape.field_index(function, "range").is_some();

    let first = components
        .parameters
        .partition_point(|parameter| (parameter.component as usize) < declaration);
    let entries = tape
        .values_indexed(params)
        .map(|(entry, value)| {
            value
                .as_object()
                .map(|object| (entry, object))
                .ok_or(TsrxParseError::Unsupported("component parameter is not an object"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    for (entry, local) in entries {
        if has_type(tape, local, r#""RestElement""#) {
            let rest = scalar_u32(tape, local, "start")?;
            if let Some(index) = parameter_at(components, first, declaration, rest) {
                found[index] = true;
            }
            continue;
        }
        let binding = scalar_u32(tape, local, "start")?;
        let record = parameter_at(components, first, declaration, binding);
        if let Some(index) = record {
            found[index] = true;
        }
        let record = record.map(|index| components.parameters[index]);
        let parameter = restore_parameter(tape, authored, id, local, record, ranges)?;
        tape.set_list_value(entry, ValueRef::object(parameter))?;
    }

    tape.clear_fields(function)?;
    append_node_head(tape, function, r#""ComponentDeclaration""#, ByteSpan::new(start, end))?;
    append_range(tape, function, (start, end), ranges)?;
    tape.append_field(function, "id", ValueRef::object(id))?;
    if let Some((type_parameters, _)) = types {
        tape.append_field(function, "typeParameters", type_parameters)?;
    }
    tape.append_field(function, "params", ValueRef::list(params))?;
    if let Some((_, renders)) = types {
        let renders = match renders {
            Some(renders) => renders,
            None => tape.push_scalar("null")?,
        };
        tape.append_field(function, "rendersType", renders)?;
    }
    tape.append_field(function, "body", body)?;
    Ok(())
}

/// The scan's record of the parameter of `declaration` that binds at `local`.
fn parameter_at(
    components: &ComponentSyntax,
    first: usize,
    declaration: usize,
    local: u32,
) -> Option<usize> {
    let records = &components.parameters[first..];
    let own = records
        .iter()
        .take_while(|parameter| parameter.component as usize == declaration)
        .position(|parameter| parameter.local == local)?;
    Some(first + own)
}

/// Builds the `ComponentParameter` around the binding `local`.
fn restore_parameter(
    tape: &mut FlatTape,
    authored: &str,
    id: RecordIndex,
    local: RecordIndex,
    record: Option<ComponentParameter>,
    ranges: bool,
) -> Result<RecordIndex, TsrxParseError> {
    let binding = if has_type(tape, local, r#""AssignmentPattern""#) {
        object_field(tape, local, "left")?
    } else {
        local
    };
    if let Some(question_end) = record.and_then(|record| record.optional_end) {
        restore_optional(tape, binding, question_end)?;
    }
    let end = scalar_u32(tape, local, "end")?;
    let (name, shorthand) = match record {
        Some(record) => (record.name, record.kind == ComponentParameterKind::Shorthand),
        // Only a scan that lost track of the header leaves a parameter without a record.
        None => (
            ByteSpan::new(scalar_u32(tape, binding, "start")?, scalar_u32(tape, binding, "end")?),
            true,
        ),
    };
    let name_node = restore_prop_name(tape, authored, id, name, ranges)?;
    let parameter = tape.push_object_record(ObjectRecord::default())?;
    append_node_head(tape, parameter, r#""ComponentParameter""#, ByteSpan::new(name.start, end))?;
    append_range(tape, parameter, (name.start, end), ranges)?;
    tape.append_field(parameter, "name", ValueRef::object(name_node))?;
    tape.append_field(parameter, "local", ValueRef::object(local))?;
    let shorthand = tape.push_scalar(if shorthand { "true" } else { "false" })?;
    tape.append_field(parameter, "shorthand", shorthand)?;
    Ok(parameter)
}

/// Puts back the `?` after a binding, which the projection leaves out. A JavaScript-shaped binding
/// has no `optional` and ends before the `?`, as a function's does.
fn restore_optional(
    tape: &mut FlatTape,
    binding: RecordIndex,
    question_end: u32,
) -> Result<(), TsrxParseError> {
    if tape.field_index(binding, "optional").is_none() {
        return Ok(());
    }
    let optional = tape.push_scalar("true")?;
    set_field(tape, binding, "optional", optional)?;
    if scalar_u32(tape, binding, "end")? < question_end {
        let end = tape.push_u32_scalar(question_end)?;
        set_field(tape, binding, "end", end)?;
        if let Some(range) = tape
            .field_index(binding, "range")
            .and_then(|field| tape.field_value(field))
            .and_then(ValueRef::as_list)
        {
            let last = tape.values_indexed(range).last().map(|(entry, _)| entry);
            tape.set_list_value(
                last.ok_or(TsrxParseError::Unsupported("ESTree range has no end"))?,
                end,
            )?;
        }
    }
    Ok(())
}

/// Builds the identifier or string a prop is named by. An identifier has the fields of the
/// component's own name.
fn restore_prop_name(
    tape: &mut FlatTape,
    authored: &str,
    id: RecordIndex,
    span: ByteSpan,
    ranges: bool,
) -> Result<RecordIndex, TsrxParseError> {
    let written = slice_authored(authored, span)?;
    let value = tape.push_json_string_scalar(&authored_name(written))?;
    let node = tape.push_object_record(ObjectRecord::default())?;
    if written.starts_with(['\'', '"']) {
        append_node_head(tape, node, r#""Literal""#, span)?;
        append_range(tape, node, (span.start, span.end), ranges)?;
        tape.append_field(node, "value", value)?;
        let raw = tape.push_json_string_scalar(written)?;
        tape.append_field(node, "raw", raw)?;
        return Ok(node);
    }
    append_node_head(tape, node, r#""Identifier""#, span)?;
    append_range(tape, node, (span.start, span.end), ranges)?;
    if tape.field_index(id, "decorators").is_some() {
        let decorators = tape.push_list_record(ListRecord::default())?;
        tape.append_field(node, "decorators", ValueRef::list(decorators))?;
    }
    tape.append_field(node, "name", value)?;
    if tape.field_index(id, "optional").is_some() {
        let optional = tape.push_scalar("false")?;
        tape.append_field(node, "optional", optional)?;
    }
    if tape.field_index(id, "typeAnnotation").is_some() {
        let annotation = tape.push_scalar("null")?;
        tape.append_field(node, "typeAnnotation", annotation)?;
    }
    Ok(node)
}

fn append_range(
    tape: &mut FlatTape,
    node: RecordIndex,
    (start, end): (u32, u32),
    ranges: bool,
) -> Result<(), TsrxParseError> {
    if !ranges {
        return Ok(());
    }
    let end = tape.push_u32_scalar(end)?;
    let last =
        tape.push_list_value_record(ListValueRecord { value: end, next: RecordIndex::NONE })?;
    let start = tape.push_u32_scalar(start)?;
    let first = tape.push_list_value_record(ListValueRecord { value: start, next: last })?;
    let range = tape.push_list_record(ListRecord { first_value: first, length: 2 })?;
    tape.append_field(node, "range", ValueRef::list(range))?;
    Ok(())
}

fn set_field(
    tape: &mut FlatTape,
    object: RecordIndex,
    name: &str,
    value: ValueRef,
) -> Result<(), TsrxParseError> {
    let field = tape
        .field_index(object, name)
        .ok_or(TsrxParseError::Unsupported("missing required ESTree field"))?;
    tape.set_field_value(field, value)?;
    Ok(())
}
