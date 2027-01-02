//! Keyboard spellings used by TeX migration. Native Yumark reads these
//! symbols unchanged. Earlier engines can use the converter's native.yu.
use std::collections::BTreeSet;

const CAL: &str = "𝒜ℬ𝒞𝒟ℰℱ𝒢ℋℐ𝒥𝒦ℒℳ𝒩𝒪𝒫𝒬ℛ𝒮𝒯𝒰𝒱𝒲𝒳𝒴𝒵";
const BB: &str = "𝔸𝔹ℂ𝔻𝔼𝔽𝔾ℍ𝕀𝕁𝕂𝕃𝕄ℕ𝕆ℙℚℝ𝕊𝕋𝕌𝕍𝕎𝕏𝕐ℤ";
const GREEK: &str = "αβγδεζηθικλμνξοπρστυφχψω";
const BOLD_CAPITALS: &str = "𝜜𝜝𝜞𝜟𝜠𝜡𝜢𝜣𝜤𝜥𝜦𝜧𝜨𝜩𝜪𝜫𝜬𝜮𝜯𝜰𝜱𝜲𝜳𝜴";
const BOLD_GREEK: &str = "𝜶𝜷𝜸𝜹𝜺𝜻𝜼𝜽𝜾𝜿𝝀𝝁𝝂𝝃𝝄𝝅𝝆𝝈𝝉𝝊𝝋𝝌𝝍𝝎";
const BOLD_ALTERNATES: [(&str, char); 7] = [
    ("epsilon.alt", '𝝐'),
    ("theta.alt", '𝝑'),
    ("kappa.alt", '𝝒'),
    ("phi.alt", '𝝓'),
    ("rho.alt", '𝝔'),
    ("pi.alt", '𝝕'),
    ("sigma.alt", '𝝇'),
];
const NAMES: [&str; 24] = [
    "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa",
    "lambda", "mu", "nu", "xi", "omicron", "pi", "rho", "sigma", "tau", "upsilon", "phi", "chi",
    "psi", "omega",
];
const SYMBOLS: &[(&str, char)] = &[
    ("in", '∈'),
    ("notin", '∉'),
    ("in.not", '∉'),
    ("subset", '⊂'),
    ("subset.eq", '⊆'),
    ("supset", '⊃'),
    ("supset.eq", '⊇'),
    ("union", '∪'),
    ("inter", '∩'),
    ("emptyset", '∅'),
    ("forall", '∀'),
    ("exists", '∃'),
    ("not", '¬'),
    ("and", '∧'),
    ("or", '∨'),
    ("without", '∖'),
    ("complement", '∁'),
    ("parallel", '∥'),
    ("perp", '⊥'),
    ("tilde.op", '∼'),
    ("partial", '∂'),
    ("nabla", '∇'),
    ("plus.minus", '±'),
    ("minus.plus", '∓'),
    ("approx", '≈'),
    ("equiv", '≡'),
    ("neq", '≠'),
    ("le", '≤'),
    ("ge", '≥'),
    ("arrow.r", '→'),
    ("arrow.l", '←'),
    ("arrow.l.squiggly", '⇜'),
    ("arrow.l.r", '↔'),
    ("arrow.l.r.long", '⟷'),
    ("arrow.r.double", '⇒'),
    ("arrow.l.double", '⇐'),
    ("arrow.r.long", '⟶'),
    ("arrow.l.long", '⟵'),
    ("arrow.r.double.long", '⟹'),
    ("arrow.l.double.long", '⟸'),
    ("arrow.l.r.double.long", '⟺'),
    ("arrow.l.r.double", '⇔'),
    ("infinity", '∞'),
    ("dot", '⋅'),
    ("times", '×'),
    ("times.circle", '⊗'),
    ("plus.circle", '⊕'),
    ("ast", '∗'),
    ("epsilon.alt", 'ϵ'),
    ("phi.alt", 'ϕ'),
    ("theta.alt", 'ϑ'),
    ("sigma.alt", 'ς'),
    ("ell", 'ℓ'),
    ("dots.h", '…'),
    ("dots.h.c", '⋯'),
    ("dots.v", '⋮'),
    ("prime", '′'),
    ("colon.eq", '≔'),
    ("eq.colon", '≕'),
    ("angle.l", '⟨'),
    ("angle.r", '⟩'),
    ("floor.l", '⌊'),
    ("floor.r", '⌋'),
    ("ceil.l", '⌈'),
    ("ceil.r", '⌉'),
    ("square.stroked", '□'),
    ("triangle.t", '△'),
    ("compose", '∘'),
    ("prec.eq", '⪯'),
    ("succ.eq", '⪰'),
    ("prec", '≺'),
    ("succ", '≻'),
    ("top", '⊤'),
    ("arrow.b", '↓'),
    ("arrow.t", '↑'),
    ("arrow.r.bar.long", '⟼'),
    ("union.big", '⋃'),
    ("inter.big", '⋂'),
    ("tilde.eq", '≃'),
    ("tilde.equiv", '≅'),
    ("integral.double", '∬'),
    ("dot.circle", '⊙'),
    ("times.r", '⋊'),
    ("prop", '∝'),
    ("sharp", '♯'),
    ("flat", '♭'),
    ("natural", '♮'),
    ("times.square", '⊠'),
    ("plus.square", '⊞'),
    ("minus.square", '⊟'),
    ("dot.square", '⊡'),
    ("equiv.not", '≢'),
    ("lt.double", '≪'),
    ("gt.double", '≫'),
    ("lt.gt", '≶'),
    ("gt.lt", '≷'),
    ("le.not", '≰'),
    ("tilde.equiv.not", '≇'),
    ("tilde.not", '≁'),
    ("tilde.eq.not", '≄'),
    ("approx.not", '≉'),
    ("lt.not", '≮'),
    ("gt.not", '≯'),
    ("prec.curly.eq.not", '⋠'),
    ("succ.curly.eq.not", '⋡'),
    ("prec.not", '⊀'),
    ("succ.not", '⊁'),
    ("divides.not", '∤'),
    ("ge.not", '≱'),
    ("parallel.not", '∦'),
    ("subset.eq.not", '⊈'),
    ("supset.eq.not", '⊉'),
    ("bar.v.double", '‖'),
    ("bar.v", '∣'),
    ("star", '⋆'),
    ("exists.not", '∄'),
    ("integral.triple", '∭'),
    ("integral.cont", '∮'),
    ("divide", '÷'),
    ("arrow.r.not", '↛'),
    ("arrow.r.double.not", '⇏'),
    ("arrow.l.double.not", '⇍'),
    ("arrow.l.r.double.not", '⇎'),
    ("models", '⊨'),
    ("tack.r", '⊢'),
    ("tack.l", '⊣'),
    ("Im", 'ℑ'),
    ("Re", 'ℜ'),
    ("aleph", 'ℵ'),
    ("beth", 'ℶ'),
    ("gimel", 'ℷ'),
    ("daleth", 'ℸ'),
    ("eq.dot", '≐'),
    ("ast.op.o", '⊛'),
    ("amalg", '⨿'),
    ("and.big", '⋀'),
    ("angle", '∠'),
    ("angle.arc", '∡'),
    ("arrow.b.double", '⇓'),
    ("arrow.bl", '↙'),
    ("arrow.br", '↘'),
    ("arrow.l.hook", '↩'),
    ("arrow.l.twohead", '↞'),
    ("arrow.r.hook", '↪'),
    ("arrow.r.squiggly", '⇝'),
    ("arrow.r.twohead", '↠'),
    ("arrow.t.b", '↕'),
    ("arrow.t.b.double", '⇕'),
    ("arrow.t.double", '⇑'),
    ("arrow.tl", '↖'),
    ("arrow.tr", '↗'),
    ("arrows.lr", '⇆'),
    ("arrows.rl", '⇄'),
    ("arrows.ll", '⇇'),
    ("arrows.rr", '⇉'),
    ("asymp", '≍'),
    ("because", '∵'),
    ("bullet", '•'),
    ("checkmark", '✓'),
    ("corner.l.b", '⌞'),
    ("corner.l.t", '⌜'),
    ("corner.r.b", '⌟'),
    ("corner.r.t", '⌝'),
    ("dagger", '†'),
    ("dagger.double", '‡'),
    ("diamond.stroked", '◇'),
    ("diamond.stroked.small", '⋄'),
    ("dot.o.big", '⨀'),
    ("dotless.i", 'ı'),
    ("dotless.j", 'ȷ'),
    ("dots.down", '⋱'),
    ("eq.dots.down", '≒'),
    ("forces", '⊩'),
    ("gt.closed", '⊳'),
    ("gt.closed.eq", '⊵'),
    ("gt.eq.not", '≱'),
    ("gt.eq.slant", '⩾'),
    ("gt.tilde", '≳'),
    ("harpoon.lb", '↽'),
    ("harpoon.lt", '↼'),
    ("harpoon.rb", '⇁'),
    ("harpoon.rt", '⇀'),
    ("harpoon.tr", '↾'),
    ("harpoon.tl", '↿'),
    ("harpoon.br", '⇂'),
    ("harpoon.bl", '⇃'),
    ("harpoons.rtlb", '⇌'),
    ("in.rev", '∋'),
    ("integral.quad", '⨌'),
    ("inter.sq", '⊓'),
    ("kappa.alt", 'ϰ'),
    ("lozenge.stroked", '◊'),
    ("lt.closed", '⊲'),
    ("lt.closed.eq", '⊴'),
    ("lt.eq.not", '≰'),
    ("lt.eq.slant", '⩽'),
    ("lt.tilde", '≲'),
    ("minus.o", '⊖'),
    ("or.big", '⋁'),
    ("pee", '℘'),
    ("pi.alt", 'ϖ'),
    ("planck", 'ℏ'),
    ("plus.o.big", '⨁'),
    ("prec.curly.eq", '≼'),
    ("rho.alt", 'ϱ'),
    ("product.co", '∐'),
    ("section", '§'),
    ("slash.o", '⊘'),
    ("square.filled.tiny", '▪'),
    ("star.op", '⋆'),
    ("subset.double", '⋐'),
    ("subset.eq.sq", '⊑'),
    ("subset.neq", '⊊'),
    ("subset.not", '⊄'),
    ("succ.curly.eq", '≽'),
    ("supset.double", '⋑'),
    ("supset.eq.sq", '⊒'),
    ("supset.neq", '⊋'),
    ("supset.not", '⊅'),
    ("surd", '√'),
    ("tack.r.not", '⊬'),
    ("therefore", '∴'),
    ("times.l", '⋉'),
    ("times.o.big", '⨂'),
    ("triangle.filled.b", '▼'),
    ("triangle.filled.l", '◀'),
    ("triangle.filled.r", '▶'),
    ("triangle.filled.t", '▲'),
    ("triangle.stroked.l", '◁'),
    ("triangle.stroked.r", '▷'),
    ("union.plus", '⊎'),
    ("union.plus.big", '⨄'),
    ("union.sq", '⊔'),
    ("union.sq.big", '⨆'),
    ("wreath", '≀'),
    ("oo", '∞'),
    ("RR", 'ℝ'),
    ("NN", 'ℕ'),
    ("QQ", 'ℚ'),
    ("ZZ", 'ℤ'),
    ("CC", 'ℂ'),
    ("EE", '𝔼'),
    ("PP", 'ℙ'),
];

