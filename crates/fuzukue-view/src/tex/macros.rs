use std::collections::{HashMap, HashSet};

use fuzukue_proto::{MathMacro, MathMacroParameter as Parameter};

use super::Input;

const MAX_DEPTH: usize = 48;
const MAX_EXPANSIONS: usize = 1024;
const MAX_BYTES: usize = 256 * 1024;

/// A lookup table reused across the bodies of one manuscript.
#[derive(Default)]
pub struct MathMacros {
    definitions: HashMap<String, MathMacro>,
    literal_prefixes: HashSet<String>,
}

impl MathMacros {
    pub fn new(definitions: &[MathMacro]) -> Self {
        let literal_prefixes = definitions.iter().filter_map(|definition| {
            let prefix = definition.name.trim_end_matches(|c: char| c.is_ascii_digit());
            (!prefix.is_empty() && prefix.len() != definition.name.len()).then(|| prefix.to_owned())
        }).collect();
        Self {
            definitions: definitions.iter().map(|definition| {
                (definition.name.clone(), definition.clone())
            }).collect(),
            literal_prefixes,
        }
    }

    /// Expand literal macros using the same input rules as the TeX reader.
    /// Keep the formula intact when an invocation cannot be expanded safely.
    pub fn expand_math(&self, tex: &str) -> String {
        let mut budget = Budget::new(true);
        self.expand(Input::literal(tex), &mut budget).unwrap_or_else(|| tex.to_owned())
    }

    pub(super) fn contains_call(&self, name: &str, mut input: Input<'_>) -> bool {
        self.definition(name, &mut input).is_some()
    }

    fn definition(&self, name: &str, input: &mut Input<'_>) -> Option<&MathMacro> {
        if self.literal_prefixes.contains(name) {
            let mut next = *input;
            next.skip_ignored();
            let digits = next.rest().bytes().take_while(u8::is_ascii_digit).count();
            if digits != 0 {
                let spelling = format!("{name}{}", &next.rest()[..digits]);
                for end in (name.len() + 1..=spelling.len()).rev() {
                    if let Some(definition) = self.definitions.get(&spelling[..end]) {
                        next.pos += end - name.len();
                        *input = next;
                        return Some(definition);
                    }
                }
            }
        }
        self.definitions.get(name)
    }

    pub(super) fn expand_prose(&self, name: &str, input: &mut Input<'_>) -> Option<String> {
        let mut next = *input;
        let mut budget = Budget::new(false);
        let expanded = self.expand_call(name, &mut next, &mut budget)?;
        *input = next;
        Some(expanded)
    }

    fn expand(&self, mut input: Input<'_>, budget: &mut Budget) -> Option<String> {
        let mut output = String::new();
        let mut literal = input.pos;
        while !input.rest().is_empty() {
            let start = input.pos;
            if input.take("%") {
                append(&mut output, &input.tex[literal..start]);
                input.comment();
                literal = input.pos;
            } else if let Some(name) = input.control() {
                if self.contains_call(name, input) || conditional(name).is_some()
                    || budget.math && matches!(name, "ensuremath" | "xspace" | "protect" | "texorpdfstring")
                {
                    let mut next = input;
                    if let Some(value) = self.expand_call(name, &mut next, budget) {
                        append(&mut output, &input.tex[literal..start]);
                        append(&mut output, &value);
                        input = next;
                        literal = input.pos;
                    } else if budget.depth != 0 || !budget.math {
                        return None;
                    }
                }
            } else {
                input.char();
            }
            if output.len() > MAX_BYTES {
                return None;
            }
        }
        append(&mut output, &input.tex[literal..input.pos]);
        (output.len() <= MAX_BYTES).then_some(output)
    }

    fn expand_call(&self, name: &str, input: &mut Input<'_>, budget: &mut Budget) -> Option<String> {
        budget.expansions = budget.expansions.checked_sub(1)?;
        if budget.depth == MAX_DEPTH {
            return None;
        }
        budget.depth += 1;
        let value = self.expand_definition(name, input, budget);
        budget.depth -= 1;
        value
    }

