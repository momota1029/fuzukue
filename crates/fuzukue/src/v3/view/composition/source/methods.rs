use super::{Document, Group, Kind};
const TEX: &str = r#""tex""#;
const NATIVE: &str = r#""yumark""#;
const AUTO: &str = r#""auto""#;
const ENGINES: &[&str] = &[TEX, NATIVE];
const OVERRIDES: &[&str] = &[AUTO, TEX, NATIVE];
const DICTIONARIES: &[&str] = &[AUTO, NATIVE, TEX, r#""ams""#];
const JAPANESE: &[&str] = &[AUTO, r#""platex""#, r#""uplatex""#];
const OVERFLOW: &[&str] = &[AUTO, TEX, r#""reflow""#];
const FLAG: &[&str] = &["false", "true"];
const OPTICAL: &[&str] = &["none", "protrusion", "expansion", "microtype"];
const EQUATIONS: &[&str] = &[r#""document""#, r#""section""#];
const TAGS: &[&str] = &[r#""left""#, r#""right""#];

pub(in super::super) struct Method {
    pub key: &'static str,
    pub options: &'static [&'static str],
    default: &'static str,
    original: Option<&'static str>,
    value: Option<&'static str>,
}

impl Method {
    pub fn group(&self) -> Group {
        match self.key {
            "microtype" | "mathtools" | "xurl" | "tags" | "equations" => Group::Typography,
            _ => Group::Methods,
        }
    }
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
    // Named arguments expansion and protrusion inherit microtype
    // independently. Leave any author-supplied expressions untouched.
    fn optical(&self) -> Option<&'static str> {
        if !["microtype", "protrusion", "expansion"]
            .iter()
            .any(|k| self.args.contains_key(k))
        {
            return Some("");
        }
        let flag = |key, default| match self.args.get(key) {
            None => Some(default),
            Some(a) => a.raw.parse::<bool>().ok(),
        };
        let both = flag("microtype", false)?;
        Some(
            match (flag("protrusion", both)?, flag("expansion", both)?) {
                (true, true) => "microtype",
                (true, false) => "protrusion",
                (false, true) => "expansion",
                (false, false) => "none",
            },
        )
    }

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
            add("japanese", AUTO, JAPANESE);
        }
        if self.kind != Kind::Japanese || self.latin_article() {
            add("lmodern", "false", FLAG);
        }
        if self.kind == Kind::Ams {
            add("equations", EQUATIONS[0], EQUATIONS);
            add("tags", TAGS[0], TAGS);
            add("mathtools", "false", FLAG);
            add("xurl", "false", FLAG);
            let value = self.optical();
            rows.push(Method {
                key: "microtype",
                options: OPTICAL,
                default: "none",
                original: value,
                value,
            });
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
    fn ams_typography_preserves_overrides_unless_their_control_changes() {
        let input = "amsart(microtype=true, expansion=false, indent=8, manuscript::get())\r\n...\r\n$ f:X $";
        let doc = Document::read(input.split_once("...").unwrap().0).unwrap();
        let mut m = doc.methods();
        assert_eq!(
            m.iter().find(|v| v.key == "microtype").unwrap().active(),
            Some("protrusion")
        );
        choose(&mut m, "tags", TAGS[1]);
        choose(&mut m, "equations", EQUATIONS[1]);
        choose(&mut m, "mathtools", "true");
        choose(&mut m, "xurl", "true");
        let apply = |methods: &[Method]| {
            let mut result = input.to_owned();
            let edit = doc.advanced_edit(methods, []).unwrap();
            result.replace_range(edit.bytes, &edit.text);
            result
        };
        let original = apply(&m);
        assert!(original.contains("microtype=true, expansion=false"));
        let result = Document::read(original.split_once("...").unwrap().0).unwrap();
        assert_eq!(result.args["equations"].raw, EQUATIONS[1]);
        assert_eq!(result.args["tags"].raw, TAGS[1]);
        assert_eq!(result.args["mathtools"].raw, "true");
        assert_eq!(result.args["xurl"].raw, "true");
        assert!(!original.replace("\r\n", "").contains('\n'));
        assert!(original.ends_with("\r\n...\r\n$ f:X $"));
        choose(&mut m, "microtype", "expansion");
        let wider = apply(&m);
        assert!(!wider.contains("microtype="));
        assert!(wider.contains("expansion=true"));
        choose(&mut m, "microtype", "microtype");
        let combined = apply(&m);
        assert_eq!(combined.matches("microtype=true").count(), 1);
        assert!(!combined.contains("expansion="));
        assert!(!combined.contains("protrusion="));
        for field in &mut m {
            if field.group() == Group::Typography {
                field.clear()
            }
        }
        assert_eq!(
            apply(&m),
            input.replace("microtype=true, expansion=false, ", "")
        );
        for source in ["article(manuscript::get())", "jsarticle(manuscript::get())"] {
            assert!(Document::read(source)
                .unwrap()
                .methods()
                .iter()
                .all(|v| v.group() != Group::Typography));
        }
        let dynamic = Document::read(
            "amsart(protrusion=policy(), microtype=true, tags=side(), manuscript::get())",
        )
        .unwrap();
        let mut m = dynamic.methods();
        choose(&mut m, "microtype", "none");
        choose(&mut m, "tags", TAGS[1]);
        for field in &mut m {
            field.clear()
        }
        assert!(dynamic.advanced_edit(&m, []).is_none());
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
    fn japanese_spacing_is_local_to_ams_and_keeps_computed_values() {
        let src = "amsart(size=11, manuscript::get())\r\n...\r\nこの原稿。";
        let doc = Document::read(src.split_once("...").unwrap().0).unwrap();
        let mut methods = doc.methods();
        choose(&mut methods, "japanese", r#""uplatex""#);
        let edit = doc.advanced_edit(&methods, []).unwrap();
        let mut changed = src.to_owned();
        changed.replace_range(edit.bytes, &edit.text);
        assert_eq!(
            changed,
            src.replace("manuscript", "japanese=\"uplatex\", manuscript")
        );
        let parsed = Document::read(changed.split_once("...").unwrap().0).unwrap();
        let mut methods = parsed.methods();
        choose(&mut methods, "japanese", AUTO);
        let edit = parsed.advanced_edit(&methods, []).unwrap();
        changed.replace_range(edit.bytes, &edit.text);
        assert_eq!(changed, src);
        let doc = Document::read("amsart(japanese=engine(), manuscript::get())").unwrap();
        let mut methods = doc.methods();
        choose(&mut methods, "japanese", r#""platex""#);
        assert!(methods.iter().all(|m| !m.changed()));
        let doc = Document::read("article(manuscript::get())").unwrap();
        assert!(doc.methods().iter().all(|m| m.key != "japanese"));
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