fn symbol(name: &str) -> Option<char> {
    if let Some((_, v)) = SYMBOLS.iter().find(|(n, _)| *n == name) {
        return Some(*v);
    }
    let i = NAMES.iter().position(|n| n.eq_ignore_ascii_case(name))?;
    let c = GREEK.chars().nth(i)?;
    if name == NAMES[i] {
        Some(c)
    } else if name.as_bytes()[0].is_ascii_uppercase() && name[1..] == NAMES[i][1..] {
        c.to_uppercase().next()
    } else {
        None
    }
}

/// A single bold Greek symbol supported by the Yumark font.
pub fn bold_greek(name: &str) -> Option<char> {
    if let Some((_, glyph)) = BOLD_ALTERNATES.iter().find(|(key, _)| *key == name) {
        return Some(*glyph);
    }
    let i = NAMES.iter().position(|s| s.eq_ignore_ascii_case(name))?;
    if name == NAMES[i] {
        BOLD_GREEK.chars().nth(i)
    } else if name.as_bytes()[0].is_ascii_uppercase() && name[1..] == NAMES[i][1..] {
        BOLD_CAPITALS.chars().nth(i)
    } else {
        None
    }
}

// Contiguous Unicode alphabets. The capital script and double-struck
// letters above have gaps, so use an explicit lookup for those.
const RANGES: &[(&str, u8, u8, char)] = &[
    ("bold", b'A', b'Z', '𝐀'),
    ("bold", b'a', b'z', '𝐚'),
    ("bold", b'0', b'9', '𝟎'),
    ("mono", b'A', b'Z', '𝙰'),
    ("mono", b'a', b'z', '𝚊'),
    ("mono", b'0', b'9', '𝟶'),
    ("sans", b'A', b'Z', '𝖠'),
    ("sans", b'a', b'z', '𝖺'),
    ("sans", b'0', b'9', '𝟢'),
    ("bb", b'a', b'z', '𝕒'),
    ("bb", b'0', b'9', '𝟘'),
];

