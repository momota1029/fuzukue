//! Beamer uses LaTeX's list lengths at the time the list opens. A size
//! change inside an item does not redefine its parent's itemsep or topsep.
use super::{command, font, group, layout::points, opaque, Document};
const PT: f64 = 72. / 72.27;

fn length(value: &str, em: f64) -> Option<i32> {
    let text = value.split_whitespace().next()?;
    let bp = if let Some(s) = text.strip_suffix("em") {
        s.parse::<f64>().ok()? * em * PT
    } else if let Some(s) = text.strip_suffix("ex") {
        s.parse::<f64>().ok()? * em * 0.5 * PT
    } else {
        points(text)?
    };
    (bp.abs() <= 64.).then(|| (bp * 1000.).round() as i32)
}

fn assign(tail: &str, add: bool, key: &str, em: f64, old: &mut i32) -> bool {
    let Some((name, t)) = group(tail) else {
        return false;
    };
    if name.trim() != key {
        return false;
    }
    let Some(v) = group(t).and_then(|p| length(p.0, em)) else {
        return false;
    };
    let value = if add { *old + v } else { v };
    if value.abs() > 64000 {
        return false;
    }
    *old = value;
    true
}

pub(super) fn preamble(mut text: &str, normal: usize) -> i32 {
    let mut skip = 0;
    let em = if normal == 11 { 10.95 } else { 10. };
    // Ignore assignments inside macro and template definitions.
    while let Some(at) = text.find(['\\', '%', '{']) {
        let s = &text[at..];
        if let Some(t) = opaque(s) {
            text = t;
        } else if s.starts_with('{') {
            let Some((_, t)) = group(s) else { break };
            text = t;
        } else if let Some((cmd, t)) = command(s) {
            if matches!(cmd, "setlength" | "addtolength") {
                assign(t, cmd == "addtolength", r"\parskip", em, &mut skip);
            }
            text = t;
        } else {
            text = &s[1..]
        }
    }
    skip
}

#[derive(Clone, Copy, Default)]
struct List {
    top: i32,
    parse: i32,
    item: i32,
}

#[derive(Clone, Copy, Default)]
struct Context {
    font: &'static str,
    list: List,
    shrink: List,
    parskip: i32,
}
#[derive(Default)]
pub(super) struct Spacing {
    normal: usize,
    active: Context,
    outer: Vec<Context>,
}

impl Spacing {
    pub(super) fn new(normal: usize, parskip: i32) -> Self {
        Self {
            normal,
            active: Context {
                font: "normalsize",
                parskip,
                ..Default::default()
            },
            outer: Vec::new(),
        }
    }
    pub(super) fn em(&self) -> f64 {
        self.em_for(self.active.font)
    }
    pub(super) fn em_for(&self, name: &str) -> f64 {
        match name {
            "normalsize" if self.normal == 11 => 10.95,
            "normalsize" => 10.,
            "small" => self.normal as f64 - 1.,
            "footnotesize" => self.normal as f64 - 2.,
            "scriptsize" => self.normal as f64 - 3.,
            "tiny" => self.normal as f64 - 5.,
            "Large" => 14.4,
            "LARGE" => 17.28,
            "huge" => 20.74,
            "Huge" => 24.88,
            name => f64::from(font(name).unwrap_or(10)),
        }
    }
    pub(super) fn select(&mut self, name: &str) {
        if let Some(size) = [
            "tiny",
            "scriptsize",
            "footnotesize",
            "small",
            "normalsize",
            "large",
            "Large",
            "LARGE",
            "huge",
            "Huge",
        ]
        .into_iter()
        .find(|&s| s == name)
        {
            self.active.font = size;
        }
    }
    fn enter(&mut self) {
        let (top, parse, item) = if !self.outer.is_empty() {
            (2., 0., 0.)
        } else {
            match (self.normal, self.active.font) {
                (11, "small") => (6., 3., 3.),
                (10, "small") | (11, "footnotesize") => (4., 2., 2.),
                (10, "footnotesize") => (3., 2., 2.),
                _ => (3., 0., 3.),
            }
        };
        self.outer.push(self.active);
        let bp = |v: f64| (v * 1000. * PT).round() as i32;
        self.active.list = List {
            top: bp(top),
            parse: bp(parse),
            item: bp(item),
        };
        // size10/11.clo and beamerbaselocalstructure.sty also give
        // these glues a finite negative component for crowded frames.
        self.active.shrink = if self.outer.len() > 1 {
            List {
                top: bp(2.),
                ..Default::default()
            }
        } else if parse > 0. {
            List {
                top: bp(2.),
                parse: bp(1.),
                item: bp(1.),
            }
        } else {
            List {
                top: bp(2.5),
                parse: 0,
                item: bp(3.),
            }
        };
        match self.outer.len() {
            1 => (),
            2 => self.active.font = "small",
            _ => self.active.font = "footnotesize",
        }
    }

