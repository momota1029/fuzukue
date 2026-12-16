use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use std::fmt::Write;

const MARKER: &str = "\n% fuzukue-slides-v1 ";
const MAX_TEX: usize = 16 * 1024 * 1024;

/// The caller owns file creation. All keys are generated leaf names.
#[derive(Debug)]
pub struct BeamerBundle {
    pub tex: String,
    pub assets: BTreeMap<String, Vec<u8>>,
}

/// Images remain in the private snapshot, with visible placeholders.
/// Use to_beamer_with_assets for a typeset image bundle.
pub fn to_beamer(deck: &Deck) -> Result<String> {
    Ok(render(deck, false)?.tex)
}
pub fn to_beamer_with_assets(deck: &Deck) -> Result<BeamerBundle> {
    render(deck, true)
}

fn digest(body: &str, json: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(body.as_bytes());
    hash.update([0]);
    hash.update(json);
    format!("{:x}", hash.finalize())
}

pub(super) fn snapshot(input: &str) -> Result<Option<Deck>> {
    ensure!(
        input.len() <= 64 * 1024 * 1024,
        "Beamer source exceeds 64 MiB"
    );
    let Some((body, snapshot)) = input.rsplit_once(MARKER) else {
        return Ok(None);
    };
    let mut lines = snapshot.lines();
    let expected = lines.next().context("missing slides digest")?;
    let mut encoded = String::new();
    for line in lines {
        encoded.push_str(
            line.strip_prefix("% ")
                .context("invalid private slides comment")?,
        );
        ensure!(
            encoded.len() <= MAX_JSON.div_ceil(3) * 4,
            "oversized slides snapshot"
        );
    }
    let json = STANDARD.decode(encoded)?;
    ensure!(
        digest(body,&json)==expected,
        "edited Beamer or damaged slides snapshot; review changes and remove the private comment trailer before static import"
    );
    Ok(Some(parse(std::str::from_utf8(&json)?)?))
}

fn render(deck: &Deck, sidecars: bool) -> Result<BeamerBundle> {
    let json = to_json(deck)?;
    let mut assets = BTreeMap::new();
    let mut tex = String::from(
        r"% Private editable source. The trailer includes notes, metadata and image bytes.
\documentclass[dvipdfmx,uplatex,aspectratio=169]{beamer}
\usepackage{bxdpx-beamer,pxjahyper,tikz}
\setbeamertemplate{navigation symbols}{}
",
    );
    writeln!(tex, "\\title{{{}}}", escape(&deck.title))?;
    tex.push_str("\\begin{document}\n");
    for slide in &deck.slides {
        writeln!(
            tex,
            r"\begin{{frame}}[plain]
\begin{{tikzpicture}}[remember picture,overlay,x=0.16666667mm,y=-0.16666667mm]
\begin{{scope}}[shift={{(current page.north west)}}]
\definecolor{{slidebg}}{{HTML}}{{{}}}
\fill[slidebg] (0,0) rectangle (960,540);",
            &slide.background[1..]
        )?;
        for item in &slide.items {
            let image = if sidecars && !item.src.is_empty() {
                let (info, bytes) = assets::decode(&item.src)?;
                let name = format!("slide-{:x}.{}", Sha256::digest(&bytes), info.ext);
                assets.entry(name.clone()).or_insert(bytes);
                Some((name, info))
            } else {
                None
            };
            draw(&mut tex, item, image)?;
            ensure!(tex.len() <= MAX_TEX, "rendered Beamer exceeds 16 MiB");
        }
        tex.push_str("\\end{scope}\n\\end{tikzpicture}\n");
        if !slide.notes.is_empty() {
            writeln!(tex, "\\note{{{}}}", escape(&slide.notes))?;
        }
        tex.push_str("\\end{frame}\n");
        ensure!(tex.len() <= MAX_TEX, "rendered Beamer exceeds 16 MiB");
    }
    tex.push_str("\\end{document}");
    let hash = digest(&tex, json.as_bytes());
    writeln!(tex, "{MARKER}{hash}")?;
    for row in STANDARD.encode(json).as_bytes().chunks(120) {
        writeln!(tex, "% {}", std::str::from_utf8(row)?)?;
    }
    Ok(BeamerBundle { tex, assets })
}

