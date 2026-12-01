//! Literal LaTeX numbering for the manuscript card view.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
    path::Path,
    time::SystemTime,
};

use fuzukue_cards::latex_book::scan::{argument, optional, starred, tokens, whitespace};
use tojihimo::Snapshot;

use super::resources::{candidate, read};

type Numbers = BTreeMap<usize, String>;
type Labels = HashMap<String, Option<String>>;
type References<'a> = Vec<(usize, &'a str, &'a str)>;

pub(super) struct Numbering {
    fragments: Vec<Range<usize>>,
    values: Numbers,
    pub(super) stale: bool,
}

impl Numbering {
    pub(super) fn collect(snapshot: &Snapshot, aux: Option<&Aux>) -> Self {
        let sources: HashMap<_, _> = snapshot.sources.iter()
            .map(|source| (source.path.as_str(), source.original_text.as_str())).collect();
        let mut tex = String::new();
        let mut fragments = Vec::with_capacity(snapshot.traversal.len());
        let mut previous = None;
        for span in &snapshot.traversal {
            let path = span.source_path.as_str();
            if previous.is_some() && previous != Some((path, span.range.start)) {
                tex.push('\n');
            }
            let start = tex.len();
            tex.push_str(&sources[path][span.range.start..span.range.end]);
            fragments.push(start..tex.len());
            previous = Some((path, span.range.end));
        }
        let values = analyze(&tex, aux.filter(|aux| !aux.incomplete));
        Self { fragments, values, stale: aux.is_some_and(|aux| aux.stale) }
    }

    pub(super) fn for_card(&self, spans: &[usize]) -> Vec<(usize, String)> {
        let mut offset = 0;
        let mut numbers = Vec::new();
        for &span in spans {
            let range = &self.fragments[span];
            for (&position, value) in self.values.range(range.clone()) {
                // Keep an index row small even if the card contains a large table of equations.
                if numbers.len() == 256 {
                    return numbers;
                }
                numbers.push((offset + position - range.start, value.clone()));
            }
            offset += range.len();
        }
        numbers
    }
}

pub(super) struct Aux {
    labels: Labels,
    stale: bool,
    incomplete: bool,
}

