//! Static hyperref options. Keep paint separate from reference text and
//! labels, even when the author edits or renumbers a target.
use super::{group, jsclasses, option, strip_comments, theme};

pub(super) fn options<'a>(command: &str, tail: &'a str) -> Option<&'a str> {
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

pub(super) fn bookmarks(preamble: &str) -> Option<String> {
    if !preamble.contains("bookmarks") && !preamble.contains("tocdepth") {
        return None;
    }
    let clean = strip_comments(preamble);
    let mut numbered = false;
    let mut opened = false;
    let mut depth = None;
    let mut level = None;
    let mut toc = None;
    let mut class = "";
    let rank = |s: &str| s.parse::<i8>().ok().filter(|n| (-1..=8).contains(n));
    for (name, tail) in jsclasses::preamble_commands(&clean) {
        if name == "documentclass" {
            class = group(super::skip_option(tail)).map_or("", |p| p.0.trim());
        }
        if name == "setcounter" {
            if let Some((value, _)) = group(tail)
                .filter(|p| p.0.trim() == "tocdepth")
                .and_then(|p| group(p.1))
            {
                toc = rank(value.trim());
            }
        }
        let Some(keys) = options(name, tail) else {
            continue;
        };
        for setting in jsclasses::key_values(keys) {
            let (key, value) = setting.split_once('=').unwrap_or((setting, "true"));
            let value = value.trim();
            let value = group(value)
                .filter(|(_, s)| s.trim().is_empty())
                .map_or(value, |p| p.0.trim());
            match key.trim() {
                "bookmarksnumbered" => numbered = value == "true",
                "bookmarksopen" => opened = value == "true",
                "bookmarksopenlevel" => level = rank(value).filter(|n| *n >= 0),
                "bookmarksdepth" => {
                    depth = match value {
                        "part" if class.ends_with("book") || class.ends_with("report") => Some(-1),
                        "part" | "chapter" => Some(0),
                        "section" => Some(1),
                        "subsection" => Some(2),
                        "subsubsection" => Some(3),
                        "paragraph" => Some(4),
                        "subparagraph" => Some(5),
                        _ => rank(value),
                    }
                }
                _ => (),
            }
        }
    }
    let mut args = Vec::new();
    if numbered {
        args.push("numbered=true".to_owned());
    }
    // hyperref inherits tocdepth unless bookmarksdepth was set.
    let default = (opened || numbered).then(|| jsclasses::contents_depth(class) as i8);
    if let Some(depth) = depth.or(toc).or(default) {
        args.push(if depth < 0 {
            "depth = -1".into()
        } else {
            format!("depth={depth}")
        });
    }
    if opened {
        args.push(format!("open={}", level.unwrap_or(8)));
    }
    (!args.is_empty()).then(|| format!("\\bookmarks({})", args.join(", ")))
}

#[test]
fn bookmark_levels_follow_the_class_and_explicit_overrides() {
    for (source, expected) in [
        (
            r"\documentclass{ltjsarticle}\usepackage[bookmarksnumbered]{hyperref}",
            r"\bookmarks(numbered=true, depth=2)",
        ),
        (
            r"\documentclass{jsbook}\hypersetup{bookmarksdepth=part}",
            r"\bookmarks(depth = -1)",
        ),
        (
            r"\usepackage[bookmarksdepth=subsection]{hyperref}\setcounter{tocdepth}{1}",
            r"\bookmarks(depth=2)",
        ),
        (
            r"\setcounter{tocdepth}{2}\newcommand{\extra}{\setcounter{tocdepth}{5}}",
            r"\bookmarks(depth=2)",
        ),
    ] {
        assert_eq!(bookmarks(source).as_deref(), Some(expected), "{source}");
    }
}

#[test]
fn outline_preferences_do_not_depend_on_link_colours() {
    assert_eq!(
        bookmarks(
            r"\usepackage[bookmarksnumbered]{hyperref}
        \hypersetup{bookmarksopen=true,bookmarksopenlevel=2,bookmarksdepth={3}}"
        )
        .as_deref(),
        Some(r"\bookmarks(numbered=true, depth=3, open=2)")
    );
    assert_eq!(
        bookmarks(r"\hypersetup{bookmarksopenlevel=2,bookmarksdepth=\macro}"),
        None
    );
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