/// Return a typable spelling for symbols produced by the TeX reader.
pub fn spelling(c: char) -> Option<String> {
    // Prefer unambiguous keyboard forms. Keep the left arrow named
    // since "x<-1" also occurs in ordinary inequalities.
    match c {
        '∗' => return Some("*".into()),
        '→' => return Some("->".into()),
        '⇒' => return Some("=>".into()),
        '↔' => return Some("<->".into()),
        '⇔' => return Some("<=>".into()),
        '≤' => return Some("<=".into()),
        '≥' => return Some(">=".into()),
        '≠' => return Some("!=".into()),
        _ => (),
    }
    if let Some((name, _)) = BOLD_ALTERNATES.iter().find(|(_, glyph)| *glyph == c) {
        return Some(format!("bold({name})"));
    }
    if let Some((first, base)) = match c {
        '𝑨'..='𝒁' => Some(('𝑨', b'A')),
        '𝒂'..='𝒛' => Some(('𝒂', b'a')),
        _ => None,
    } {
        return Some(format!(
            "bold(italic({}))",
            char::from(base + (c as u32 - first as u32) as u8)
        ));
    }
    for (name, alphabet) in [("cal", CAL), ("bb", BB)] {
        if let Some(i) = alphabet.chars().position(|v| v == c) {
            return Some(format!("{name}({})", (b'A' + i as u8) as char));
        }
    }
    for &(name, lo, hi, first) in RANGES {
        let n = (c as u32).wrapping_sub(first as u32);
        if n <= u32::from(hi - lo) {
            return Some(format!("{name}({})", char::from(lo + n as u8)));
        }
    }
    if let Some(i) = BOLD_CAPITALS.chars().position(|v| v == c) {
        let mut name = NAMES[i].to_owned();
        name[..1].make_ascii_uppercase();
        return Some(format!("bold({name})"));
    }
    if let Some(i) = BOLD_GREEK.chars().position(|v| v == c) {
        return Some(format!("bold({})", NAMES[i]));
    }
    if let Some(i) = GREEK
        .chars()
        .position(|v| v == c || v.to_uppercase().next() == Some(c))
    {
        let mut name = NAMES[i].to_owned();
        if c.is_uppercase() {
            name[..1].make_ascii_uppercase();
        }
        return Some(name);
    }
    SYMBOLS
        .iter()
        .find(|(_, v)| *v == c)
        .map(|(name, _)| name.to_string())
}