    fn expand_definition(&self, name: &str, input: &mut Input<'_>, budget: &mut Budget) -> Option<String> {
        let body = if let Some(definition) = self.definition(name, input) {
            invocation(definition, input)?
        } else if budget.math && matches!(name, "ensuremath" | "texorpdfstring") {
            let value = input.arg('{')?.rest().to_owned();
            if name == "texorpdfstring" { input.arg('{')?; }
            value
        } else if budget.math && matches!(name, "xspace" | "protect") {
            String::new()
        } else {
            let (test, branches) = conditional(name)?;
            let condition = input.arg('{')?;
            let value = self.expand(condition, budget)?;
            let result = test(value.trim())?;
            let yes = if branches != "F" { Some(input.arg('{')?) } else { None };
            let no = if branches != "T" { Some(input.arg('{')?) } else { None };
            let branch = if result { yes } else { no };
            branch.map_or_else(String::new, |arg| arg.rest().to_owned())
        };
        budget.bytes = budget.bytes.checked_sub(body.len())?;
        // A literal alias can take its arguments from the calling input.
        let mut alias = Input::literal(body.trim());
        match alias.control() {
            Some(name) if alias.rest().is_empty() && self.contains_call(name, *input) => {
                self.expand_call(name, input, budget)
            }
            _ => self.expand(Input::literal(&body), budget),
        }
    }
}

struct Budget {
    depth: usize,
    expansions: usize,
    bytes: usize,
    math: bool,
}

impl Budget {
    fn new(math: bool) -> Self {
        Self { depth: 0, expansions: MAX_EXPANSIONS, bytes: MAX_BYTES, math }
    }
}

fn invocation(definition: &MathMacro, input: &mut Input<'_>) -> Option<String> {
    if definition.arguments > 9 {
        return None;
    }
    let mut arguments = Vec::with_capacity(definition.arguments.into());
    for index in 0..definition.arguments as usize {
        let value = match definition.parameters.get(index).unwrap_or(&Parameter::Required) {
            Parameter::Required => required(input)?,
            Parameter::Optional(default) => input.arg('[').map(Input::rest)
                .unwrap_or_else(|| default.as_deref().unwrap_or(r"\NoValue")),
            Parameter::Star => {
                let mut next = *input;
                next.skip_ignored();
                if next.take("*") {
                    *input = next;
                    r"\BooleanTrue"
                } else {
                    r"\BooleanFalse"
                }
            }
        };
        arguments.push(value);
    }
    substitute(&definition.body, &arguments)
}

fn required<'a>(input: &mut Input<'a>) -> Option<&'a str> {
    if let Some(group) = input.arg('{') {
        return Some(group.rest());
    }
    input.skip_ignored();
    let start = input.pos;
    if input.control().is_none() {
        match input.char()? {
            '{' | '}' | '$' => return None,
            _ => {}
        }
    }
    Some(&input.tex[start..input.pos])
}

fn substitute(body: &str, arguments: &[&str]) -> Option<String> {
    let mut output = String::new();
    let mut input = Input::literal(body);
    let mut literal = 0;
    while !input.rest().is_empty() {
        let start = input.pos;
        if input.control().is_some() {
            continue;
        }
        if input.take("#") {
            append(&mut output, &body[literal..start]);
            let digit = input.char()?;
            if digit == '#' {
                output.push('#');
            } else {
                let index = digit.to_digit(10)?.checked_sub(1)? as usize;
                append(&mut output, arguments.get(index)?);
            }
            if output.len() > MAX_BYTES {
                return None;
            }
            literal = input.pos;
        } else {
            input.char();
        }
    }
    append(&mut output, &body[literal..]);
    (output.len() <= MAX_BYTES).then_some(output)
}

// Keep a control word and a following literal letter in separate TeX tokens.
fn append(output: &mut String, tex: &str) {
    if tex.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '@') {
        let end = output.trim_end_matches(|ch: char| ch.is_ascii_alphabetic() || ch == '@');
        if end.len() < output.len() && end.ends_with('\\')
            && end.bytes().rev().take_while(|&byte| byte == b'\\').count() % 2 != 0
        {
            output.push(' ');
        }
    }
    output.push_str(tex);
}

fn conditional(name: &str) -> Option<(fn(&str) -> Option<bool>, &str)> {
    if let Some(tail @ ("TF" | "T" | "F")) = name.strip_prefix("IfBoolean") {
        Some((|value| match value {
            r"\BooleanTrue" => Some(true),
            r"\BooleanFalse" => Some(false),
            _ => None,
        }, tail))
    } else if let Some(tail @ ("TF" | "T" | "F")) = name.strip_prefix("IfNoValue") {
        Some((|value| Some(value == r"\NoValue"), tail))
    } else if let Some(tail @ ("TF" | "T" | "F")) = name.strip_prefix("IfValue") {
        Some((|value| Some(value != r"\NoValue"), tail))
    } else {
        None
    }
}