fn escape(s: &str) -> String {
    escape_tex(s, true)
}

fn escape_tex(s: &str, text_mode: bool) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\\' => out.push_str(r"\textbackslash{}"),
            '^' => out.push_str(r"\textasciicircum{}"),
            '~' => out.push_str(r"\textasciitilde{}"),
            // OT1 assigns other glyphs to these positions in text fonts.
            '<' if text_mode => out.push_str(r"\textless{}"),
            '>' if text_mode => out.push_str(r"\textgreater{}"),
            '|' if text_mode => out.push_str(r"\textbar{}"),
            '{' | '}' | '$' | '&' | '#' | '_' | '%' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\strut\\newline{}"),
            '\r' => (),
            '\t' => out.push(' '),
            _ => out.push(c),
        }
    }
    out
}

// Long runs of Latin letters and digits (e.g. source identifiers) otherwise
// have no legal break point inside a Beamer text box.
fn prose(s: &str) -> String {
    let mut out = String::new();
    let mut run = 0;
    let mut begin = 0;
    for (at, c) in s.char_indices() {
        if c.is_ascii_graphic() {
            if run == 10 {
                out.push_str(&escape(&s[begin..at]));
                out.push_str(r"\allowbreak{}");
                begin = at;
                run = 0;
            }
            run += 1;
        } else {
            run = 0;
        }
    }
    out.push_str(&escape(&s[begin..]));
    out
}

// A small allowlist only. Never interpolate arbitrary TeX even for math.
pub(super) fn math(s: &str) -> bool {
    if s.len() > 4096 || s.contains("^^") {
        return false;
    }
    let mut depth = 0;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' => {
                depth += 1;
                if depth > 32 {
                    return false;
                }
            }
            '}' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            '\\' => {
                let mut word = String::new();
                while chars.peek().is_some_and(char::is_ascii_alphabetic) {
                    word.push(chars.next().unwrap());
                }
                if !matches!(
                    word.as_str(),
                    "frac"
                        | "sqrt"
                        | "sum"
                        | "prod"
                        | "infty"
                        | "int"
                        | "alpha"
                        | "beta"
                        | "gamma"
                        | "delta"
                        | "epsilon"
                        | "varepsilon"
                        | "zeta"
                        | "eta"
                        | "theta"
                        | "vartheta"
                        | "iota"
                        | "kappa"
                        | "lambda"
                        | "mu"
                        | "nu"
                        | "xi"
                        | "pi"
                        | "varpi"
                        | "rho"
                        | "varrho"
                        | "sigma"
                        | "varsigma"
                        | "tau"
                        | "upsilon"
                        | "phi"
                        | "varphi"
                        | "chi"
                        | "psi"
                        | "omega"
                        | "Gamma"
                        | "Delta"
                        | "Theta"
                        | "Lambda"
                        | "Xi"
                        | "Pi"
                        | "Sigma"
                        | "Upsilon"
                        | "Phi"
                        | "Psi"
                        | "Omega"
                        | "times"
                        | "cdot"
                        | "pm"
                        | "le"
                        | "ge"
                        | "neq"
                        | "approx"
                        | "sin"
                        | "cos"
                        | "log"
                        | "lim"
                        | "to"
                        | "in"
                        | "mathbb"
                        | "mathrm"
                        | "mathbf"
                ) {
                    return false;
                }
            }
            _ if c.is_ascii_alphanumeric() || " .,+-*/=<>:;()[]^_|!".contains(c) => (),
            _ => return false,
        }
    }
    depth == 0
}