pub mod figures;
#[derive(Default)]
pub struct Notation {
    panels: figures::Map,
    pub text: String,
    // End positions in the lowered and original byte streams, in order.
    ends: Vec<(usize, usize)>,
}

impl Notation {
    /// Map offsets in normalized Yumark to the original editor file.
    /// Keep the saved text verbatim, including CRLF and a UTF-8 BOM.
    pub fn on_disk(source: &str) -> Self {
        let mut ends = vec![];
        let mut removed = source.len() - source.trim_start_matches('\u{feff}').len();
        if removed > 0 {
            ends.push((removed, 0));
        }
        for (index, _) in source.match_indices("\r\n") {
            removed += 1;
            ends.push((index + 2, index + 2 - removed));
        }
        Self {
            text: source.to_owned(),
            panels: Default::default(),
            ends,
        }
    }

    pub fn original(&self, n: usize) -> Option<usize> {
        let n = self.panels.get(n, true)?;
        let i = self.ends.partition_point(|&(at, _)| at <= n);
        if i == 0 {
            return Some(n);
        }
        let (at, src) = self.ends[i - 1];
        src.checked_add(n - at)
    }
    pub fn lowered(&self, n: usize) -> Option<usize> {
        let i = self.ends.partition_point(|&(_, src)| src <= n);
        let m = if i == 0 {
            n
        } else {
            let (at, src) = self.ends[i - 1];
            at.checked_add(n - src)?
        };
        self.panels.get(m, false)
    }
}

// In a math alphabet call, the letters name glyphs even if they are
// identical to a preceding declaration. Do not resolve those as bindings.
fn alphabet_body<'a>(name: &str, rest: &'a str) -> Option<&'a str> {
    if !matches!(
        name,
        "cal"
            | "bb"
            | "mono"
            | "sans"
            | "frak"
            | "scr"
            | "normal"
            | "upright"
            | "italic"
            | "bold"
            | "mathcal"
            | "mathbb"
            | "mathtt"
            | "mathsf"
    ) {
        return None;
    }
    let body = rest.strip_prefix('(')?.split_once(')')?.0;
    (!body.is_empty()
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b.is_ascii_whitespace()))
    .then_some(body)
}

