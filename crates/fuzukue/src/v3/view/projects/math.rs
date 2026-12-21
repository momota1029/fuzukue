//! Details for the read-only migration review, before the complete source and JSON.
use fuzukue_v3::migration::{MacroUse, MathReport, Span};
use serde_json::Value;
use std::fmt::Write;

fn reason(text: &str) -> String {
    let (category, detail) = text.split_once(": ").unwrap_or((text, ""));
    let label = match category {
        "heading" => tr!("v3-tex-math-heading"),
        "unsupported block" => tr!("v3-tex-math-block"),
        "unsupported command argument" => tr!("v3-tex-math-command-argument"),
        "citation locator" => tr!("v3-tex-math-citation"),
        "ambiguous argument" => tr!("v3-tex-math-ambiguous-argument"),
        "unsupported command" => tr!("v3-tex-math-command"),
        "unsupported syntax" => tr!("v3-tex-math-syntax"),
        "ambiguous macro" => tr!("v3-tex-math-ambiguous"),
        "cyclic macro" => tr!("v3-tex-math-cyclic"),
        "math limit" => tr!("v3-tex-math-limit"),
        "unsupported environment" => tr!("v3-tex-math-environment"),
        "invalid argument" => tr!("v3-tex-math-argument"),
        "unsupported macro" => tr!("v3-tex-math-macro"),
        _ => return text.to_owned(),
    };
    if detail.is_empty() {
        label.to_owned()
    } else {
        format!("{label}  {detail}")
    }
}

fn location(span: &Span) -> String {
    format!(
        "TeX [{}, {})  →  Yumark [{}, {})",
        span.start, span.end, span.yu_start, span.yu_end
    )
}

fn write_uses(out: &mut String, owner: &str, uses: &[MacroUse]) {
    for usage in uses {
        let _ = writeln!(
            out,
            "   {owner}  ·  \\{}  ·  {}",
            usage.name,
            location(&usage.span)
        );
    }
}

pub(super) fn append(out: &mut String, source: &str, map: &Value, items: &[Value]) {
    let report = match MathReport::from_map(map) {
        Ok(Some(report)) => report,
        Ok(None) => return,
        Err(_) => {
            let _ = writeln!(out, "!  {}", tr!("v3-tex-math-invalid"));
            return;
        }
    };
    let counts = report.summary();
    if counts.formulas == 0 && counts.definitions == 0 {
        return;
    }
    let _ = writeln!(
        out,
        "\n{}",
        tr!(
            "v3-tex-math-total",
            total = counts.formulas,
            converted = counts.converted,
            literal = counts.literal
        )
    );
    let item = |index: usize| tr!("v3-tex-math-item", item = index.saturating_add(1));
    for formula in &report.formulas {
        if let Some(problem) = &formula.reason {
            let _ = writeln!(
                out,
                "!  {}  ·  {}\n   {}  ·  {}",
                item(formula.item),
                location(&formula.span),
                reason(problem),
                super::expanded_preview(formula.original(items).unwrap_or("—"), map)
            );
        }
    }
    if counts.definitions == 0 && counts.uses == 0 {
        return;
    }
    let _ = writeln!(
        out,
        "\n{}",
        tr!(
            "v3-tex-math-definitions",
            definitions = counts.definitions,
            uses = counts.uses
        )
    );
    for def in &report.definitions {
        let replacement = source
            .get(def.span.yu_start..def.span.yu_end)
            .unwrap_or("—");
        let _ = writeln!(
            out,
            "\\{}  ({})  →  {}  ·  {}\n   {}",
            def.name,
            tr!("v3-tex-math-definition", arity = def.arity),
            def.yu_name,
            location(&def.span),
            replacement.trim_end()
        );
        write_uses(out, &def.yu_name, &def.uses);
    }
    for formula in report.formulas.iter().filter(|f| !f.uses.is_empty()) {
        write_uses(out, &item(formula.item), &formula.uses);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_i18n::Locale;
    use serde_json::json;

    #[test]
    fn reasons_include_context_and_the_original_macro_name() {
        for (lang, locator, binding) in [
            ("ja", "引用箇所の指定に含まれる数式", "演算順序"),
            ("en", "Formula in a citation locator", "order of operations"),
        ] {
            crate::i18n::set_test_locale(Locale::supported(lang).unwrap());
            assert_eq!(reason("citation locator"), locator);
            for category in [
                "heading",
                "unsupported block",
                "unsupported command argument",
            ] {
                assert_ne!(reason(category), category);
            }
            let ambiguous = reason(r"ambiguous argument: \sq");
            assert!(ambiguous.contains(binding) && ambiguous.ends_with(r"\sq"));
        }
    }

    #[test]
    fn mixed_formula_review_is_localized_and_preserves_exact_positions() {
        let map = json!({"items":[{"start":40,"original":"式 $\\X$ $\\bad$"}],"math":{
        "definitions":[{"name":"X","yu_name":"texmX","arity":0,
            "start":0,"end":18,"yu_start":0,"yu_end":12,"uses":[]}],
        "formulas":[
            {"item":0,"kind":"inline","start":44,"end":48,"yu_start":13,"yu_end":22,
             "uses":[{"name":"X","start":45,"end":47,"yu_start":15,"yu_end":20}]},
            {"item":0,"kind":"inline","start":49,"end":55,"yu_start":23,"yu_end":45,
             "uses":[],"reason":"unsupported command: \\bad"}
        ]}});
        for (lang, label) in [("ja", "未対応のコマンド"), ("en", "Unsupported command")] {
            crate::i18n::set_test_locale(Locale::supported(lang).unwrap());
            let mut output = String::new();
            append(
                &mut output,
                "my texmX = 3\n$ texmX $",
                &map,
                map["items"].as_array().unwrap(),
            );
            for expected in [
                label,
                "$\\bad$",
                "TeX [49, 55)",
                "my texmX = 3",
                "\\X  ·  TeX [45, 47)",
            ] {
                assert!(output.contains(expected), "{output}");
            }
        }
        let mut out = String::new();
        append(&mut out, "", &json!({"version":1}), &[]);
        assert!(out.is_empty());
        assert_eq!(reason("future reason: abc"), "future reason: abc");
    }
}
