use std::sync::LazyLock;

use fuzukue_proto::MathMacro;
use ratex_parser::{macro_expander::MacroDefinition, ParseNode, Parser};

static PACKAGE_MACROS: LazyLock<Vec<(String, MacroDefinition)>> = LazyLock::new(|| {
    [
        ("Box", r"\square", 0),
        ("Diamond", r"\lozenge", 0),
        ("coloneqq", r"\mathrel{\vcentcolon\mkern-1.2mu=}", 0),
        ("eqqcolon", r"\mathrel{=\mkern-1.2mu\vcentcolon}", 0),
        ("colonapprox", r"\mathrel{\vcentcolon\mkern-1.2mu\approx}", 0),
        ("colonsim", r"\mathrel{\vcentcolon\mkern-1.2mu\sim}", 0),
        ("mathds", r"\mathbb{#1}", 1),
        ("mathbbm", r"\mathbb{#1}", 1),
        ("eqref", r"\text{(#1)}", 1),
        ("ref", r"\text{[#1]}", 1),
        ("pmb", r"\boldsymbol{#1}", 1),
        ("llparenthesis", r"\mathopen{(\mkern-3mu(}", 0),
        ("rrparenthesis", r"\mathclose{)\mkern-3mu)}", 0),
        ("mleft", r"\left", 0),
        ("mright", r"\right", 0),
        ("intertext", r"\text{#1}", 1),
        ("shortintertext", r"\text{#1}", 1),
        ("texorpdfstring", r"#1", 2),
        ("ensuremath", r"#1", 1),
        ("xspace", "", 0),
        ("protect", "", 0),
        ("relax", "", 0),
        ("stackon", r"\overset{#2}{#1}", 2),
        ("stackunder", r"\underset{#2}{#1}", 2),
        ("i", r#"\char"131{}"#, 0),
        ("j", r#"\char"237{}"#, 0),
    ]
    .into_iter()
    .map(|(name, body, args)| (format!("\\{name}"), definition(body, args)))
    .collect()
});

fn definition(body: &str, num_args: usize) -> MacroDefinition {
    let mut tokens: Vec<_> = Parser::new(body).gullet.lexer.collect();
    tokens.reverse();
    MacroDefinition::Tokens { tokens, num_args }
}

fn literal_command(name: &str) -> MacroDefinition {
    let chars = name.chars().map(|c| format!("\\char\"{:X}{{}}", u32::from(c))).collect::<String>();
    definition(&format!(r"\texttt{{{chars}}}"), 0)
}

pub(super) fn parse_formula(latex: &str, macros: &[MathMacro]) -> (Option<Vec<ParseNode>>, Vec<String>) {
    // The shared reader understands unbraced arguments, optional arguments and xparse.
    let expanded;
    let latex = if macros.is_empty() {
        latex
    } else {
        expanded = fuzukue_view::MathMacros::new(macros).expand_math(latex);
        &expanded
    };
    let mut unknown = Vec::<String>::new();
    let mut recovery = Vec::new();
    loop {
        let mut parser = Parser::new(latex);
        for (name, macro_definition) in PACKAGE_MACROS.iter().chain(&recovery) {
            parser.gullet.set_macro(name.clone(), macro_definition.clone());
        }
        match parser.parse() {
            Ok(nodes) => return (Some(nodes), unknown),
            Err(error) => {
                let Some(name) = error.message.strip_prefix("Undefined control sequence: ") else {
                    return (None, unknown);
                };
                if unknown.len() == 64 || unknown.iter().any(|seen| seen == name) {
                    return (None, unknown);
                }
                unknown.push(name.to_owned());
                recovery.push((name.to_owned(), literal_command(name)));
            }
        }
    }
}
