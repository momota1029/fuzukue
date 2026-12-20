use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use fluent_syntax::{ast, parser};
use syn::{visit::Visit, LitStr, Macro};

use super::*;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn sources(path: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(sources(&path));
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    files
}

fn message_inputs<'a>(
    pattern: &ast::Pattern<&'a str>,
    vars: &mut BTreeSet<String>,
    references: &mut BTreeSet<&'a str>,
) {
    fn inline<'a>(
        expression: &ast::InlineExpression<&'a str>,
        vars: &mut BTreeSet<String>,
        references: &mut BTreeSet<&'a str>,
    ) {
        match expression {
            ast::InlineExpression::VariableReference { id } => {
                vars.insert(id.name.into());
            }
            ast::InlineExpression::MessageReference {
                id,
                attribute: None,
            } => {
                references.insert(id.name);
            }
            _ => {}
        }
    }
    for element in &pattern.elements {
        if let ast::PatternElement::Placeable { expression } = element {
            match expression {
                ast::Expression::Inline(expression) => inline(expression, vars, references),
                ast::Expression::Select { selector, variants } => {
                    inline(selector, vars, references);
                    for variant in variants {
                        message_inputs(&variant.value, vars, references);
                    }
                }
            }
        }
    }
}

#[derive(Default)]
struct Literals {
    strings: BTreeSet<String>,
    translation_keys: BTreeSet<String>,
    skip_tests: bool,
    skip_fixture_functions: bool,
}