impl Aux {
    pub(super) fn load(
        root: &Path, build_bbl: Option<&Path>, repository: &Path, newest_source: Option<SystemTime>,
        mut watch: impl FnMut(&Path),
    ) -> Option<Self> {
        let adjacent = root.with_extension("aux");
        let name = adjacent.file_name()?;
        let paths = [
            root.parent()?.join("build").join(name),
            root.parent()?.join("out").join(name),
            adjacent.clone(),
        ];
        let mut chosen = None;
        let mut incomplete = false;
        for path in build_bbl.map(|path| path.with_extension("aux")).into_iter().chain(paths) {
            let Some(found) = candidate(repository, &path, &mut watch) else { continue };
            let aux_time = modified(&found);
            let pdf_time = candidate(repository, &path.with_extension("pdf"), &mut watch)
                .and_then(|pdf| modified(&pdf));
            // TeX can rewrite the auxiliary file before a new PDF is available.
            let partial = newest_source.is_some_and(|source| {
                pdf_time.is_some_and(|pdf| pdf < source && aux_time.is_some_and(|aux| pdf < aux))
            });
            if partial {
                incomplete = true;
                continue;
            }
            let stale = newest_source.is_some_and(|source| aux_time.is_none_or(|aux| aux < source));
            // A completed build for the current sources takes precedence over a
            // stale build in a preferred output directory.
            if chosen.as_ref().is_none_or(|(_, was_stale)| *was_stale && !stale) {
                chosen = Some((found, stale));
            }
        }
        let Some((main, _)) = chosen else {
            return incomplete.then(|| Self { labels: HashMap::new(), stale: true, incomplete: true });
        };
        let directory = main.parent()?.to_owned();
        let mut stack = vec![main];
        let mut seen = HashSet::new();
        let mut bytes = 0;
        let mut result = Self { labels: HashMap::new(), stale: false, incomplete: false };
        while let Some(path) = stack.pop() {
            if !seen.insert(path.clone()) {
                continue;
            }
            if seen.len() > 128 || bytes > 8 * 1024 * 1024 {
                result.stale = true;
                break;
            }
            result.stale |= newest_source.is_some_and(|source| {
                modified(&path).is_none_or(|aux| source > aux)
            });
            let Some(tex) = read(&path) else {
                result.stale = true;
                continue;
            };
            bytes += tex.len();
            for token in tokens(&tex) {
                match &tex[token.clone()] {
                    r"\newlabel" => {
                        if let Some((key, end)) = group(&tex, token.end) {
                            let number = group(&tex, end).and_then(|(record, _)| group(record, 0))
                                .and_then(|(number, _)| auxiliary_number(number));
                            insert_label(&mut result.labels, key, number.map(str::to_owned));
                        }
                    }
                    r"\@input" => {
                        if let Some((name, _)) = group(&tex, token.end) {
                            let name = Path::new(name.trim());
                            if name.is_relative() && name.extension().is_some_and(|ext| ext == "aux") {
                                if let Some(child) = candidate(repository, &directory.join(name), &mut watch) {
                                    stack.push(child);
                                } else {
                                    result.stale = true;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Some(result)
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|metadata| metadata.modified()).ok()
}

fn group(tex: &str, offset: usize) -> Option<(&str, usize)> {
    argument(tex, offset, '{', '}')
}

fn literal(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty() && value.len() <= 64 && !value.chars().any(|ch| {
        ch.is_control() || matches!(ch, '\\' | '{' | '}' | '$' | '%' | '&' | '#' | '^' | '_' | '~')
    })).then_some(value)
}

fn auxiliary_number(mut number: &str) -> Option<&str> {
    // AMS writes an extra group around an explicit display tag.
    while let Some((inside, end)) = group(number, 0) {
        if whitespace(number, end) != number.len() {
            break;
        }
        number = inside;
    }
    literal(number)
}

fn insert_label(labels: &mut Labels, key: &str, value: Option<String>) {
    labels.entry(key.trim().to_owned()).and_modify(|old| {
        if *old != value {
            *old = None;
        }
    }).or_insert(value);
}

#[derive(Default)]
struct Counter {
    value: Option<i64>,
    resets: Vec<String>,
    prefix: Option<String>,
    omit_zero_prefix: bool,
    alphabetic_prefix: bool,
    format: CounterFormat,
}

#[derive(Clone, Copy, Default)]
enum CounterFormat {
    #[default]
    Arabic,
    Roman,
    Alphabetic,
    JapaneseAppendix,
    Unknown,
}

impl CounterFormat {
    fn number(self, mut value: i64) -> Option<String> {
        match self {
            Self::Arabic => Some(value.to_string()),
            Self::Alphabetic | Self::JapaneseAppendix => {
                let index = u8::try_from(value.checked_sub(1)?).ok().filter(|n| *n < 26)?;
                let letter = char::from(b'A' + index);
                // jsarticle's default appendix name is part of the TeX counter value.
                Some(if matches!(self, Self::JapaneseAppendix) {
                    format!("\u{4ed8}\u{9332}{letter}")
                } else {
                    letter.to_string()
                })
            }
            Self::Roman if (1..=3999).contains(&value) => {
                let mut text = String::new();
                for (number, glyph) in [
                    (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"),
                    (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I"),
                ] {
                    while value >= number {
                        text.push_str(glyph);
                        value -= number;
                    }
                }
                Some(text)
            }
            Self::Roman | Self::Unknown => None,
        }
    }
}

#[derive(Default)]
struct Counters {
    values: HashMap<String, Counter>,
    theorems: HashMap<String, Option<String>>,
    chapter_class: bool,
    class_known: bool,
    js_appendix: Option<CounterFormat>,
    amsmath: bool,
    unnumbered_chapters: bool,
    reliable: bool,
    depth: i64,
}

const HEADINGS: [&str; 7] = ["part", "chapter", "section", "subsection", "subsubsection", "paragraph", "subparagraph"];

impl Counters {
    fn document_class(&mut self, class: &str, options: &str) {
        self.chapter_class = matches!(class, "book" | "report");
        self.class_known = self.chapter_class || matches!(class, "article" | "amsart" | "jsarticle");
        self.js_appendix = (class == "jsarticle").then(|| {
            if options.split(',').any(|option| option.trim() == "english") {
                CounterFormat::Alphabetic
            } else {
                CounterFormat::JapaneseAppendix
            }
        });
        self.amsmath = class == "amsart";
        self.reliable = self.class_known;
        self.depth = if self.chapter_class { 2 } else { 3 };
        for (index, &name) in HEADINGS.iter().enumerate() {
            let parent = (index >= if self.chapter_class { 2 } else { 3 }).then(|| HEADINGS[index - 1]);
            self.declare(name, parent, parent);
        }
        let parent = self.chapter_class.then_some("chapter");
        self.declare("equation", parent, parent);
        self.values.get_mut("equation").unwrap().omit_zero_prefix = self.chapter_class;
        if class != "amsart" {
            self.values.get_mut("part").unwrap().format = CounterFormat::Roman;
        }
    }

    fn declare(&mut self, key: &str, reset: Option<&str>, prefix: Option<&str>) {
        self.values.entry(key.to_owned()).or_insert(Counter {
            value: Some(0),
            resets: reset.into_iter().map(str::to_owned).collect(),
            prefix: prefix.map(str::to_owned),
            omit_zero_prefix: false,
            alphabetic_prefix: false,
            format: CounterFormat::Arabic,
        });
    }

    fn within(&mut self, key: &str, parent: &str, format: Option<CounterFormat>) {
        if !self.values.contains_key(parent) {
            self.reliable = false;
            return;
        }
        if let Some(counter) = self.values.get_mut(key) {
            if !counter.resets.iter().any(|name| name == parent) {
                counter.resets.push(parent.to_owned());
            }
            if let Some(format) = format {
                counter.prefix = Some(parent.to_owned());
                counter.omit_zero_prefix = false;
                counter.alphabetic_prefix = false;
                counter.format = format;
            }
        }
    }

    fn step(&mut self, key: &str) -> Option<String> {
        let counter = self.values.get_mut(key)?;
        counter.value = counter.value.and_then(|number| number.checked_add(1));
        let mut reset = vec![key.to_owned()];
        let mut seen = HashSet::new();
        while let Some(parent) = reset.pop() {
            if seen.insert(parent.clone()) {
                for (name, counter) in &mut self.values {
                    if counter.resets.contains(&parent) {
                        counter.value = Some(0);
                        reset.push(name.clone());
                    }
                }
            }
        }
        self.reliable.then(|| self.format(key, 16)).flatten()
    }

    fn format(&self, key: &str, depth: usize) -> Option<String> {
        if depth == 0 {
            return None;
        }
        let counter = self.values.get(key)?;
        let number = counter.format.number(counter.value?)?;
        match counter.prefix.as_deref() {
            Some(parent) if !counter.omit_zero_prefix || self.values.get(parent)?.value? > 0 => {
                let prefix = if counter.alphabetic_prefix {
                    CounterFormat::Alphabetic.number(self.values.get(parent)?.value?)?
                } else {
                    self.format(parent, depth - 1)?
                };
                Some(format!("{prefix}.{number}"))
            }
            _ => Some(number),
        }
    }

    fn appendix(&mut self) {
        let (top, child) = if self.chapter_class { ("chapter", "section") } else { ("section", "subsection") };
        if let Some(counter) = self.values.get_mut(top) {
            counter.prefix = None;
            counter.format = self.js_appendix.unwrap_or(CounterFormat::Alphabetic);
        }
        if let Some(counter) = self.values.get_mut(child).filter(|_| self.js_appendix.is_some()) {
            // jsarticle uses the bare letter for subsection numbers.
            counter.prefix = Some(top.to_owned());
            counter.alphabetic_prefix = true;
            counter.format = CounterFormat::Arabic;
        }
        for name in [top, child] {
            if let Some(counter) = self.values.get_mut(name) {
                counter.value = Some(0);
            }
        }
    }

    fn numbered_heading(&self, key: &str) -> bool {
        if !self.class_known {
            return true;
        }
        let index = HEADINGS.iter().position(|&name| name == key).unwrap();
        let level = match index {
            0 if self.chapter_class => -1,
            0 => 0,
            _ => index as i64 - 1,
        };
        level <= self.depth && (key != "chapter" || self.chapter_class && !self.unnumbered_chapters)
    }
}

#[derive(Default)]
struct Target<'a> {
    offset: usize,
    number: Option<String>,
    labels: Vec<&'a str>,
    tag: bool,
}

fn alphabetic_counter_prefix<'a>(body: &'a str, counter: &str) -> Option<&'a str> {
    let body = body.trim().strip_prefix(r"\Alph")?;
    let (prefix, end) = group(body, 0)?;
    let body = body[end..].strip_prefix(r".\arabic")?;
    let (suffix, end) = group(body, 0)?;
    (end == body.len() && suffix == counter && prefix != counter).then_some(prefix)
}

fn structural_command(command: &str) -> bool {
    matches!(command, r"\stepcounter" | r"\refstepcounter" | r"\setcounter" | r"\addtocounter" |
        r"\numberwithin" | r"\begin" | r"\end" | r"\label" | r"\appendix")
        || HEADINGS.contains(&command.trim_start_matches('\\'))
}

fn analyze(tex: &str, aux: Option<&Aux>) -> Numbers {
    let mut counters = Counters::default();
    let mut output = BTreeMap::new();
    let mut targets = Vec::<Target<'_>>::new();
    let mut refs = Vec::new();
    let mut current = None;
    let mut environments = Vec::new();
    let mut skip = 0;
    let mut in_document = false;

    for token in tokens(tex) {
        if token.start < skip {
            continue;
        }
        let command = &tex[token.clone()];
        let end = token.end;
        match command {
            r"\documentclass" if !in_document => {
                let (options, after_options) = argument(tex, end, '[', ']').unwrap_or(("", end));
                if let Some((class, next)) = group(tex, after_options) {
                    skip = next;
                    counters.document_class(class.trim(), options);
                }
            }
            r"\usepackage" | r"\RequirePackage" if !in_document => {
                if let Some((packages, next)) = group(tex, optional(tex, end)) {
                    skip = next;
                    counters.amsmath |= packages.split(',').any(|package| matches!(package.trim(), "amsmath" | "mathtools"));
                    // A package can redefine a counter before any literal steps are seen.
                    counters.reliable &= packages.split(',').all(|package| matches!(package.trim(),
                        "amsmath" | "amsthm" | "amssymb" | "amsfonts" | "mathtools" | "bm" |
                        "hyperref" | "cleveref" | "url" | "xurl" | "nameref" |
                        "geometry" | "graphicx" | "graphics" | "xcolor" | "color" | "tikz" |
                        "booktabs" | "array" | "tabularx" | "longtable" | "multirow" | "enumitem" |
                        "babel" | "fontenc" | "inputenc" | "fontspec" | "lmodern" | "microtype" |
                        "natbib" | "cite" | "chngcntr" | "comment" | "verbatim" | "ifthen"
                    ));
                }
            }
            r"\newcounter" => {
                if let Some((name, next)) = group(tex, end) {
                    let parent = argument(tex, next, '[', ']');
                    skip = parent.map_or(next, |(_, after)| after);
                    counters.declare(name, parent.map(|(name, _)| name), None);
                }
            }
            r"\newtheorem" => {
                let star = starred(tex, end);
                if let Some((name, next)) = group(tex, star) {
                    let shared = argument(tex, next, '[', ']');
                    if let Some((_, after_title)) = group(tex, shared.map_or(next, |(_, after)| after)) {
                        let parent = argument(tex, after_title, '[', ']');
                        skip = parent.map_or(after_title, |(_, after)| after);
                        if star != end {
                            counters.theorems.insert(name.to_owned(), None);
                        } else if let Some((other, _)) = shared {
                            let counter = counters.theorems.get(other).cloned().flatten()
                                .or_else(|| counters.values.contains_key(other).then(|| other.to_owned()));
                            counters.theorems.insert(name.to_owned(), counter);
                        } else {
                            let parent = parent.map(|(name, _)| name);
                            counters.declare(name, parent, parent);
                            counters.theorems.insert(name.to_owned(), Some(name.to_owned()));
                        }
                    }
                }
            }
            r"\numberwithin" | r"\counterwithin" | r"\counterwithout" | r"\setcounter" | r"\addtocounter" => {
                let star = starred(tex, end);
                let style = argument(tex, star, '[', ']');
                if let Some((name, (value, next))) = group(tex, style.map_or(star, |(_, next)| next))
                    .and_then(|(name, next)| group(tex, next).map(|arg| (name, arg)))
                {
                    skip = next;
                    let format = (star == end).then(|| match style.map(|(style, _)| style.trim()) {
                        None | Some(r"\arabic") => CounterFormat::Arabic,
                        Some(r"\Roman") => CounterFormat::Roman,
                        Some(r"\Alph") => CounterFormat::Alphabetic,
                        _ => CounterFormat::Unknown,
                    });
                    match command {
                        r"\numberwithin" | r"\counterwithin" => counters.within(name, value, format),
                        r"\counterwithout" => {
                            if let Some(counter) = counters.values.get_mut(name) {
                                counter.resets.retain(|name| name != value);
                                if let Some(format) = format {
                                    counter.prefix = None;
                                    counter.format = format;
                                }
                            }
                        }
                        r"\setcounter" if name == "secnumdepth" => {
                            if let Ok(value) = value.trim().parse() {
                                counters.depth = value;
                            } else {
                                counters.reliable = false;
                            }
                        }
                        _ => {
                            if let Some(counter) = counters.values.get_mut(name) {
                                let value = value.trim().parse::<i64>().ok();
                                counter.value = if command == r"\setcounter" { value }
                                    else { counter.value.zip(value).and_then(|(left, right)| left.checked_add(right)) };
                            }
                        }
                    }
                }
            }
            r"\newcommand" | r"\renewcommand" | r"\providecommand" | r"\DeclareRobustCommand" => {
                let start = whitespace(tex, starred(tex, end));
                let name = group(tex, start).or_else(|| tokens(&tex[start..]).next()
                    .filter(|name| name.start == 0).map(|name| (&tex[start..start + name.end], start + name.end)));
                if let Some((name, next)) = name {
                    if let Some((body, next)) = group(tex, optional(tex, optional(tex, next))) {
                        skip = next;
                        if let Some(key) = name.trim().strip_prefix(r"\the") {
                            let prefix = alphabetic_counter_prefix(body, key)
                                .filter(|prefix| counters.values.contains_key(*prefix));
                            if let Some(counter) = counters.values.get_mut(key) {
                                counter.format = CounterFormat::Unknown;
                                if let Some(prefix) = prefix {
                                    counter.prefix = Some(prefix.to_owned());
                                    counter.omit_zero_prefix = false;
                                    counter.alphabetic_prefix = true;
                                    counter.format = CounterFormat::Arabic;
                                }
                            }
                        }
                        if name.trim() == r"\appendixname" && counters.js_appendix.is_some() {
                            counters.js_appendix = Some(CounterFormat::Unknown);
                        }
                        if structural_command(name.trim()) || tokens(body).any(|token| structural_command(&body[token])) {
                            counters.reliable = false;
                        }
                    }
                }
            }
            r"\mathtoolsset" => {
                if let Some((options, next)) = group(tex, end) {
                    skip = next;
                    if options.contains("showonlyrefs") {
                        if let Some(counter) = counters.values.get_mut("equation") {
                            counter.format = CounterFormat::Unknown;
                        }
                    }
                }
            }
            r"\frontmatter" | r"\backmatter" | r"\mainmatter" if counters.chapter_class => {
                counters.unnumbered_chapters = command != r"\mainmatter";
                current = None;
            }
            r"\documentstyle" | r"\includeonly" |
            r"\def" | r"\gdef" | r"\xdef" | r"\edef" | r"\let" | r"\AtBeginDocument" |
            r"\newenvironment" | r"\renewenvironment" | r"\refstepcounter" | r"\stepcounter" => {
                counters.reliable = false;
                current = None;
            }
            _ if command.starts_with(r"\if") && command != r"\iff" => {
                // A literal scan cannot determine which branch advances a counter.
                counters.reliable = false;
                current = None;
            }
            r"\[" if in_document => {
                skip = equation(tex, end, "", &mut counters, &mut targets, &mut refs);
            }
            r"\begin" => {
                let Some((name, next)) = group(tex, end) else { continue };
                skip = next;
                if name == "document" {
                    in_document = true;
                    continue;
                }
                if !in_document {
                    continue;
                }
                let base = name.trim_end_matches('*');
                if matches!(base, "equation" | "align" | "alignat" | "flalign" | "gather" |
                    "multline" | "eqnarray" | "displaymath")
                {
                    let start = if base == "alignat" { group(tex, next).map_or(next, |(_, next)| next) } else { next };
                    skip = equation(tex, start, name, &mut counters, &mut targets, &mut refs);
                    continue;
                }
                environments.push((name, current.take()));
                if let Some(Some(counter)) = counters.theorems.get(name).or_else(|| {
                    (!name.ends_with('*')).then(|| counters.theorems.get(base)).flatten()
                }).cloned() {
                    current = Some(targets.len());
                    targets.push(Target { offset: token.start, number: counters.step(&counter), ..Target::default() });
                } else if name == "subequations" {
                    if let Some(counter) = counters.values.get_mut("equation") {
                        counter.value = None;
                    }
                }
            }
            r"\end" => {
                if let Some((name, next)) = group(tex, end) {
                    skip = next;
                    if name == "document" {
                        break;
                    }
                    if environments.last().is_some_and(|(opened, _)| *opened == name) {
                        current = environments.pop().and_then(|(_, label)| label);
                    }
                }
            }
            _ if !in_document => {}
            r"\appendix" => {
                counters.appendix();
                current = None;
            }
            r"\caption" | r"\item" | r"\footnote" | r"\bibitem" => current = None,
            r"\label" => {
                if let Some((key, next)) = group(tex, end) {
                    skip = next;
                    if let Some(index) = current {
                        targets[index].labels.push(key.trim());
                    }
                }
            }
            r"\ref" | r"\eqref" | r"\Cref" | r"\cref" | r"\autoref" => {
                if let Some((keys, next)) = group(tex, starred(tex, end)) {
                    skip = next;
                    refs.push((token.start, command, keys));
                }
            }
            _ if HEADINGS.contains(&command.trim_start_matches('\\')) => {
                let heading = &command[1..];
                let star = starred(tex, end);
                if let Some((_, next)) = group(tex, optional(tex, star)) {
                    // Leave the title visible to the scan so it can resolve inline references.
                    skip = optional(tex, star).min(next);
                    current = None;
                    if star == end && counters.numbered_heading(heading) {
                        current = Some(targets.len());
                        targets.push(Target { offset: token.start, number: counters.step(heading), ..Target::default() });
                    }
                }
            }
            _ => {}
        }
    }

    let mut label_owners = HashMap::new();
    for target in &targets {
        for &key in &target.labels {
            let owner = label_owners.entry(key).or_insert(Some(target.offset));
            if *owner != Some(target.offset) {
                *owner = None;
            }
        }
    }
    let is_ambiguous = |key: &str| label_owners.get(key) == Some(&None);
    let mut source_labels = Labels::new();
    for target in targets {
        let number = if let Some(aux) = aux {
            if target.labels.is_empty() {
                target.number.filter(|_| !aux.stale && !target.tag)
            } else {
                let resolved: Vec<_> = target.labels.iter().map(|key| {
                    if is_ambiguous(key) { None } else { aux.labels.get(*key).and_then(Option::as_ref) }
                }).collect();
                resolved.first().copied().flatten()
                    .filter(|first| resolved.iter().all(|number| *number == Some(*first))).cloned()
            }
        } else {
            for key in target.labels {
                insert_label(&mut source_labels, key, target.number.clone());
            }
            target.number
        };
        if let Some(number) = number.filter(|number| literal(number).is_some() && (!target.tag || aux.is_some())) {
            output.insert(target.offset, number);
        }
    }
    let labels = aux.map_or(&source_labels, |aux| &aux.labels);
    for (offset, command, keys) in refs {
        let mut known = false;
        let rendered: Vec<_> = keys.split(',').map(str::trim).map(|key| {
            match labels.get(key).filter(|_| !is_ambiguous(key)).and_then(Option::as_ref) {
                Some(number) => {
                    known = true;
                    if command == r"\eqref" { format!("({number})") } else { number.clone() }
                }
                None => format!("[{key}]"),
            }
        }).collect();
        if known && rendered.iter().map(String::len).sum::<usize>() <= 128 {
            output.insert(offset, rendered.join(", "));
        }
    }
    output
}

fn equation<'a>(
    tex: &'a str, start: usize, name: &str, counters: &mut Counters,
    targets: &mut Vec<Target<'a>>, refs: &mut References<'a>,
) -> usize {
    let base = name.trim_end_matches('*');
    let numbered = !base.is_empty() && base != "displaymath" && !name.ends_with('*');
    let rows = matches!(base, "align" | "alignat" | "flalign" | "gather" | "eqnarray");
    let mut row = Target::default();
    let mut row_start = start;
    let mut depth = 0_usize;
    let mut nesting = 0_usize;
    let mut suppressed = false;
    let mut skip = start;

    for mut token in tokens(&tex[start..]) {
        token.start += start;
        token.end += start;
        if token.start < skip {
            continue;
        }
        let command = &tex[token.clone()];
        let close = if name.is_empty() && command == r"\]" {
            Some(token.end)
        } else if command == r"\end" {
            group(tex, token.end).filter(|(end, _)| *end == name).map(|(_, next)| next)
        } else {
            None
        };
        let close = close.filter(|_| nesting == 0);
        if close.is_some() || (rows && command == r"\\" && depth == 0 && nesting == 0) {
            if whitespace(tex, row_start) < token.start {
                if !row.tag {
                    row.offset = token.start;
                    row.number = if numbered && !suppressed { counters.step("equation") } else { None };
                }
                if row.tag || numbered && !suppressed {
                    targets.push(std::mem::take(&mut row));
                }
            }
            if let Some(end) = close {
                return end;
            }
            row = Target::default();
            suppressed = false;
            skip = optional(tex, starred(tex, token.end));
            row_start = skip;
            continue;
        }
        match command {
            "{" => depth += 1,
            "}" => depth = depth.saturating_sub(1),
            r"\begin" | r"\end" => {
                if let Some((_, next)) = group(tex, token.end) {
                    skip = next;
                    nesting = if command == r"\begin" { nesting + 1 } else { nesting.saturating_sub(1) };
                }
            }
            r"\ref" | r"\eqref" | r"\Cref" | r"\cref" | r"\autoref" => {
                if let Some((keys, next)) = group(tex, starred(tex, token.end)) {
                    skip = next;
                    refs.push((token.start, command, keys));
                }
            }
            r"\notag" | r"\nonumber" if depth == 0 && nesting == 0 => {
                suppressed = base != "equation" || counters.amsmath;
            }
            r"\label" if depth == 0 => {
                if let Some((key, next)) = group(tex, token.end) {
                    skip = next;
                    row.labels.push(key.trim());
                }
            }
            r"\tag" if depth == 0 && nesting == 0 => {
                if let Some((number, next)) = group(tex, starred(tex, token.end)) {
                    skip = next;
                    row.tag = true;
                    row.offset = token.start;
                    row.number = literal(number).map(str::to_owned);
                }
            }
            _ => {}
        }
    }
    counters.reliable = false;
    tex.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEX: &str = r"
\documentclass{article}
\usepackage{amsmath,amsthm}
\newtheorem{theorem}{Theorem}[section]
\newtheorem{lemma}[theorem]{Lemma}
\newtheorem*{remark}{Remark}
\numberwithin{equation}{section}
\begin{document}
\section{First}\label{sec:first}
\begin{theorem}\label{thm:first} First. \end{theorem}
\begin{remark} Remark. \end{remark}
\begin{lemma}\label{lem:first} Second. \end{lemma}
\begin{align}
  x &= 1 \label{eq:first}\\
  y &= 2 \notag\\
  z &= 3 \tag{S}\label{eq:tag}\\
  w &= 4 \label{eq:second}
\end{align}
\appendix
\section*{Interlude}
\section{Appendix}\label{sec:last}
\begin{lemma}\label{lem:last} Third. \end{lemma}
\begin{equation*} a=0 \end{equation*}
\begin{equation} a=1 \label{eq:last}\end{equation}
\ref{sec:last} \Cref{thm:first,lem:first,lem:last}
\eqref{eq:first,eq:tag,eq:second,eq:last}
\ref{missing}
\end{document}
";

    fn at<'a>(numbers: &'a Numbers, tex: &str, pattern: &str) -> Option<&'a str> {
        numbers.get(&tex.find(pattern).unwrap()).map(String::as_str)
    }

    #[test]
    fn source_numbers_follow_shared_counters_rows_and_appendix() {
        let numbers = analyze(TEX, None);
        assert_eq!(at(&numbers, TEX, r"\section{First}"), Some("1"));
        assert_eq!(at(&numbers, TEX, r"\begin{theorem}"), Some("1.1"));
        assert_eq!(at(&numbers, TEX, r"\begin{remark}"), None);
        assert_eq!(at(&numbers, TEX, r"\begin{lemma}"), Some("1.2"));
        assert_eq!(at(&numbers, TEX, r"\section*"), None);
        assert_eq!(at(&numbers, TEX, r"\section{Appendix}"), Some("A"));
        assert_eq!(at(&numbers, TEX, r"\ref{sec:last}"), Some("A"));
        assert_eq!(at(&numbers, TEX, r"\Cref"), Some("1.1, 1.2, A.1"));
        assert_eq!(at(&numbers, TEX, r"\eqref"), Some("(1.1), (S), (1.2), (A.1)"));
        assert_eq!(at(&numbers, TEX, r"\ref{missing}"), None);
    }

    #[test]
    fn projects_traversal_numbers_after_an_included_file() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("main.tex");
        std::fs::write(&root, r"
\documentclass{article}
\newtheorem{theorem}{Theorem}[section]
\begin{document}
\section{First}
\input{first}
\begin{theorem} Second. \end{theorem}
\end{document}
").unwrap();
        std::fs::write(directory.path().join("first.tex"), r"
\begin{theorem} First. \end{theorem}
").unwrap();

        let scan = tojihimo::tex::scan_tex_with_options(
            &root, "numbering", &tojihimo::tex::ScanOptions { base: Some(directory.path().to_owned()) },
        );
        assert!(scan.clean, "{:?}", scan.diagnostics);
        let numbering = Numbering::collect(&scan.snapshot, None);
        let theorems: Vec<_> = scan.snapshot.units.iter()
            .filter(|unit| unit.kind == tojihimo::UnitKind::Theorem)
            .map(|unit| numbering.for_card(&unit.spans)).collect();
        assert_eq!(theorems, [
            vec![(0, "1.1".to_owned())],
            vec![(0, "1.2".to_owned())],
        ]);
    }

    #[test]
    fn build_labels_take_precedence_and_source_changes_mark_them_stale() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path().join("main.tex");
        let build = repo.path().join("build");
        std::fs::create_dir(&build).unwrap();
        std::fs::write(build.join("main.aux"), r"\relax
\@input{chapter.aux}
\newlabel{sec:last}{{D}{2}{Appendix}{appendix.D}{}}
\newlabel{sec:last@cref}{{[appendix][4][]D}{[1][2][]2}}
").unwrap();
        std::fs::write(build.join("chapter.aux"), r"\relax
\newlabel{thm:first}{{8.1}{1}}
\newlabel{eq:tag}{{{Old}}{2}}
\newlabel{eq:last}{{D.9}{2}}
").unwrap();

        let aux = Aux::load(&root, None, repo.path(), None, |_| {}).unwrap();
        assert!(!aux.stale);
        let numbers = analyze(TEX, Some(&aux));
        assert_eq!(at(&numbers, TEX, r"\begin{theorem}"), Some("8.1"));
        assert_eq!(at(&numbers, TEX, r"\begin{lemma}"), None);
        assert_eq!(at(&numbers, TEX, r"\tag"), Some("Old"));
        assert_eq!(at(&numbers, TEX, r"\section{Appendix}"), Some("D"));
        assert_eq!(at(&numbers, TEX, r"\eqref"), Some("[eq:first], (Old), [eq:second], (D.9)"));

        let latest = SystemTime::now() + std::time::Duration::from_secs(60);
        let aux = Aux::load(&root, None, repo.path(), Some(latest), |_| {}).unwrap();
        assert!(aux.stale);
        assert_eq!(analyze(TEX, Some(&aux)), numbers);
    }

    #[test]
    fn japanese_multifile_numbers_use_a_completed_build_after_a_partial_rebuild() {
        use std::{fs, time::Duration};

        let repo = tempfile::tempdir().unwrap();
        let root = repo.path().join("main.tex");
        let tex = r"\documentclass{jsarticle}
\newtheorem{theorem}{定理}[section]
\newtheorem{proposition}[theorem]{命題}
\begin{document}
\input{first}
\include{second}
\end{document}
";
        let second = r"\section{第二節}\label{sec:second}
\subsection{補助結果}\label{sec:aux}
\begin{theorem}\label{thm:second} 合成の定理。 \end{theorem}
\begin{proposition}\label{prop:second} 合成の命題。 \end{proposition}
";
        fs::write(&root, tex).unwrap();
        fs::write(repo.path().join("first.tex"), r"\section{導入}\label{sec:first}").unwrap();
        fs::write(repo.path().join("second.tex"), second).unwrap();
        let scan_options = tojihimo::tex::ScanOptions { base: Some(repo.path().to_owned()) };
        let scan = tojihimo::tex::scan_tex_with_options(&root, "numbering", &scan_options);
        assert!(scan.clean, "{:?}", scan.diagnostics);
        let numbers = |aux: &Aux| {
            let numbering = Numbering::collect(&scan.snapshot, Some(aux));
            scan.snapshot.units.iter().flat_map(|unit| numbering.for_card(&unit.spans))
                .map(|(_, number)| number).collect::<Vec<_>>()
        };

        let old_aux = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        let old_pdf = old_aux + Duration::from_secs(1);
        let new_source = old_pdf + Duration::from_secs(1);
        let partial_aux = new_source + Duration::from_secs(1);
        let write = |path: &Path, text: &str, time| {
            fs::write(path, text).unwrap();
            fs::File::open(path).unwrap().set_modified(time).unwrap();
        };
        let main_aux = "\\newlabel{sec:first}{{1}{1}}\n\\@input{second.aux}\n";
        let second_aux = r"\newlabel{sec:second}{{2}{2}}
\newlabel{sec:aux}{{2.1}{2}}
\newlabel{thm:second}{{2.1}{2}}
\newlabel{prop:second}{{2.2}{2}}
";
        write(&root.with_extension("aux"), main_aux, old_aux);
        write(&repo.path().join("second.aux"), second_aux, old_aux);
        write(&root.with_extension("pdf"), "", old_pdf);

        let build = repo.path().join("build");
        fs::create_dir(&build).unwrap();
        write(&build.join("main.aux"), main_aux, partial_aux);
        write(&build.join("second.aux"), r"\relax", partial_aux);
        write(&build.join("main.pdf"), "", old_pdf);
        let load = |source| Aux::load(&root, None, repo.path(), Some(source), |_| {}).unwrap();

        write(&build.join("main.aux"), r"\newlabel{sec:first}{{99}{1}}", old_aux);
        write(&root.with_extension("aux"), main_aux, partial_aux);
        write(&repo.path().join("second.aux"), second_aux, partial_aux);
        write(&root.with_extension("pdf"), "", partial_aux);
        let aux = load(new_source);
        assert!(!aux.stale);
        assert_eq!(numbers(&aux), ["1", "2", "2.1", "2.1", "2.2"]);

        write(&root.with_extension("aux"), main_aux, old_aux);
        write(&repo.path().join("second.aux"), second_aux, old_aux);
        write(&root.with_extension("pdf"), "", old_pdf);
        write(&build.join("main.aux"), main_aux, partial_aux);
        let aux = load(new_source);
        assert!(aux.stale);
        assert_eq!(numbers(&aux), ["1", "2", "2.1", "2.1", "2.2"]);

        fs::remove_file(root.with_extension("aux")).unwrap();
        let aux = load(new_source);
        assert!(aux.stale && aux.incomplete);
        assert_eq!(numbers(&aux), ["1", "2", "2.1", "2.1", "2.2"]);

        write(&build.join("second.aux"), second_aux, partial_aux);
        write(&build.join("main.pdf"), "", partial_aux + Duration::from_secs(1));
        let aux = load(new_source);
        assert!(!aux.stale);
        assert_eq!(numbers(&aux), ["1", "2", "2.1", "2.1", "2.2"]);
    }

    #[test]
    fn jsarticle_appendix_uses_the_class_numbering_without_a_build() {
        let body = r"
\newtheorem{theorem}{定理}[section]
\begin{document}
\section{本文}
\appendix
\section{付録の見出し}\label{sec:appendix}
\subsection{補助結果}\label{sec:aux}
\begin{theorem}\label{thm:appendix} 合成の定理。 \end{theorem}
\ref{sec:appendix} \ref{sec:aux}
\end{document}
";
        for (options, section, theorem) in [
            ("uplatex", "付録A", "付録A.1"),
            ("uplatex, english", "A", "A.1"),
        ] {
            let tex = format!(r"\documentclass[{options}]{{jsarticle}}{body}");
            let numbers = analyze(&tex, None);
            assert_eq!(at(&numbers, &tex, r"\section{付録の見出し}"), Some(section));
            assert_eq!(at(&numbers, &tex, r"\subsection"), Some("A.1"));
            assert_eq!(at(&numbers, &tex, r"\begin{theorem}"), Some(theorem));
            assert_eq!(at(&numbers, &tex, r"\ref{sec:appendix}"), Some(section));
            assert_eq!(at(&numbers, &tex, r"\ref{sec:aux}"), Some("A.1"));
        }
        let tex = format!(r"\documentclass{{jsarticle}}\renewcommand{{\appendixname}}{{Annex }}{body}");
        let numbers = analyze(&tex, None);
        assert_eq!(at(&numbers, &tex, r"\section{付録の見出し}"), None);
    }

    #[test]
    fn literal_appendix_counter_override_uses_a_bare_prefix() {
        let tex = r"\documentclass{jsarticle}
\newtheorem{result}{結果}[section]
\begin{document}
\section{本文}
\begin{result} 本文の結果。 \end{result}
\appendix
\renewcommand{\theresult}{\Alph{section}.\arabic{result}}
\section{付録の見出し}
\begin{result}\label{result:example} 付録の結果。 \end{result}
\ref{result:example}
\end{document}
";
        let numbers = analyze(tex, None);
        assert_eq!(at(&numbers, tex, r"\begin{result} 本文"), Some("1.1"));
        assert_eq!(at(&numbers, tex, r"\section{付録の見出し}"), Some("付録A"));
        assert_eq!(at(&numbers, tex, r"\begin{result}\label"), Some("A.1"));
        assert_eq!(at(&numbers, tex, r"\ref{result:example}"), Some("A.1"));
    }

    #[test]
    fn duplicate_source_labels_do_not_reuse_a_compiled_number() {
        let tex = r"\documentclass{article}
\begin{document}
\section{導入}\label{sec:first}\label{sec:first}
\section{第二節}\label{sec:duplicate}
\subsection{補助結果}\label{sec:duplicate}
\ref{sec:first} \ref{sec:duplicate}
\end{document}
";
        let aux = Aux {
            labels: [
                ("sec:first".into(), Some("1".into())),
                ("sec:duplicate".into(), Some("2".into())),
            ].into(),
            stale: true,
            incomplete: false,
        };
        let numbers = analyze(tex, Some(&aux));
        assert_eq!(at(&numbers, tex, r"\section{導入}"), Some("1"));
        assert_eq!(at(&numbers, tex, r"\ref{sec:first}"), Some("1"));
        assert_eq!(at(&numbers, tex, r"\section{第二節}"), None);
        assert_eq!(at(&numbers, tex, r"\subsection"), None);
        assert_eq!(at(&numbers, tex, r"\ref{sec:duplicate}"), None);
    }

    #[test]
    fn uncertain_values_are_omitted() {
        let tex = r"
\documentclass{article}
\newtheorem{theorem}{Theorem}
\renewcommand{\theequation}{\arabic{equation}a}
\begin{document}
\section{First}\label{sec:first}
\begin{equation} x=1 \label{eq:custom}\end{equation}
\iftrue
  \begin{theorem}\label{thm:custom} Example. \end{theorem}
\fi
\ref{sec:first} \eqref{eq:custom} \Cref{thm:custom}
\end{document}
";
        let numbers = analyze(tex, None);
        assert_eq!(at(&numbers, tex, r"\section"), Some("1"));
        assert_eq!(at(&numbers, tex, r"\ref"), Some("1"));
        assert_eq!(at(&numbers, tex, r"\end{equation}"), None);
        assert_eq!(at(&numbers, tex, r"\eqref"), None);
        assert_eq!(at(&numbers, tex, r"\begin{theorem}"), None);
        assert_eq!(at(&numbers, tex, r"\Cref"), None);
    }
}
