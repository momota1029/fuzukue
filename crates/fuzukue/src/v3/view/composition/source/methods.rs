use super::{Document, Kind};
const TEX: &str = r#""tex""#;
const NATIVE: &str = r#""yumark""#;
const AUTO: &str = r#""auto""#;
const ENGINES: &[&str] = &[TEX, NATIVE];
const OVERRIDES: &[&str] = &[AUTO, TEX, NATIVE];
const DICTIONARIES: &[&str] = &[AUTO, NATIVE, TEX, r#""ams""#];
const OVERFLOW: &[&str] = &[AUTO, TEX, r#""reflow""#];
const FLAG: &[&str] = &["false", "true"];

pub(in super::super) struct Method {
    pub key: &'static str,
    pub options: &'static [&'static str],
    default: &'static str,
    original: Option<&'static str>,
    value: Option<&'static str>,
}

impl Method {
    pub fn active(&self) -> Option<&'static str> {
        self.value
            .map(|v| if v.is_empty() { self.default } else { v })
    }
    pub fn explicit(&self) -> bool {
        self.value.is_some_and(|v| !v.is_empty())
    }
    pub fn changed(&self) -> bool {
        self.original != self.value
    }
    pub fn choose(&mut self, value: &'static str) {
        if self.value.is_some() && self.options.contains(&value) && self.active() != Some(value) {
            self.value = Some(if value == self.default && self.original != Some(value) {
                ""
            } else {
                value
            });
        }
    }
    pub fn clear(&mut self) {
        if self.value.is_some() {
            self.value = Some("")
        }
    }
    pub(super) fn replacement(&self) -> Option<&'static str> {
        self.value.filter(|_| self.changed())
    }
}

impl Document<'_> {
    pub fn methods(&self) -> Vec<Method> {
        let mut rows = Vec::new();
        let mut add =
            |key: &'static str, default: &'static str, options: &'static [&'static str]| {
                let value = match self.args.get(key) {
                    Some(a) => options.iter().copied().find(|v| *v == a.raw),
                    None => Some(""),
                };
                rows.push(Method {
                    key,
                    options,
                    default,
                    original: value,
                    value,
                });
            };
        if self.kind != Kind::Japanese {
            add(
                "layout",
                if self.kind == Kind::Ams { TEX } else { NATIVE },
                ENGINES,
            );
            add("line_breaks", AUTO, OVERRIDES);
            add("page_breaks", AUTO, OVERRIDES);
        }
        add("display_breaks", AUTO, OVERRIDES);
        add("hyphen_patterns", AUTO, DICTIONARIES);
        add("overfull", AUTO, OVERFLOW);
        if self.kind == Kind::Grid {
            add("english", "false", FLAG);
        }
        if self.kind == Kind::Ams {
            add("ragged_bottom", "false", FLAG);
        }
        if self.kind != Kind::Japanese {
            add("lmodern", "false", FLAG);
        }
        rows
    }
}

pub(in super::super) fn engine(methods: &[Method], key: &str) -> Option<&'static str> {
    let active = |key: &str| methods.iter().find(|m| m.key == key)?.active();
    match match active(key)? {
        AUTO => active("layout")?,
        v => v,
    } {
        TEX => Some("TeX"),
        NATIVE => Some("Yumark"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn choose(methods: &mut [Method], key: &str, value: &'static str) {
        methods
            .iter_mut()
            .find(|m| m.key == key)
            .unwrap()
            .choose(value);
    }

    #[test]
    fn switch_the_default_independently_of_direct_overrides() {
        let doc = Document::read("amsart(manuscript::get())").unwrap();
        let mut methods = doc.methods();
        assert_eq!(engine(&methods, "line_breaks"), Some("TeX"));
        choose(&mut methods, "page_breaks", TEX);
        choose(&mut methods, "layout", NATIVE);
        assert_eq!(engine(&methods, "line_breaks"), Some("Yumark"));
        assert_eq!(engine(&methods, "page_breaks"), Some("TeX"));
        choose(&mut methods, "page_breaks", AUTO);
        assert_eq!(engine(&methods, "page_breaks"), Some("Yumark"));
        assert!(!methods
            .iter()
            .find(|m| m.key == "page_breaks")
            .unwrap()
            .changed());
        let controls = doc.numbers();
        let edit = doc
            .advanced_edit(
                &methods,
                controls
                    .iter()
                    .map(|n| (n, if n.key == "line" { "35" } else { "" }.into())),
            )
            .unwrap();
        let mut result = doc.head.to_string();
        result.replace_range(edit.bytes, &edit.text);
        assert_eq!(
            result,
            r#"amsart(layout="yumark", balance=line_balance(line=35), manuscript::get())"#
        );
    }

    #[test]
    fn clearing_choices_protects_expressions_and_unrelated_values() {
        let src = r#"article(layout=policy(), english=true, running="日本語", line_breaks="tex", manuscript::get())"#;
        let doc = Document::read(src).unwrap();
        let mut methods = doc.methods();
        assert_eq!(engine(&methods, "line_breaks"), Some("TeX"));
        choose(&mut methods, "layout", TEX);
        for m in &mut methods {
            m.clear()
        }
        assert_eq!(engine(&methods, "line_breaks"), None);
        let edit = doc.advanced_edit(&methods, []).unwrap();
        let mut result = src.to_owned();
        result.replace_range(edit.bytes, &edit.text);
        assert_eq!(
            result,
            r#"article(layout=policy(), running="日本語", manuscript::get())"#
        );
        let js = Document::read("jsarticle(manuscript::get())").unwrap();
        assert_eq!(
            js.methods().iter().map(|m| m.key).collect::<Vec<_>>(),
            ["display_breaks", "hyphen_patterns", "overfull"]
        );
    }

    #[test]
    fn display_breaks_and_patterns_are_independent_of_lines_and_pages() {
        for class in ["amsart", "article", "jsarticle"] {
            let src = format!(r#"{class}(manuscript::get())"#);
            let doc = Document::read(&src).unwrap();
            let mut methods = doc.methods();
            choose(&mut methods, "display_breaks", NATIVE);
            choose(&mut methods, "hyphen_patterns", r#""ams""#);
            let edit = doc.advanced_edit(&methods, []).unwrap();
            let mut result = src.clone();
            result.replace_range(edit.bytes, &edit.text);
            assert_eq!(
                result,
                format!(
                    r#"{class}(display_breaks="yumark", hyphen_patterns="ams", manuscript::get())"#
                )
            );
            let doc = Document::read(&result).unwrap();
            let mut methods = doc.methods();
            for method in &mut methods {
                method.clear();
            }
            let clear = doc.advanced_edit(&methods, []).unwrap();
            result.replace_range(clear.bytes, &clear.text);
            assert_eq!(result, src);
        }
        let src = r#"amsart(display_breaks=rules(), hyphen_patterns=words(), manuscript::get())"#;
        let doc = Document::read(src).unwrap();
        let mut methods = doc.methods();
        choose(&mut methods, "display_breaks", TEX);
        choose(&mut methods, "hyphen_patterns", TEX);
        assert!(doc.advanced_edit(&methods, []).is_none());
    }
}