fn alphabet(name: &str, rest: &str) -> Option<(usize, String)> {
    if name == "bold" {
        if let Some((letter, _)) = rest
            .strip_prefix("(italic(")
            .and_then(|s| s.split_once("))"))
        {
            if let [b] = letter.as_bytes() {
                let (first, base) = match b {
                    b'A'..=b'Z' => ('𝑨', b'A'),
                    b'a'..=b'z' => ('𝒂', b'a'),
                    _ => return None,
                };
                return Some((
                    11,
                    char::from_u32(first as u32 + u32::from(b - base))?.to_string(),
                ));
            }
        }
        let (body, _) = rest.strip_prefix('(')?.split_once(')')?;
        if let Some(greek) = bold_greek(body.trim()) {
            return Some((body.len() + 2, greek.to_string()));
        }
    }
    let body = alphabet_body(name, rest)?;
    let name = match name {
        "cal" | "mathcal" => "cal",
        "bb" | "mathbb" => "bb",
        "mathtt" | "mono" => "mono",
        "mathsf" | "sans" => "sans",
        _ => name,
    };
    // Standard alphabet calls are native syntax. Do not collapse them to a
    // Unicode identifier: bb(P)lr(...) would become a single name "ℙlr".
    Some((body.len() + 2, format!("{name}({body})")))
}

fn binding(line: &str) -> Option<&str> {
    let (name, rhs) = line
        .trim_start()
        .trim_start_matches('\\')
        .strip_prefix("my ")?
        .split_once('=')?;
    let name = name.trim();
    (name.len() > 1
        && name.bytes().all(|b| b.is_ascii_alphabetic())
        && rhs.trim_start().starts_with("'$"))
    .then_some(name)
}

// The compositor can place the index as a left superscript on a radical.
// Give the separator its own edit so both arguments keep source locations.
fn root_separator(args: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote = false;
    let mut sep = None;
    for (i, c) in args.strip_prefix('(')?.char_indices().take(2048) {
        match c {
            '\n' | '$' => return None,
            '"' => quote = !quote,
            _ if quote => (),
            '(' => depth += 1,
            ')' if depth == 0 => return sep.filter(|s| *s < i),
            ')' => depth -= 1,
            ',' if depth == 0 => {
                if i == 0 || sep.is_some() {
                    return None;
                }
                sep = Some(i + 1);
            }
            _ => (),
        }
    }
    None
}

/// Lower complete tokens, including quoted formulas in Yulang definitions.
/// Headings, comments, text atoms, escaped dollars and prose are opaque.
pub fn lower(source: &str) -> Notation {
    prepare(source, true)
}

/// Keep source spans intact for native math. Older manuscripts may refer
/// to a locally bound quoted formula by its bare name instead of \name;.
pub fn for_composer(source: &str) -> Notation {
    let mut out = if source.contains("'$") {
        prepare(source, false)
    } else {
        Notation {
            text: source.into(),
            ..Default::default()
        }
    };
    if let Some((text, map)) = figures::expand(&out.text) {
        out.text = text;
        out.panels = map;
    }
    out
}

