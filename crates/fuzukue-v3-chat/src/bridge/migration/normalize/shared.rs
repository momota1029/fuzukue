//! Exact intersection of declarations in multiple document drivers.
//! A draft of a shared section must not inherit any driver's label numbers.
use super::*;

impl Document {
    pub(super) fn language_pair<'s>(
        &self,
        cmd: &str,
        t: &'s str,
    ) -> Option<(&'s str, &'s str, &'s str)> {
        if !self.alternatives.contains(cmd) || self.inline_definitions.contains(cmd) {
            return None;
        }
        let (first, tail) = group(t)?;
        let (second, rest) = group(tail)?;
        if [first, second]
            .iter()
            .any(|p| p.contains("\n\n") || p.contains(r"\begin{"))
        {
            return None;
        }
        Some((first, second, rest))
    }
}

#[derive(Default)]
pub(in super::super) struct Common {
    declarations: BTreeMap<String, String>,
    theorem_styles: BTreeMap<String, String>,
    order: Vec<String>,
    switches: BTreeMap<String, Option<bool>>,
    class: Option<String>,
    ignored: BTreeSet<String>,
}

impl Common {
    fn keep(&mut self, name: &str, value: &str, provide: bool) {
        if self.ignored.contains(name) || name.len() > 320 {
            return;
        }
        let value = value.trim();
        if let Some(earlier) = self.declarations.get(name) {
            if earlier != value && !provide {
                self.ignored.insert(name.to_owned());
                self.declarations.remove(name);
            }
        } else if self.order.len() < 4096 {
            self.declarations.insert(name.to_owned(), value.to_owned());
            self.order.push(name.to_owned());
        }
    }

    pub fn read(mut source: &str) -> Self {
        let mut common = Self::default();
        let mut setters = BTreeMap::new();
        let mut theorem_style = "plain";
        while let Some(at) = source.find(['\\', '{', '%']) {
            source = &source[at..];
            if let Some(tail) = opaque(source) {
                source = tail;
                continue;
            }
            if source.starts_with('{') {
                let Some((_, rest)) = group(source) else {
                    break;
                };
                source = rest;
                continue;
            }
            let Some((cmd, t)) = command(source) else {
                break;
            };
            if let Some(decl) = declaration(source) {
                let name = decl.name;
                if decl.count <= 9
                    && name.len() <= 96
                    && name.bytes().all(|v| v.is_ascii_alphabetic())
                {
                    common.keep(
                        name,
                        &source[..source.len() - decl.tail.len()],
                        cmd == "providecommand",
                    );
                    if let Some((key, count)) = style_setter(source) {
                        setters.insert(key, count);
                    }
                }
                source = decl.tail;
                continue;
            }
            if cmd == "documentclass" {
                if let Some((_, tail)) = group(skip_option(t)) {
                    common.class = Some(source[..source.len() - tail.len()].to_owned());
                    source = tail;
                    continue;
                }
            }
            if cmd == "begin" {
                if let Some((env, tail)) = group(t) {
                    if env != "document" {
                        let Some((_, after)) = environments::parts(tail, env) else {
                            break;
                        };
                        source = after;
                    } else {
                        source = tail;
                    }
                    continue;
                }
            }
            if cmd == "newif" {
                if let Some((flag, rest)) = command(t.trim_start()) {
                    if let Some(name) = flag.strip_prefix("if").filter(|name| {
                        !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphabetic())
                    }) {
                        common.switches.insert(name.to_owned(), Some(false));
                    }
                    source = rest;
                    continue;
                }
            }
            if let Some(value) = cmd
                .strip_suffix("true")
                .or_else(|| cmd.strip_suffix("false"))
                .and_then(|name| common.switches.get_mut(name))
            {
                *value = Some(cmd.ends_with("true"));
            }
            if cmd == "usepackage" {
                if let Some((packages, after)) = group(skip_option(t)) {
                    let opts = option(t).map_or("", |v| v.0.trim());
                    // The language has its own switch. A common package
                    // still supplies the same theme in both editions.
                    let value = if matches!(opts, "en" | "ja") {
                        format!("\\usepackage{{{packages}}}")
                    } else {
                        source[..source.len() - after.len()].to_owned()
                    };
                    common.keep(&format!("package:{packages}"), &value, false);
                    source = after;
                    continue;
                }
            }
            if cmd == "theoremstyle" {
                if let Some((value, after)) = group(t) {
                    theorem_style = value.trim();
                    source = after;
                    continue;
                }
            }
            if let Some((name, after)) = setting(source, cmd, t, setters.get(cmd).copied()) {
                // The same declaration can follow different style switches
                // in two drivers. Preserve the counter even if the faces differ.
                if cmd == "newtheorem" && theorem_style != "plain" {
                    common
                        .theorem_styles
                        .insert(name.clone(), theorem_style.into());
                }
                common.keep(&name, &source[..source.len() - after.len()], false);
                source = after;
                continue;
            }
            // Do not collect only one side of an unresolved conditional.
            if cmd.starts_with("if") {
                let flags = common
                    .switches
                    .iter()
                    .map(|(name, _)| (name.clone(), false))
                    .collect();
                if let Some((_, _, rest)) = branch(t, &flags) {
                    source = rest;
                    continue;
                }
            }
            source = t;
        }
        common
    }

    pub fn intersect(&mut self, source: &str) {
        let other = Self::read(source);
        if self.class != other.class {
            self.class = None;
        }
        self.declarations
            .retain(|k, v| other.declarations.get(k) == Some(v));
        self.theorem_styles
            .retain(|k, v| other.theorem_styles.get(k) == Some(v));
        self.switches.retain(|k, v| {
            let Some(value) = other.switches.get(k) else {
                return false;
            };
            if value != v {
                *v = None;
            }
            true
        });
    }

    // A two-way selector has an editable, lossless representation even
    // when the drivers request different languages. Other ambiguous
    // conditions remain unsupported.
    pub fn source(mut self) -> (String, BTreeSet<String>) {
        let mut choices = BTreeSet::new();
        let mut out = String::new();
        for (name, value) in &self.switches {
            if let Some(active) = value {
                out.push_str(&format!("\\newif\\if{name}\\{name}{active}\n"));
            }
        }
        let mut active = "plain";
        for name in self.order {
            let Some(text) = self.declarations.remove(&name) else {
                continue;
            };
            if name.starts_with("newtheorem:") {
                let style = self
                    .theorem_styles
                    .get(&name)
                    .map_or("plain", String::as_str);
                if style != active {
                    out.push_str(&format!("\\theoremstyle{{{style}}}\n"));
                    active = style;
                }
            }
            if let Some(d) = declaration(&text) {
                let short = d.body.split_whitespace().collect::<String>();
                if d.count == 2
                    && d.default.is_none()
                    && command(&short).is_some_and(|(op, branches)| {
                        matches!(
                            op.strip_prefix("if").and_then(|key| self.switches.get(key)),
                            Some(None)
                        ) && matches!(branches, r"#2\else#1\fi" | r"#1\else#2\fi")
                    })
                {
                    choices.insert(name.clone());
                    out.push_str(&format!("\\newcommand{{\\{name}}}[2]{{#1}}\n"));
                    continue;
                }
            }
            out.push_str(&text);
            out.push('\n');
        }
        if let Some(class) = self.class {
            out.insert_str(0, &format!("{class}\n"));
        }
        (out, choices)
    }
}

