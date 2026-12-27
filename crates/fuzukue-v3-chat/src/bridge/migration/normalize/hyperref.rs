//! Static hyperref options. Keep paint separate from reference text and
//! labels, even when the author edits or renumbers a target.
use super::{group, jsclasses, option, strip_comments, theme};

fn options<'a>(command: &str, tail: &'a str) -> Option<&'a str> {
    let (keys, rest) = match command {
        "hypersetup" => return group(tail).map(|p| p.0),
        "PassOptionsToPackage" => group(tail)?,
        "usepackage" | "RequirePackage" => option(tail)?,
        _ => return None,
    };
    let names = group(rest)?.0;
    names
        .split(',')
        .any(|name| name.trim() == "hyperref")
        .then_some(keys)
}

pub(super) fn colors(preamble: &str) -> Option<String> {
    if !preamble.contains("colorlinks") {
        return None;
    }
    let clean = strip_comments(preamble);
    let mut enabled = false;
    let mut palette = ["red", "green", "magenta"];
    let mut toc = "section";
    for (name, tail) in jsclasses::preamble_commands(&clean) {
        let Some(keys) = options(name, tail) else {
            continue;
        };
        for setting in jsclasses::key_values(keys) {
            let (key, value) = setting.split_once('=').unwrap_or((setting, "true"));
            let value = value.trim();
            let value = group(value)
                .filter(|p| p.1.trim().is_empty())
                .map_or(value, |p| p.0.trim());
            match key.trim() {
                "colorlinks" => enabled = value.eq_ignore_ascii_case("true"),
                "hidelinks" => enabled = false,
                "linkcolor" => palette[0] = value,
                "citecolor" => palette[1] = value,
                "urlcolor" => palette[2] = value,
                "allcolors" => palette.fill(value),
                "linktoc" if matches!(value, "none" | "page" | "all" | "section") => toc = value,
                "linktocpage" => toc = if value == "true" { "page" } else { "section" },
                _ => {}
            }
        }
    }
    if !enabled {
        return None;
    }
    let [link, cite, url] = palette.map(|name| theme::color(&clean, name));
    let rgb = |[r, g, b]: [u8; 3]| format!("\"#{r:02x}{g:02x}{b:02x}\"");
    let mut args = vec![format!("link={}", rgb(link?))];
    if cite != link {
        args.push(format!("cite={}", rgb(cite?)));
    }
    if url != link {
        args.push(format!("url={}", rgb(url?)));
    }
    if toc != "section" {
        args.push(format!("toc=\"{toc}\""));
    }
    Some(format!("\\link_colors({})", args.join(", ")))
}

#[test]
fn package_and_setup_use_source_order_and_ignore_local_declarations() {
    let source = r"\definecolor{inkblue}{HTML}{004488}
\PassOptionsToPackage{colorlinks}{hyperref}
\RequirePackage[allcolors={blue!35!black}]{hyperref}
\hypersetup{pdftitle={A, B},urlcolor=inkblue,linktoc=all}
\newcommand{\hidden}{\hypersetup{hidelinks}}
% \hypersetup{hidelinks}";
    assert_eq!(
        colors(source).as_deref(),
        Some(r##"\link_colors(link="#000059", url="#004488", toc="all")"##)
    );
    assert!(colors(&format!("{source}\n\\hypersetup{{hidelinks}}")).is_none());
    assert!(colors(r"\usepackage[colorlinks]{other}").is_none());
    assert!(colors(r"\hypersetup{colorlinks,linkcolor=\computed}").is_none());
    assert!(colors(r"\hypersetup{linkcolor=red}").is_none());
    assert!(colors(r"\usepackage[colorlinks]{hyperref}\hypersetup{colorlinks=false}").is_none());
    assert_eq!(
        colors(r"\hypersetup{colorlinks=true,allcolors=teal}").as_deref(),
        Some(r##"\link_colors(link="#008080")"##)
    );
}
