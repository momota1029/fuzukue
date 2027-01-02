//! The AMS fonts extend the two kernel accents. Loading amsmath by
//! itself does not. Keep the writer's implicit setting for unused marks.
use super::super::{declaration, document_commands, group, option, path_definition, skip_option};
use std::collections::BTreeMap;

// \DeclareMathAccent is emitted only for commands used in the document.
// A partial restoration therefore has to be read one accent at a time.
fn restored(tail: &str) -> Option<usize> {
    let (target, t) = group(tail)?;
    let (kind, t) = group(t)?;
    let (family, t) = group(t)?;
    let (slot, _) = group(t)?;
    if kind.trim() != r"\mathord" || family.trim() != "largesymbols" {
        return None;
    }
    match (target.trim(), slot.trim()) {
        (r"\widehat", "\"62") => Some(0),
        (r"\widetilde", "\"65") => Some(1),
        _ => None,
    }
}

fn loads_ams(cmd: &str, tail: &str, macros: &BTreeMap<&str, &str>) -> bool {
    let ams = |name: &str| matches!(name.trim(), "amsfonts" | "amssymb");
    matches!(
        cmd,
        "usepackage" | "RequirePackage" | "RequirePackageWithOptions"
    ) && group(skip_option(tail)).is_some_and(|(names, _)| {
        names.split(',').any(|p| {
            ams(p)
                || p.trim()
                    .strip_prefix('\\')
                    .and_then(|name| macros.get(name))
                    .is_some_and(|value| value.split(',').any(ams))
        })
    })
}

pub(super) fn kernel(s: &str, amsart: bool) -> [bool; 2] {
    let mut loaded = false;
    let mut cm = [true; 2];
    let mut macros = BTreeMap::new();
    for (line, cmd, tail) in document_commands(s) {
        if let Some(d) = declaration(line) {
            if d.cmd != "providecommand" || !macros.contains_key(d.name) {
                macros.insert(d.name, d.body);
            }
            continue;
        }
        if matches!(cmd, "def" | "gdef") {
            if let Some((name, Some(value), _)) = path_definition(line) {
                macros.insert(name, value);
            }
            continue;
        }
        match cmd {
            "DeclareMathAccent" => {
                if let Some(i) = restored(tail) {
                    cm[i] = true;
                }
            }
            "documentclass" if amsart => {
                let options = option(tail).map_or("", |(s, _)| s);
                if !options.split(',').any(|s| s.trim() == "noamsfonts") {
                    loaded = true;
                    cm = [false; 2];
                }
            }
            _ if !loaded
                && (loads_ams(cmd, tail, &macros)
                    || macros.get(cmd).is_some_and(|value| {
                        document_commands(value).any(|(_, cmd, tail)| loads_ams(cmd, tail, &macros))
                    })) =>
            {
                loaded = true;
                cm = [false; 2];
            }
            _ => {}
        }
    }
    cm
}

// Only inspect successfully converted math. The normalizer already
// resolves active branches and macro calls. Literal text in a formula
// and unused commands in the preamble must not affect the writer.
pub(super) fn used(cm: [bool; 2], source: &str, map: &serde_json::Value) -> bool {
    used_pair(["widehat(", "widetilde("], cm, source, map)
}

pub(super) fn used_braces(source: &str, map: &serde_json::Value) -> bool {
    used_pair(["underbrace(", "overbrace("], [true; 2], source, map)
}