// Layout declarations, literal style tables and named operators may also
// live in the common prelude. Omit a conflicting assignment altogether.
fn setting<'a>(
    s: &'a str,
    cmd: &str,
    tail: &'a str,
    setter: Option<usize>,
) -> Option<(String, &'a str)> {
    let t = tail.strip_prefix('*').unwrap_or(tail);
    let key = match cmd {
        "geometry" | "setbeamersize" | "setmainfont" | "setsansfont" | "setmonofont"
        | "setmathfont" => format!("{cmd}:"),
        "colorlet" | "definecolor" => format!("color:{}", group(t)?.0),
        "newtcolorbox" | "renewtcolorbox" => format!("tcolorbox:{}", group(t)?.0),
        "setbeamercolor" | "setbeamerfont" | "setbeamertemplate" | "setlength" | "newtheorem"
        | "newtheoremstyle" | "newenvironment" | "numberwithin" | "counterwithin"
        | "newaliascnt" | "aliascntresetthe" | "crefname" | "Crefname" => {
            format!("{cmd}:{}", group(t)?.0)
        }
        "DeclareMathOperator" => arg(t)?.0.strip_prefix('\\')?.to_owned(),
        "def" | "gdef" => command(t.trim_start())?.0.to_owned(),
        _ => {
            let n = setter?;
            let (key, mut after) = group(t)?;
            for _ in 1..n {
                after = group(after)?.1;
            }
            return Some((format!("setter:{cmd}:{key}"), after));
        }
    };
    Some((key, style_declaration(s)?))
}

#[test]
fn common_theorems_retain_agreed_styles_and_independent_counters() {
    let text = r"\newtheoremstyle{jp}{.6em}{.6em}{\normalfont}{}{\bfseries}{．}{.5em}{}
        \theoremstyle{jp}\newtheorem{thm}{定理}
        \theoremstyle{remark}\newtheorem{lemma}[thm]{補題}
        \theoremstyle{jp}\newtheorem{ex}[thm]{例}";
    let mut common = Common::read(text);
    common.intersect(&text.replace("{remark}", "{definition}"));
    let s = common.source().0;
    assert!(s.contains(r"\newtheoremstyle{jp}"), "{s}");
    assert_eq!(s.matches(r"\theoremstyle{jp}").count(), 2, "{s}");
    assert!(
        s.contains("\\theoremstyle{plain}\n\\newtheorem{lemma}[thm]{補題}"),
        "{s}"
    );
}