impl Literals {
    fn tokens(&mut self, tokens: proc_macro2::TokenStream) {
        for token in tokens {
            match token {
                proc_macro2::TokenTree::Group(group) => self.tokens(group.stream()),
                proc_macro2::TokenTree::Literal(literal) => {
                    if let Ok(text) = syn::parse_str::<LitStr>(&literal.to_string()) {
                        self.visit_lit_str(&text);
                    }
                }
                _ => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for Literals {
    fn visit_lit_str(&mut self, literal: &'ast LitStr) {
        self.strings.insert(literal.value());
    }

    fn visit_macro(&mut self, mac: &'ast Macro) {
        if mac.path.is_ident("tr") {
            if let Some(token) = mac.tokens.clone().into_iter().next() {
                if let Ok(key) = syn::parse_str::<LitStr>(&token.to_string()) {
                    self.translation_keys.insert(key.value());
                }
            }
        }
        self.tokens(mac.tokens.clone());
    }

    fn visit_attribute(&mut self, _: &'ast syn::Attribute) {}

    // Standalone test functions also occur outside inline #[cfg(test)]
    // modules, including in files loaded through a test-only mod declaration.
    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        if !self.skip_fixture_functions || !function.attrs.iter().any(|a| a.path().is_ident("test")) {
            syn::visit::visit_item_fn(self, function);
        }
    }

    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        if !self.skip_tests
            || !module.attrs.iter().any(|attr| {
                attr.path().is_ident("cfg")
                    && attr
                        .parse_args::<syn::Ident>()
                        .is_ok_and(|ident| ident == "test")
            })
        {
            syn::visit::visit_item_mod(self, module);
        }
    }
}

// Check sentence endings for conversational particles after familiar verb and copula forms.
// The catalog currently needs no per-message exceptions.
fn conversational_ending(text: &str) -> bool {
    const ENDINGS: &[&str] = &[
        "\u{3060}\u{3088}", "\u{308b}\u{3088}", "\u{3046}\u{3088}", "\u{304f}\u{3088}",
        "\u{3059}\u{3088}", "\u{305f}\u{3088}", "\u{306a}\u{3044}\u{3088}",
        "\u{3066}\u{306d}", "\u{3060}\u{306d}", "\u{3088}\u{306d}", "\u{308b}\u{306d}",
        "\u{3057}\u{305f}\u{306d}", "\u{3067}\u{3059}\u{306d}", "\u{307e}\u{3059}\u{306d}",
        "\u{304b}\u{306a}\u{3041}",
    ];
    text.split(['\u{3002}', '\u{ff01}', '\u{ff1f}', '!', '?', '\n'])
        .any(|sentence| {
            let sentence = sentence.trim().trim_end_matches([
                '\u{301c}', '\u{ff5e}', '\u{30fc}', '\u{3047}', '\u{3049}',
                '\u{300d}', '\u{300f}',
            ]);
            ENDINGS.iter().any(|ending| sentence.ends_with(ending))
        })
}

fn assert_neutral_pattern(pattern: &ast::Pattern<&str>, key: &str) {
    for element in &pattern.elements {
        match element {
            ast::PatternElement::TextElement { value } => {
                assert!(!conversational_ending(value), "ja {key}: conversational ending");
            }
            ast::PatternElement::Placeable {
                expression: ast::Expression::Select { variants, .. },
            } => {
                for variant in variants {
                    assert_neutral_pattern(&variant.value, key);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn conversational_ending_check() {
    assert!(conversational_ending("\u{4f7f}\u{3046}\u{3088}\u{3002}\u{6b21}\u{306e}\u{6587}"));
    assert!(conversational_ending("\u{958b}\u{3044}\u{3066}\u{306d}"));
    assert!(!conversational_ending("\u{5fc5}\u{8981}\u{3002}\u{958b}\u{3044}\u{3066}\u{304f}\u{3060}\u{3055}\u{3044}\u{3002}"));
}

#[test]
fn catalogs_parse_and_match_code_and_each_other() {
    let mut reference = None;
    let mut referenced_messages = BTreeSet::new();
    for &(tag, files) in RESOURCES {
        let mut patterns = BTreeMap::new();
        for &file in files {
            let resource =
                parser::parse(file).unwrap_or_else(|(_, errors)| panic!("{tag}: {errors:?}"));
            for entry in resource.body {
                if let ast::Entry::Message(message) = entry {
                    let key = message.id.name;
                    if tag == "ja" {
                        assert_neutral_pattern(message.value.as_ref().expect("message needs a value"), key);
                    }
                    assert!(
                        patterns
                            .insert(key, message.value.expect("message needs a value"))
                            .is_none(),
                        "{tag}: duplicate {key}"
                    );
                }
            }
        }
        let mut messages = BTreeMap::new();
        for &key in patterns.keys() {
            let mut vars = BTreeSet::new();
            let mut visited = BTreeSet::new();
            let mut pending = vec![key];
            while let Some(name) = pending.pop() {
                if !visited.insert(name) {
                    continue;
                }
                let mut references = BTreeSet::new();
                let pattern = patterns
                    .get(name)
                    .unwrap_or_else(|| panic!("{tag}: {key} references missing message {name}"));
                message_inputs(pattern, &mut vars, &mut references);
                pending.extend(references.iter().copied());
                referenced_messages.extend(references);
            }
            messages.insert(key, vars);
        }
        if let Some(reference) = &reference {
            assert_eq!(&messages, reference, "keys and variables in {tag}");
        } else {
            reference = Some(messages);
        }
    }
    let messages = reference.unwrap();
    for locale in Locale::available() {
        for (key, vars) in &messages {
            let mut args = FluentArgs::new();
            for var in vars {
                args.set(var.as_str(), 1);
            }
            let bundle = &locale.catalog().bundle;
            let value = bundle.get_message(key).unwrap().value().unwrap();
            let mut errors = Vec::new();
            let rendered = bundle.format_pattern(value, Some(&args), &mut errors);
            if locale.tag() == "ja" {
                assert!(!conversational_ending(&rendered), "ja {key}: conversational ending");
            }
            assert!(errors.is_empty(), "{} {key}: {errors:?}", locale.tag());
        }
    }
    let mut usage = Literals {
        skip_tests: true,
        ..Default::default()
    };
    for component in ["fuzukue", "fuzukue-i18n", "fuzukue-proto", "fuzukue-view", "fuzukue-reading"] {
        for path in sources(&root().join("crates").join(component).join("src")) {
            usage.visit_file(&syn::parse_file(&fs::read_to_string(path).unwrap()).unwrap());
        }
    }
    let missing: Vec<_> = usage
        .translation_keys
        .iter()
        .filter(|key| !messages.contains_key(key.as_str()))
        .collect();
    let unused: Vec<_> = messages
        .keys()
        .filter(|key| !usage.strings.contains(**key) && !referenced_messages.contains(**key))
        .collect();
    assert!(
        missing.is_empty() && unused.is_empty(),
        "missing: {missing:?}; unused: {unused:?}"
    );
}

#[test]
fn ui_source_has_no_new_japanese_literals() {
    let client = root().join("crates/fuzukue/src");
    let mut unexpected = Vec::new();
    for path in sources(&client) {
        let relative = path.strip_prefix(&client).unwrap().to_str().unwrap();
        if relative == "v3/paper/ime_tests.rs" {
            continue;
        }
        let mut literals = Literals {
            skip_tests: true,
            // Only exclude fixture data from the Japanese UI copy check.
            // Standalone tests still exercise keys in the catalog audit.
            skip_fixture_functions: true,
            ..Default::default()
        };
        literals.visit_file(&syn::parse_file(&fs::read_to_string(&path).unwrap()).unwrap());
        for text in literals.strings {
            let japanese = text
                .chars()
                .any(|ch| matches!(ch, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}'));
            let allowed = matches!(
                (relative, text.as_str()),
                ("math/glyphs.rs", "KaTeX フォントを登録できない: {error:#}") // Diagnostic log.
            );
            if japanese && !allowed {
                unexpected.push((relative.to_owned(), text));
            }
        }
    }
    assert!(
        unexpected.is_empty(),
        "Japanese literals outside catalogs: {unexpected:?}"
    );
}

#[test]
fn supported_tags_and_plural_rules() {
    let en = Locale::supported("en_US").unwrap();
    assert_eq!(en.tag(), "en");
    assert_eq!(Locale::supported("ja-JP"), Some(Locale::JAPANESE));
    assert_eq!(Locale::supported("JA_jP"), Some(Locale::JAPANESE));
    assert_eq!(Locale::supported("fr-FR"), None);
    let mut args = FluentArgs::new();
    args.set("calls", 1);
    assert_eq!(en.format("chat-tool-calls", &args), "1 tool call");
    args.set("calls", 2);
    assert_eq!(en.format("chat-tool-calls", &args), "2 tool calls");
    assert_eq!(
        Locale::JAPANESE.format("chat-tool-calls", &args),
        "ツール 2 件"
    );
}
#[test]
fn style_notes_use_localized_copy_and_keep_unknown_messages() {
    let ja = Locale::JAPANESE;
    let en = Locale::supported("en").unwrap();
    assert_eq!(
        ja.style_note_message("style/no-doubled-joshi", None, "ignored", None),
        "同じ助詞が近くで連続しています"
    );
    assert_eq!(
        en.style_note_message("style/textlint", Some("ja-technical-writing/max-ten"), "", Some(3)),
        "This sentence has many commas (aim for 3 or fewer)"
    );
    assert_eq!(
        ja.style_note_message("style/comma-density", None, "", Some(4)),
        "読点が多めです（目安 4 個）"
    );
    assert_eq!(
        en.style_note_message("style/textlint", Some("custom/check"), "Keep the custom message.", None),
        "Keep the custom message."
    );
    let mut args = FluentArgs::new();
    args.set("count", 1);
    assert_eq!(en.format("style-notes-summary", &args), "1 style note");
    args.set("count", 12);
    assert_eq!(en.format("style-notes-summary", &args), "12 style notes");
    assert_eq!(ja.format("style-notes-summary", &args), "文体の指摘 12 件");
}