fn draw(tex: &mut String, i: &Item, image: Option<(String, assets::ImageInfo)>) -> Result<()> {
    let (w, h) = (i.w, i.h);
    let (cx, cy) = (w / 2., h / 2.);
    let fill = if i.fill == "none" {
        "none"
    } else {
        writeln!(tex, "\\definecolor{{itemfill}}{{HTML}}{{{}}}", &i.fill[1..])?;
        "itemfill"
    };
    writeln!(
        tex,
        r"\definecolor{{ink}}{{HTML}}{{{}}}
\begin{{scope}}[shift={{({:.5},{:.5})}},rotate={:.5},transform shape]
\begin{{scope}}[shift={{({:.5},{:.5})}}]
\clip (0,0) rectangle ({w:.5},{h:.5});",
        &i.color[1..],
        i.x + cx,
        i.y + cy,
        -i.rotate,
        -cx,
        -cy
    )?;
    match i.kind.as_str() {
        "arrow" => writeln!(
            tex,
            r"\draw[ink,fill={fill}] (0,{:.5}) -- ({:.5},{:.5}) -- ({:.5},0) -- ({w:.5},{cy:.5}) -- ({:.5},{h:.5}) -- ({:.5},{:.5}) -- (0,{:.5}) -- cycle;",
            h * 0.3,
            w * 0.7,
            h * 0.3,
            w * 0.7,
            w * 0.7,
            w * 0.7,
            h * 0.7,
            h * 0.7
        )?,
        "rect" => writeln!(
            tex,
            r"\draw[ink,fill={fill}] (0,0) rectangle ({w:.5},{h:.5});"
        )?,
        "highlight" => writeln!(
            tex,
            r"\fill[{},opacity=0.35] (0,0) rectangle ({w:.5},{h:.5});",
            if fill == "none" { "ink" } else { fill }
        )?,
        _ if fill != "none" => writeln!(tex, r"\fill[{fill}] (0,0) rectangle ({w:.5},{h:.5});")?,
        _ => (),
    }
    if let Some((name, info)) = image {
        let [l, t, r, b] = i.crop.unwrap_or_default();
        let (iw, ih) = (w / (1. - l - r), h / (1. - t - b));
        ensure!(
            iw <= 24000. && ih <= 24000.,
            "cropped image exceeds TeX dimension limit"
        );
        // Both output dimensions are explicit. Supply the full pixel box so
        // dvipdfmx's graphicx driver need not run extractbb for fresh assets.
        let graphic = format!(
            r"\includegraphics[bb=0 0 {} {},width={:.5}mm,height={:.5}mm]{{{name}}}",
            info.width,
            info.height,
            iw / 6.,
            ih / 6.
        );
        writeln!(
            tex,
            r"\node[anchor=north west,inner sep=0pt,outer sep=0pt] at ({:.5},{:.5}) {{{}}};",
            -iw * l,
            -ih * t,
            linked(&i.link, graphic)
        )?;
    } else if !i.text.is_empty() || matches!(i.kind.as_str(), "image" | "raw") {
        let content = match i.kind.as_str() {
            "math" if math(&i.text) => format!(r"\({}\)", i.text),
            "raw" | "math" => format!("【未変換】{}", escape(&i.text)),
            "image" => format!("【画像未添付】{}", escape(&i.text)),
            _ => prose(&i.text),
        };
        let bold = if i.bold { r"\bfseries " } else { "" };
        let style = match i.extra.get("format").and_then(Value::as_str) {
            Some("textit" | "emph") => r"\itshape ",
            Some("texttt") => r"\ttfamily ",
            _ => "",
        };
        let size = i.font_size * 72.27 / 152.4;
        // Give top-anchored runs a common first baseline even when a run
        // contains only short glyphs. Keep tight, explicitly sized boxes intact.
        let strut = if h >= i.font_size * 1.2 {
            r"\strut "
        } else {
            ""
        };
        writeln!(
            tex,
            r"\node[anchor=north west,inner sep=0pt,outer sep=0pt,text=ink,text width={:.5}mm,align={}] at (0,0) {{\fontsize{{{size:.3}}}{{{:.3}}}\selectfont {bold}{style}{strut}{}}};",
            w / 6.,
            i.align,
            size * 1.2,
            linked(&i.link, content)
        )?;
    }
    tex.push_str("\\end{scope}\n\\end{scope}\n");
    Ok(())
}

fn linked(link: &str, content: String) -> String {
    if link.is_empty() {
        content
    } else {
        format!("\\href{{{}}}{{{content}}}", escape_tex(link, false))
    }
}