fn used_pair(names: [&str; 2], enabled: [bool; 2], source: &str, map: &serde_json::Value) -> bool {
    if enabled == [false; 2] {
        return false;
    }
    let mut found = false;
    for key in ["formulas", "definitions"] {
        for item in map["math"][key].as_array().into_iter().flatten() {
            if item["reason"].is_string() {
                continue;
            }
            let (Some(start), Some(end)) = (item["yu_start"].as_u64(), item["yu_end"].as_u64())
            else {
                continue;
            };
            let Some(text) = source.get(start as usize..end as usize) else {
                continue;
            };
            let mut quoted = false;
            let mut chars = text.char_indices();
            while let Some((at, ch)) = chars.next() {
                if quoted && ch == '\\' {
                    chars.next();
                } else if ch == '"' {
                    quoted = !quoted;
                } else if !quoted
                    && names.iter().any(|name| name.starts_with(ch))
                    && !text[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_')
                {
                    let Some(i) = names.iter().position(|name| text[at..].starts_with(*name))
                    else {
                        continue;
                    };
                    // A document-wide setting cannot represent a mixed pair.
                    if !enabled[i] {
                        return false;
                    }
                    if enabled == [true; 2] {
                        return true;
                    }
                    found = true;
                }
            }
        }
    }
    found
}

#[test]
fn js_braces_follow_mathtools_only_for_active_converted_math() {
    let writer = |class: &str, setup: &str, body: &str, math: &str| {
        let layout =
            super::Layout::parse(&format!(r"\documentclass{{{class}}}{setup}"), body, false);
        let header = "article(manuscript::get())";
        let source = format!("{header}\n{math}");
        let map = serde_json::json!({"math":{"formulas":[{
            "yu_start":header.len()+1, "yu_end":source.len()
        }]}});
        let mut changes = Vec::new();
        layout.style(&source, &map, &[], &mut changes, &mut String::new());
        changes
            .into_iter()
            .find(|c| c.end == header.len())
            .unwrap()
            .insert
    };
    let load = r"\RequirePackage[fixamsmath]{amsmath, mathtools}";
    let body = r"$\underbrace{x}_n$";
    let math = "$ underbrace(x,text=n) $";
    for class in ["jsarticle", "jsbook", "jsreport"] {
        let implicit = format!("{class}(manuscript::get())");
        let explicit = format!("{class}(mathtools=true, manuscript::get())");
        assert_eq!(writer(class, load, body, math), explicit);
        let setup = r"\usepackage{mathtools}\newcommand{\markit}{\overbrace{x}}";
        assert_eq!(
            writer(class, setup, r"$\markit$", "$ overbrace(x) $"),
            explicit
        );
        assert_eq!(writer(class, setup, "$x$", "$ x $"), implicit);
        assert_eq!(writer(class, "", body, math), implicit);
        assert_eq!(writer(class, load, r"% \overbrace{xy}", math), implicit);
        let reset =
            format!(r"{load}\let\underbrace\LaTeXunderbrace\let \overbrace = \LaTeXoverbrace");
        assert_eq!(writer(class, &reset, body, math), implicit);
        assert_eq!(
            writer(class, r"\iffalse\usepackage{mathtools}\fi", body, math),
            implicit
        );
    }
    for class in ["article", "ltjsarticle", "bxjsarticle"] {
        assert!(!writer(class, load, body, math).contains("mathtools="));
    }
    let literal = r#"$ "underbrace(x)" myoverbrace(x) $"#;
    assert!(!writer("jsarticle", load, body, literal).contains("mathtools="));
}

#[test]
fn class_writers_only_override_used_kernel_accents() {
    let writer = |preamble: &str, text: &str| {
        let layout = super::Layout::parse(preamble, r"$\widehat{XYZ}$", false);
        let header = "article(manuscript::get())";
        let source = format!("{header}\n{text}");
        let map = serde_json::json!({"math":{"formulas":[{
            "yu_start":header.len()+1,"yu_end":source.len()
        }]}});
        let mut changes = Vec::new();
        layout.style(&source, &map, &[], &mut changes, &mut String::new());
        changes
            .into_iter()
            .find(|c| c.end == header.len())
            .unwrap()
            .insert
    };
    let mark = "$ widehat(X Y Z) $";
    for class in ["article", "jsarticle", "jsbook", "jsreport"] {
        let header = format!(r"\documentclass{{{class}}}");
        let implicit = format!("{class}(manuscript::get())");
        assert_eq!(
            writer(&header, mark),
            format!("{class}(amsfonts=false, manuscript::get())")
        );
        assert_eq!(writer(&header, "Text."), implicit);
        let packages = format!(r"{header}\usepackage{{amsmath,amssymb}}");
        assert_eq!(writer(&packages, mark), implicit);
    }
    let implicit = "amsart(manuscript::get())";
    let plain = r"\documentclass[noamsfonts]{amsart}";
    assert_eq!(writer(r"\documentclass{amsart}", mark), implicit);
    assert_eq!(
        writer(plain, mark),
        "amsart(amsfonts=false, manuscript::get())"
    );
    assert_eq!(
        writer(&format!(r"{plain}\RequirePackage{{amsfonts}}"), mark),
        implicit
    );
    assert_eq!(
        writer(r"\documentclass{article}\usepackage{fontspec}", mark),
        "xearticle(english=true, manuscript::get())"
    );
}

#[test]
fn ams_fonts_are_loaded_once_and_only_by_active_declarations() {
    let probe = |preamble| kernel(preamble, false) == [true; 2];
    for p in [
        r"\usepackage[psamsfonts]{amsmath, amsfonts}",
        r"\RequirePackage{amssymb}",
        r"\newcommand{\LoadFonts}{\RequirePackage{amssymb}}\LoadFonts",
        r"\def\localfonts{amsfonts}\RequirePackage{amsmath,\localfonts}",
    ] {
        assert!(!probe(p), "{p}");
    }
    for p in [
        r"\usepackage{amsmath,mathtools}",
        r"\newcommand{\LoadFonts}{\RequirePackage{amssymb}}",
        r"\iffalse\usepackage{amsfonts}\fi",
    ] {
        assert!(probe(p), "{p}");
    }
}

#[test]
fn only_successful_formulas_and_generated_definitions_count() {
    let source = r#"$ "widehat(A)" mywidehat(x) $"#;
    let spans = serde_json::json!({"math":{"formulas":[{"yu_start":0,"yu_end":source.len()}]}});
    assert!(!used([true; 2], source, &spans));
    let source = r#"my tilde arg = '$widetilde(\arg;)$"#;
    let spans = serde_json::json!({"math":{"definitions":[{"yu_start":0,"yu_end":source.len()}]}});
    assert!(used([false, true], source, &spans));
    let bad = serde_json::json!({"math":{"formulas":[{"yu_start":0,"yu_end":source.len(),"reason":"failed"}]}});
    assert!(!used([true; 2], source, &bad));
}

#[test]
fn kernel_restorations_round_trip_even_when_only_one_mark_was_exported() {
    let hat = r#"\usepackage{amssymb}\DeclareMathAccent{\widehat}{\mathord}{largesymbols}{"62}"#;
    let tilde = r#"\DeclareMathAccent{\widetilde}{\mathord}{largesymbols}{"65}"#;
    assert_eq!(kernel(hat, false), [true, false]);
    let both = format!(r"{hat}{tilde}\usepackage{{amsfonts}}");
    assert_eq!(kernel(&both, false), [true, true]);
}