fn prepare(source: &str, expand_symbols: bool) -> Notation {
    let mut out = Notation::default();
    let mut last = 0;
    let mut i = 0;
    let mut block = 0usize;
    let mut mode = 0usize;
    let mut quoted = false;
    let mut preamble = source.lines().any(|s| s.trim() == "...");
    let mut bindings = BTreeSet::new();
    let mut declaration = None;
    let mut roots = Vec::new();
    while i < source.len() {
        let s = &source[i..];
        let c = s.chars().next().unwrap();
        let line = i == 0 || source.as_bytes()[i - 1] == b'\n';
        if block > 0 {
            if s.starts_with("*/") {
                block -= 1;
                i += 2;
            } else if s.starts_with("/*") {
                block += 1;
                i += 2;
            } else {
                i += c.len_utf8();
            }
            continue;
        }
        if line && mode == 0 && !quoted {
            let row = s.split('\n').next().unwrap();
            if row.trim_start().starts_with("```") {
                let indent = &row[..row.len() - row.trim_start().len()];
                i += row.len();
                if i < source.len() {
                    i += 1;
                }
                for body in source[i..].split_inclusive('\n') {
                    i += body.len();
                    if body
                        .strip_prefix(indent)
                        .is_some_and(|s| s.trim_end() == "```")
                    {
                        break;
                    }
                }
                continue;
            }
            if row.trim() == "..." {
                preamble = false;
            }
            if row.trim_start().starts_with('#') {
                i += row.len();
                continue;
            }
            // A nonrecursive definition sees the previous vocabulary on
            // its right hand side. In particular `my epsilon = '$epsilon$`
            // must lower the symbol before it shadows the built-in name.
            declaration = binding(row);
        }
        if c == '\n' {
            if let Some(name) = declaration.take() {
                bindings.insert(name);
            }
            if mode == 1 {
                mode = 0;
            }
            quoted = false;
            i += 1;
            continue;
        }
        if c == '\\' {
            i += 1;
            if let Some(next) = s[1..].chars().next() {
                if matches!(next, '\\' | '$' | '"') {
                    i += next.len_utf8();
                } else if mode != 0 || !preamble {
                    i += s[1..]
                        .bytes()
                        .take_while(|b| b.is_ascii_alphabetic())
                        .count();
                }
            }
            continue;
        }
        if c == '"' && (quoted || mode != 0 || preamble || source[..i].ends_with(['(', ',', '='])) {
            quoted = !quoted;
            i += 1;
            continue;
        }
        if quoted {
            i += c.len_utf8();
            continue;
        }
        if s.starts_with("//") && (i == 0 || source[..i].ends_with(char::is_whitespace)) {
            i += s.find('\n').unwrap_or(s.len());
            continue;
        }
        if s.starts_with("/*") {
            block = 1;
            i += 2;
            continue;
        }
        if c == '$' {
            if mode == 0 {
                if preamble && !source[..i].ends_with('\'') {
                    i += 1;
                    continue;
                }
                mode = if s.starts_with("$$") { 2 } else { 1 };
                i += mode;
                if mode == 2 && source[i..].starts_with(':') {
                    i += source[i..]
                        .find(char::is_whitespace)
                        .unwrap_or(source.len() - i);
                }
            } else if mode == 1 || s.starts_with("$$") {
                i += mode;
                mode = 0;
            } else {
                i += 1;
            }
            continue;
        }
        if mode == 0 {
            i += c.len_utf8();
            continue;
        }
        let start = i;
        let replacement = if !expand_symbols {
            if !c.is_ascii_alphabetic() {
                i += c.len_utf8();
                continue;
            }
            let n = s.bytes().take_while(u8::is_ascii_alphabetic).count();
            i += n;
            let name = &s[..n];
            if let Some(body) = alphabet_body(name, &s[n..]) {
                i += body.len() + 2;
                continue;
            }
            if !bindings.contains(name)
                || s[n..].starts_with(['(', '.'])
                || s[n..].starts_with(char::is_alphanumeric)
                || source[..start].ends_with('.')
                || source[..start].ends_with(char::is_alphanumeric)
            {
                continue;
            }
            format!("\\{name};")
        } else if roots.last() == Some(&i) {
            roots.pop();
            i += 1;
            ")sqrt(".to_owned()
        } else if let Some((token, value)) = [
            ("<=>", "⇔"),
            ("<->", "↔"),
            ("->", "→"),
            ("=>", "⇒"),
            ("<=", "≤"),
            (">=", "≥"),
            ("!=", "≠"),
        ]
        .into_iter()
        .find(|(token, _)| s.starts_with(token))
        {
            i += token.len();
            value.to_owned()
        } else if c == '*' {
            i += 1;
            "∗".to_owned()
        } else if c.is_ascii_alphabetic() {
            let n = s.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
            i += n;
            // Resolve a dotted symbol as a whole. Some native variants
            // (emptyset.alt) have no distinct Unicode scalar. Lowering just
            // the prefix would leave the parser with a stray ".alt".
            if s[n..].starts_with('.') {
                let end = s
                    .bytes()
                    .take_while(|b| b.is_ascii_alphabetic() || *b == b'.')
                    .count();
                i = start + s[..end].trim_end_matches('.').len();
            }
            let name = &source[start..i];
            if let Some(sep) = (name == "root" && !bindings.contains(name))
                .then(|| root_separator(&s[n..]))
                .flatten()
            {
                roots.push(i + sep);
                "\"\"^".to_owned()
            } else if let Some((len, text)) = alphabet(name, &s[n..]) {
                // The function name can shrink independently of its
                // argument. Record the boundary before the unchanged '('
                // so a click on e.g. the F in mathcal(F) still selects F.
                if let Some(open) = text.find('(').filter(|&open| open != n) {
                    out.ends.push((out.text.len() + start - last + open, i));
                }
                i += len;
                text
            } else if bindings.contains(name) && !s[n..].starts_with('(') {
                format!("\\{name};")
            } else if name == "dot" && s[n..].starts_with('(') {
                // dot(x) is the accent command. Only a standalone dot
                // (including "dot (x)") is a multiplication symbol.
                continue;
            } else {
                let Some(value) = symbol(name) else { continue };
                // Latin Modern Math omits the wide diamond. Measure the
                // same codepoint as a text atom in the fallback face.
                if value == '◇' {
                    r#""◇""#.to_string()
                } else {
                    value.to_string()
                }
            }
        } else {
            i += c.len_utf8();
            continue;
        };
        if replacement == source[start..i] {
            continue;
        }
        out.text.push_str(&source[last..start]);
        out.text.push_str(&replacement);
        out.ends.push((out.text.len(), i));
        last = i;
    }
    out.text.push_str(&source[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alphabet_names_and_declared_operators_can_share_letters() {
        let source = "my Cov = '$op(\"Cov\")$\nmy SU = '$op(\"SU\")$\n...\n$ sans(Cov) sans(SU) bb( SU ) frak(Cov) bold(italic(SU)) Cov SU $";
        let parsed = for_composer(source);
        assert_eq!(parsed.text, source.replace(" Cov SU $", r" \Cov; \SU; $"));
        let at = source.find("sans(Cov)").unwrap() + 5;
        assert_eq!(parsed.original(at), Some(at));
        assert!(lower(source)
            .text
            .contains("sans(Cov) sans(SU) bb( SU ) frak(Cov)"));
    }

    #[test]
    fn upright_word_is_literal_even_when_an_alias_shares_its_name() {
        let source = "my Sep = '$op(\"Sep\")$\n...\n$ upright(Sep) Sep $";
        let expected = source.replace(" Sep $", r" \Sep; $");
        assert_eq!(for_composer(source).text, expected);
        assert!(lower(source).text.contains("upright(Sep)"));
    }

    #[test]
    fn native_symbols_preserve_source_spelling_even_inside_quoted_math() {
        let source =
            "my family = '$ell^1 subset.eq bb(R)$\n...\n$family * root(3,alpha) \\family; $\n";
        let out = for_composer(source);
        assert_eq!(out.text, source.replace("$family ", "$\\family; "));
        for word in ["ell", "set.eq", "root", "alpha", "*"] {
            let i = source.find(word).unwrap();
            let j = out.text.find(word).unwrap();
            assert_eq!(out.lowered(i), Some(j));
            assert_eq!(out.original(j), Some(i));
        }
        let alias = "my arrow = '$arrow.l$\n...\n$arrow.r arrow arrow(x) alpha$\n";
        assert_eq!(
            for_composer(alias).text,
            alias.replace(" arrow arrow(", " \\arrow; arrow(")
        );
    }
    #[test]
    fn bold_italic_letters_and_variants_keep_their_keyboard_form() {
        for glyph in "𝑨𝑿𝒁𝒂𝒛𝝐𝝑𝝒𝝓𝝔𝝕𝝇".chars() {
            let typed = format!("$ {} in bb(R) $", spelling(glyph).unwrap());
            assert_eq!(for_composer(&typed).text, typed);
            assert_eq!(lower(&typed).text, format!("$ {glyph} ∈ bb(R) $"));
        }
    }
    #[test]
    fn math_alphabet_arguments_survive_aliases_and_spaces() {
        let source = "$mathcal( F ) + mathbb(R) + mathsf(AB) + mathtt(Var)$";
        let out = lower(source);
        assert_eq!(out.text, "$cal( F ) + bb(R) + sans(AB) + mono(Var)$");
        for arg in ["( F )", "(R)", "(AB)", "(Var)"] {
            let start = source.find(arg).unwrap();
            let lowered = out.text.find(arg).unwrap();
            for i in 0..=arg.len() {
                assert_eq!(out.lowered(start + i), Some(lowered + i));
                assert_eq!(out.original(lowered + i), Some(start + i));
            }
        }
    }
    #[test]
    fn formula_boundaries_and_source_sites() {
        let s="my family = '$cal(F)$\n...\n# $cal(G)$\n*本文* \\$ $family subset.eq bb(R)^* * alpha_i$ 後\n$$:eq\nmathcal(A) \"* bb(Q)\" // *\n$$";
        let out = lower(s);
        assert_eq!(out.text,"my family = '$cal(F)$\n...\n# $cal(G)$\n*本文* \\$ $\\family; ⊆ bb(R)^∗ ∗ α_i$ 後\n$$:eq\ncal(A) \"* bb(Q)\" // *\n$$");
        for word in ["本文", "$family", " 後", "$$:eq", "\"* bb(Q)\""] {
            let i = s.find(word).unwrap();
            let j = out.lowered(i).unwrap();
            assert!(out.text[j..].starts_with(if word == "$family" {
                "$\\family;"
            } else {
                word
            }));
            assert_eq!(out.original(j), Some(i));
        }
    }
    #[test]
    fn legacy_notation_keeps_dot_accents_and_lowers_their_arguments() {
        let source = r#"$ dot(gamma)(t) dot (x+y) + dot(dot(alpha)) + "dot(gamma)" $"#;
        let out = lower(source);
        assert_eq!(
            out.text,
            r#"$ dot(γ)(t) ⋅ (x+y) + dot(dot(α)) + "dot(gamma)" $"#
        );
        for token in ["dot(", "(t)", "(x+y)", "dot(dot(", "\"dot"] {
            let i = source.find(token).unwrap();
            let j = out.text.find(token).unwrap();
            assert_eq!(out.lowered(i), Some(j));
            assert_eq!(out.original(j), Some(i));
        }
        assert_eq!(for_composer(source).text, source);
    }

    #[test]
    fn dotted_variants_without_a_unicode_scalar_stay_whole() {
        let source = "my phi = '$phi.alt$\n...\n$ emptyset emptyset.alt phi.alt phi alpha. $";
        let out = lower(source);
        assert_eq!(
            out.text,
            "my phi = '$ϕ$\n...\n$ ∅ emptyset.alt ϕ \\phi; α. $"
        );
        let start = source.find("emptyset.alt").unwrap();
        let lowered = out.text.find("emptyset.alt").unwrap();
        for offset in 0..="emptyset.alt".len() {
            assert_eq!(out.lowered(start + offset), Some(lowered + offset));
            assert_eq!(out.original(lowered + offset), Some(start + offset));
        }
    }

    #[test]
    fn greek_aliases_only_shadow_their_symbols_after_the_definition() {
        let s = "my epsilon = '$epsilon$\nmy phi = '$phi.alt$\nmy radius = '$epsilon/2$\n...\n$epsilon phi radius$";
        let out = lower(s);
        assert!(
            out.text.starts_with("my epsilon = '$ε$\nmy phi = '$ϕ$\n"),
            "{}",
            out.text
        );
        assert!(
            out.text
                .ends_with("my radius = '$\\epsilon;/2$\n...\n$\\epsilon; \\phi; \\radius;$"),
            "{}",
            out.text
        );
        let end = s.find("radius$").unwrap();
        assert_eq!(out.original(out.lowered(end).unwrap()), Some(end));
    }
    #[test]
    fn typst_operators_and_radical_index_keep_spans() {
        let src = r#"-> $x<-1, root(n, frac(a,b)) >= alpha -> bb(R), "!=" $ "#;
        let lowered = lower(src);
        assert_eq!(
            lowered.text,
            r#"-> $x<-1, ""^(n)sqrt( frac(a,b)) ≥ α → bb(R), "!=" $ "#
        );
        for token in ["n,", "frac", "a,b", " $ "] {
            let i = src.find(token).unwrap();
            let j = lowered.lowered(i).unwrap();
            assert_eq!(lowered.original(j), Some(i));
        }
    }
    #[test]
    fn symbol_spelling_round_trips() {
        for c in CAL
            .chars()
            .chain(BB.chars())
            .chain(GREEK.chars())
            .chain(BOLD_GREEK.chars())
            .chain(BOLD_CAPITALS.chars())
            .chain(SYMBOLS.iter().map(|p| p.1))
            .chain(RANGES.iter().flat_map(|&(_, lo, hi, c)| {
                (0..=hi - lo).map(move |n| char::from_u32(c as u32 + u32::from(n)).unwrap())
            }))
        {
            assert_eq!(
                lower(&format!("$ {} $", spelling(c).unwrap())).text,
                if CAL.contains(c)
                    || BB.contains(c)
                    || RANGES.iter().any(|&(_, lo, hi, first)| (first as u32
                        ..=first as u32 + u32::from(hi - lo))
                        .contains(&(c as u32)))
                {
                    format!("$ {} $", spelling(c).unwrap())
                } else if c == '◇' {
                    r#"$ "◇" $"#.to_owned()
                } else {
                    format!("$ {c} $")
                }
            );
        }
    }
}

#[cfg(test)]
#[test]
fn authored_math_definitions_render_in_pdf() -> anyhow::Result<()> {
    if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_none()
        || std::env::var_os("YUMARK_FONTS").is_none()
    {
        return Ok(());
    }
    let source = r"use std::mark::format::*
use std::mark::typeset::*
use std::mark::*
use std::mark::article::*
my family = '$cal(F)$
my square arg = '$\arg;^2$
write_article manuscript::get()

...

本文 $family subset.eq bb(R), alpha * square(x), x^*, frak(g), scr(A)$
";
    let pdf = crate::layout::Composer::default().export(
        "main.yu",
        source,
        &crate::Files::new(),
        "pdf",
    )?;
    assert!(pdf.starts_with(b"%PDF-"));
    Ok(())
}