    fn values(&self, get: fn(Context) -> List) -> [i32; 3] {
        let depth = self.outer.len();
        let list = get(self.active);
        let before = list.top
            + if depth > 1 {
                get(self.outer[depth - 1]).parse
            } else {
                0
            };
        let between = list.parse + list.item;
        let after = if depth > 1 {
            get(self.outer[1]).top
        } else {
            list.top
        };
        [before, between, after]
    }
    fn options(&self) -> String {
        use super::theme::native::tex_points;
        let mut options = Vec::new();
        let depth = self.outer.len();
        if depth != 1 {
            options.push(format!("depth = {depth}"));
        }
        let [before, between, after] = self.values(|c| c.list);
        let [tight_before, tight_between, tight_after] = self.values(|c| c.shrink);
        for (name, n, default) in [
            ("paragraph", self.active.parskip, 0),
            ("before", before, 2989),
            ("between", between, 2989),
            ("after", after, 2989),
            ("tight_before", tight_before, 2491),
            ("tight_between", tight_between, 2989),
            ("tight_after", tight_after, 2491),
        ] {
            if n != default {
                options.push(format!("{name} = {}", tex_points(n)));
            }
        }
        options.join(", ")
    }
    fn native(&self, numbered: bool) -> String {
        let kind = if numbered { "enumerate" } else { "itemize" };
        if self.outer.len() == 1 {
            let spacing = match self.active.font {
                "small" => "(spacing = small_list)",
                "footnotesize" => "(spacing = footnote_list)",
                _ => "",
            };
            return format!(r"\{kind}{spacing}{{");
        }
        let opts = self.options();
        if opts.is_empty() {
            format!(r"\{kind}{{")
        } else {
            format!(r"\{kind}(spacing = list_spacing({opts})){{")
        }
    }
    fn apply(&self) -> String {
        if self.outer.is_empty() {
            return format!(
                r"\parskip({})",
                super::theme::native::tex_points(self.active.parskip)
            );
        }
        let opts = self.options();
        if opts.is_empty() {
            r"\default_list_spacing()".into()
        } else {
            format!(r"\list_spacing({opts})")
        }
    }
}

impl Document {
    pub(super) fn slide_list(&mut self, open: bool) {
        if self.layout.screen.classic || self.talkstyle && self.layout.theme.is_some() {
            if !open {
                self.emit("}");
            } else if self.slide_lists.last().is_some_and(Option::is_some) {
                self.emit(r"\enumerate{");
            } else {
                self.emit(r"\itemize{");
            }
            self.paragraph();
            return;
        }
        if !self.layout.theme.as_ref().is_some_and(|t| t.precise()) {
            return;
        }
        let depth = self.slide_spacing.outer.len();
        if depth >= 24 && open || !open && self.slide_lists.len() >= 24 {
            return;
        }
        let old = self.slide_spacing.active.font;
        if open {
            self.slide_spacing.enter();
        } else if let Some(previous) = self.slide_spacing.outer.pop() {
            self.slide_spacing.active = previous;
        } else {
            return;
        }
        let new = self.slide_spacing.active.font;
        if old != new {
            self.text.push_str(&format!("\\{new} "));
        }
        if open {
            self.emit(
                self.slide_spacing
                    .native(self.slide_lists.last().is_some_and(Option::is_some)),
            );
        } else {
            self.emit("}");
        }
        self.paragraph();
    }

    pub(super) fn slide_length<'a>(&mut self, tail: &'a str, add: bool) -> Option<&'a str> {
        let (key, rest) = group(tail)?;
        let (value, after) = group(rest)?;
        let state = &mut self.slide_spacing;
        let em = state.em();
        let list = &mut state.active.list;
        let target = match key.trim() {
            r"\parskip" => &mut state.active.parskip,
            r"\itemsep" if !state.outer.is_empty() => &mut list.item,
            r"\topsep" if !state.outer.is_empty() => &mut list.top,
            r"\parsep" if !state.outer.is_empty() => &mut list.parse,
            _ => return None,
        };
        if !assign(tail, add, key.trim(), em, target) {
            return None;
        }
        let flex = &mut state.active.shrink;
        let shrink = match key.trim() {
            r"\itemsep" => Some(&mut flex.item),
            r"\topsep" => Some(&mut flex.top),
            r"\parsep" => Some(&mut flex.parse),
            _ => None,
        };
        if let Some(v) = shrink {
            let amount = value
                .split_once("minus")
                .and_then(|p| length(p.1, em))
                .unwrap_or(0);
            *v = (if add { *v + amount } else { amount }).clamp(0, 64000);
        }
        self.paragraph();
        self.emit(self.slide_spacing.apply());
        self.paragraph();
        Some(after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn list_parameters_stay_in_their_own_scope() {
        let gap = preamble(
            r"\setlength{\parskip}{.2em}\newcommand{\reset}{\setlength{\parskip}{0pt}}",
            11,
        );
        assert_eq!(gap, 2182);
        let mut spacing = Spacing::new(11, gap);
        spacing.select("small");
        spacing.enter();
        assert_eq!(spacing.active.list.top, 5978);
        assert_eq!(spacing.active.list.parse, 2989);
        spacing.enter();
        assert_eq!(spacing.active.list.top, 1993);
        assert_eq!(spacing.active.list.parse, 0);
        assert_eq!(spacing.outer[1].list.top, 5978);
    }
}
