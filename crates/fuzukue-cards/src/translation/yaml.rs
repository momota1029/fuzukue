use std::ffi::CStr;
use std::mem::MaybeUninit;
use std::ops::Range;

use anyhow::{ensure, Result};
use unsafe_libyaml as yaml;

pub(crate) struct Scalar<'a> {
    pub value: &'a str,
    pub anchor: Option<&'a str>,
    pub tag: Option<&'a str>,
    pub plain: bool,
}

pub(crate) enum Event<'a> {
    Scalar(Scalar<'a>),
    Alias(&'a str),
    Mapping {
        flow: bool,
        anchor: Option<&'a str>,
        tagged: bool,
    },
    Sequence {
        anchor: Option<&'a str>,
        tagged: bool,
    },
    DocumentStart,
    End,
}

// serde_yaml uses the same parser but does not expose scalar styles or byte ranges.
// The parser borrows input. Each event owns its decoded strings through the visit.
pub(crate) fn visit(
    input: &str,
    mut visit: impl FnMut(Event<'_>, Range<usize>) -> Result<()>,
) -> Result<()> {
    struct Parser(*mut yaml::yaml_parser_t);
    impl Drop for Parser {
        fn drop(&mut self) {
            unsafe { yaml::yaml_parser_delete(self.0) }
        }
    }

    let mut parser = MaybeUninit::<yaml::yaml_parser_t>::uninit();
    // SAFETY: parser stays at this address until its guard deletes it. Input is
    // valid UTF-8 and lives through the parse. Successful events are deleted
    // once, after all borrows from the event have ended.
    unsafe {
        let ptr = parser.as_mut_ptr();
        ensure!(
            yaml::yaml_parser_initialize(ptr).ok,
            "cannot initialize YAML parser"
        );
        let parser = Parser(ptr);
        yaml::yaml_parser_set_encoding(parser.0, yaml::YAML_UTF8_ENCODING);
        yaml::yaml_parser_set_input_string(parser.0, input.as_ptr(), input.len() as u64);
        loop {
            let mut event = MaybeUninit::<yaml::yaml_event_t>::uninit();
            ensure!(
                yaml::yaml_parser_parse(parser.0, event.as_mut_ptr()).ok,
                "invalid card YAML"
            );
            let mut event = event.assume_init();
            let end = event.type_ == yaml::YAML_STREAM_END_EVENT;
            let span = event.start_mark.index as usize..event.end_mark.index as usize;
            let optional_name = |ptr: *const u8| -> Result<Option<&str>> {
                Ok((!ptr.is_null())
                    .then(|| CStr::from_ptr(ptr.cast()).to_str())
                    .transpose()?)
            };
            let event_result = match event.type_ {
                yaml::YAML_SCALAR_EVENT => {
                    let scalar = event.data.scalar;
                    let value = std::slice::from_raw_parts(scalar.value, scalar.length as usize);
                    let anchor = (!scalar.anchor.is_null())
                        .then(|| CStr::from_ptr(scalar.anchor.cast()).to_str())
                        .transpose();
                    let tag = (!scalar.tag.is_null())
                        .then(|| CStr::from_ptr(scalar.tag.cast()).to_str())
                        .transpose();
                    match (std::str::from_utf8(value), anchor, tag) {
                        (Ok(value), Ok(anchor), Ok(tag)) => visit(
                            Event::Scalar(Scalar {
                                value,
                                anchor,
                                tag,
                                plain: scalar.plain_implicit,
                            }),
                            span,
                        ),
                        _ => Err(anyhow::anyhow!("invalid UTF-8 in card YAML")),
                    }
                }
                yaml::YAML_ALIAS_EVENT => CStr::from_ptr(event.data.alias.anchor.cast())
                    .to_str()
                    .map_err(anyhow::Error::from)
                    .and_then(|name| visit(Event::Alias(name), span)),
                yaml::YAML_MAPPING_START_EVENT => {
                    let mapping = event.data.mapping_start;
                    optional_name(mapping.anchor).and_then(|anchor| {
                        visit(
                            Event::Mapping {
                                flow: mapping.style == yaml::YAML_FLOW_MAPPING_STYLE,
                                anchor,
                                tagged: !mapping.tag.is_null(),
                            },
                            span,
                        )
                    })
                }
                yaml::YAML_SEQUENCE_START_EVENT => {
                    let sequence = event.data.sequence_start;
                    optional_name(sequence.anchor).and_then(|anchor| {
                        visit(
                            Event::Sequence {
                                anchor,
                                tagged: !sequence.tag.is_null(),
                            },
                            span,
                        )
                    })
                }
                yaml::YAML_DOCUMENT_START_EVENT => visit(Event::DocumentStart, span),
                yaml::YAML_MAPPING_END_EVENT | yaml::YAML_SEQUENCE_END_EVENT => {
                    visit(Event::End, span)
                }
                _ => Ok(()),
            };
            yaml::yaml_event_delete(&mut event);
            event_result?;
            if end {
                return Ok(());
            }
        }
    }
}

// A node's collection start event covers only the opening delimiter. Track
// its matching end so edits can replace a full block or flow value.
pub(super) fn replace_field(input: &str, name: &str, value: &str) -> Result<String> {
    edit_field(input, name, name, value)
}

pub(crate) fn replace_quoted_field(input: &str, name: &str, value: &str) -> Result<String> {
    edit_field(input, name, &serde_json::to_string(name)?, value)
}

fn edit_field(input: &str, name: &str, encoded: &str, value: &str) -> Result<String> {
    let mut root = None;
    let mut depth = 0;
    let mut key = true;
    let mut selected = false;
    let mut field = None;
    let mut field_start = None;
    let mut field_end = 0;
    let mut members = 0;
    visit(input, |event, span| {
        if depth == 0 {
            if let Event::Mapping { flow, .. } = event {
                root = Some((span.clone(), flow));
            }
        } else if depth == 1 && !matches!(event, Event::End) {
            if key {
                members += 1;
                selected = matches!(&event, Event::Scalar(scalar) if scalar.value == name);
            } else if selected {
                match event {
                    Event::Mapping { .. } | Event::Sequence { .. } => {
                        field_start = Some(span.start);
                        field_end = span.end;
                    }
                    _ => field = Some(span.clone()),
                }
            }
            key = !key;
        } else if field_start.is_some() {
            if !span.is_empty() {
                field_end = span.end;
            }
            if depth == 2 && matches!(event, Event::End) {
                field = Some(field_start.take().unwrap()..field_end);
            }
        }
        match event {
            Event::Mapping { .. } | Event::Sequence { .. } => depth += 1,
            Event::End => depth -= 1,
            _ => {}
        }
        Ok(())
    })?;

    let (root, flow) = root.ok_or_else(|| anyhow::anyhow!("expected a YAML mapping"))?;
    let mut output = input.to_owned();
    if let Some(span) = field {
        let prefix = &input[..span.start];
        let leading = if prefix.ends_with('\n') && !flow {
            "  "
        } else if prefix.ends_with(':') || span.is_empty() {
            " "
        } else {
            ""
        };
        let trailing = if input[span.clone()].ends_with('\n') {
            "\n"
        } else {
            ""
        };
        output.replace_range(span, &format!("{leading}{value}{trailing}"));
    } else if flow {
        let comma = if members > 0 { ", " } else { "" };
        output.insert_str(root.end, &format!("{encoded}: {value}{comma}"));
    } else {
        let indent = input[..root.start].rsplit('\n').next().unwrap_or_default();
        output.insert_str(root.start, &format!("{encoded}: {value}\n{indent}"));
    }
    Ok(output)
}
