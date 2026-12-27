//! Only read literal dependencies inside this project. A style contributes
//! declarations in TeX load order; its implementation is never a manuscript.
use super::super::{
    normalize,
    syntax::{branch, option},
};
use super::{command, group, opaque, project_component, Book, Project, Result};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Styles {
    pub loaded: BTreeSet<String>,
    pub warnings: BTreeSet<String>,
    dirs: Vec<String>,
    switches: std::collections::BTreeMap<String, bool>,
    setters: std::collections::BTreeMap<String, usize>,
    base: Option<(String, String)>,
    probes: usize,
    bytes: usize,
    skipped: BTreeSet<String>,
}

fn options(t: &str) -> &str {
    option(t).map_or("", |p| p.0)
}

fn package<'a>(cmd: &str, t: &'a str) -> Option<(&'static str, &'a str, &'a str)> {
    let ext = match cmd {
        "usepackage" | "RequirePackage" | "RequirePackageWithOptions" => "sty",
        "documentclass" | "LoadClass" | "LoadClassWithOptions" => "cls",
        _ => return None,
    };
    let (names, tail) = group(option(t).map_or(t, |p| p.1))?;
    Some((ext, names, tail))
}

fn safe(s: &str) -> bool {
    s.len() <= 1024
        && !s.contains(['{', '}', '%', '#', '~'])
        && s.split('/').all(|p| {
            matches!(p, "." | ".." | ".agents")
                || project_component(p) && !p.eq_ignore_ascii_case("reference")
        })
}

// A common wrapper sets input@path inside the successful branch of a
// literal IfFileExists. Do not inspect branches that TeX would not select.
fn input_path(s: &str) -> Option<(&str, &str)> {
    let body = s.trim_start().strip_prefix(r"\input@path")?;
    group(body)
}

// Keep the active path directive together with the selected graphicspath.
// Otherwise a missing directory in the inactive branch can win an image lookup.
fn conditional(t: &str) -> Option<(&str, &str, &str, &str)> {
    let (test, t) = group(t)?;
    let (yes, t) = group(t)?;
    let (no, tail) = group(t)?;
    let test = test.trim().trim_start_matches("./");
    (safe(test) && matches!(test.rsplit('.').next(), Some("sty" | "cls" | "def")))
        .then_some((test, yes, no, tail))
}

fn theme<'a>(cmd: &str, t: &'a str) -> Option<(String, &'a str)> {
    let prefix = match cmd {
        "usetheme" => "beamertheme",
        "usecolortheme" => "beamercolortheme",
        "usefonttheme" => "beamerfonttheme",
        "useinnertheme" => "beamerinnertheme",
        "useoutertheme" => "beameroutertheme",
        _ => return None,
    };
    let (names, tail) = group(option(t).map_or(t, |p| p.1))?;
    if names.len() > 2048 {
        return None;
    }
    Some((
        names
            .split(',')
            .filter_map(|raw| {
                let name = raw.trim();
                (safe(name) && !name.contains('/')).then(|| format!("{prefix}{name}"))
            })
            .collect::<Vec<_>>()
            .join(","),
        tail,
    ))
}

fn style_input(t: &str) -> Option<(&str, &str, &str)> {
    let t = t.trim_start();
    let (path, tail) = group(t).or_else(|| {
        let end = t
            .find(|c: char| c.is_whitespace() || matches!(c, '\\' | '%' | '{' | '}'))
            .unwrap_or(t.len());
        (end > 0).then(|| t.split_at(end))
    })?;
    let path = path.trim();
    let ext = path.rsplit_once('.').map_or("tex", |p| p.1);
    (matches!(ext, "tex" | "inc" | "sty" | "cls" | "def") && !path.contains(','))
        .then_some((path, ext, tail))
}

fn class_source(class: &str, options: &str, args: &str) -> String {
    let outer = option(args).map(|p| p.0).unwrap_or("");
    let options = [options, outer]
        .into_iter()
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join(",");
    if options.is_empty() {
        format!("\\documentclass{{{class}}}")
    } else {
        format!("\\documentclass[{options}]{{{class}}}")
    }
}

impl Book {
    fn set_style_dirs(&mut self, mut dirs: &str) {
        self.styles.dirs.clear();
        while let Some((raw, next)) = group(dirs) {
            let dir = raw.trim().trim_start_matches("./").trim_end_matches('/');
            if safe(dir) && self.styles.dirs.len() < 16 {
                self.styles.dirs.push(dir.to_owned());
            }
            dirs = next;
        }
    }

    pub(super) fn style_command<'a>(
        &mut self,
        project: &Project,
        source: &'a str,
        cmd: &str,
        t: &'a str,
    ) -> Result<Option<(&'a str, Option<String>)>> {
        if let Some((dirs, after)) = (cmd == "def").then(|| input_path(t)).flatten() {
            self.set_style_dirs(dirs);
            return Ok(Some((after, None)));
        }
        let folder = self
            .stack
            .last()
            .and_then(|p| p.rsplit_once('/'))
            .map_or("", |s| s.0)
            .to_owned();
        let mut out = String::new();
        if let Some((test, yes, no, tail)) =
            (cmd == "IfFileExists").then(|| conditional(t)).flatten()
        {
            let yes = normalize::strip_comments(yes);
            let no = normalize::strip_comments(no);
            // Only expand wrappers that select a package or search path.
            // Leave other conditionals to the document scanner.
            if !command(yes.trim_start()).is_some_and(|(cmd, t)| {
                matches!(cmd, "usepackage" | "RequirePackage" | "graphicspath")
                    || cmd == "def" && input_path(t).is_some()
                    || cmd == "input"
                        && style_input(t)
                            .is_some_and(|(_, ext, _)| matches!(ext, "sty" | "def" | "cls"))
            }) {
                return Ok(None);
            }
            let side = if self.style_path(project, &folder, test).is_some() {
                yes
            } else {
                no
            };
            self.style_block(project, &folder, &side, "", 0, &mut out)?;
            return Ok(Some((tail, Some(out))));
        }
        if let Some((file, ext, after)) = (cmd == "input")
            .then(|| style_input(t))
            .flatten()
            .filter(|(_, ext, _)| matches!(*ext, "sty" | "cls" | "def"))
        {
            let loaded = self.styles.loaded.len();
            self.load_packages(project, &folder, file, ext, "", 0, &mut out)?;
            if loaded == self.styles.loaded.len()
                && !self.styles.loaded.iter().any(|name| name.ends_with(file))
            {
                self.styles
                    .warnings
                    .insert(format!("スタイルを読み込めません: {file}"));
            }
            return Ok(Some((after, Some(out))));
        }
        let tail = if let Some((ext, names, tail)) = package(cmd, t) {
            self.load_packages(project, &folder, names, ext, options(t), 0, &mut out)?;
            tail
        } else if let Some((names, tail)) = theme(cmd, t) {
            self.load_packages(project, &folder, &names, "sty", options(t), 0, &mut out)?;
            tail
        } else {
            return Ok(None);
        };
        let class = if cmd == "documentclass" {
            self.styles.base.take()
        } else {
            None
        };
        if class.is_none() && out.is_empty() {
            return Ok(Some((tail, None)));
        }
        let original = &source[..source.len() - tail.len()];
        let mut replacement = class.map_or_else(
            || original.to_owned(),
            |(name, options)| class_source(&name, &options, t),
        );
        replacement.push_str(&out);
        Ok(Some((tail, Some(replacement))))
    }

    fn style_path(&mut self, project: &Project, folder: &str, name: &str) -> Option<String> {
        let entry = self
            .stack
            .first()
            .and_then(|p| p.rsplit_once('/'))
            .map_or("", |s| s.0);
        let relative = name.split('/').any(|component| component == "..");
        let candidates = [join(folder, name), join(entry, name)]
            .into_iter()
            .chain(
                self.styles
                    .dirs
                    .iter()
                    .filter(|_| !relative)
                    .map(|d| join(entry, &join(d, name))),
            )
            .chain([name.to_owned()]);
        let mut visited = BTreeSet::new();
        for path in candidates {
            let Some(path) = local_path(&path) else {
                continue;
            };
            if !visited.insert(path.clone()) {
                continue;
            }
            if self.styles.probes >= 2048 {
                self.styles
                    .warnings
                    .insert("ローカルのスタイルの探索上限に達しました".into());
                break;
            }
            self.styles.probes += 1;
            if project
                .resolve_input(&path, crate::bridge::InputKind::Style)
                .is_ok_and(|p| p.is_file())
            {
                return Some(path);
            }
        }
        // Missing system packages are normal. Only a literal local
        // directory indicates a style expected to arrive in the project.
        if name.contains('/') {
            for path in visited {
                self.waiting.absent(project, &path);
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn load_packages(
        &mut self,
        project: &Project,
        folder: &str,
        names: &str,
        ext: &str,
        requested: &str,
        depth: usize,
        out: &mut String,
    ) -> Result<()> {
        for raw in names.split(',') {
            if self.styles.probes >= 2048 {
                self.styles
                    .warnings
                    .insert("ローカルのスタイルの探索上限に達しました".into());
                break;
            }
            let name = raw.trim().trim_start_matches("./");
            if !safe(name) {
                continue;
            }
            let file = if name.ends_with(&format!(".{ext}")) {
                name.to_owned()
            } else {
                format!("{name}.{ext}")
            };
            let Some(path) = self.style_path(project, folder, &file) else {
                continue;
            };
            if self.styles.loaded.contains(&path) || self.styles.skipped.contains(&path) {
                continue;
            }
            if depth >= 16 || self.styles.loaded.len() + self.styles.skipped.len() >= 128 {
                self.styles
                    .warnings
                    .insert(format!("スタイルの依存関係を確認: {path}"));
                continue;
            }
            // Optional style files do not consume the manuscript's input
            // budget or turn an otherwise readable paper into a hard error.
            let source = self
                .buffers
                .get(&path)
                .cloned()
                .or_else(|| {
                    project
                        .input_bytes(&path, false, crate::bridge::InputKind::Style)
                        .ok()
                        .and_then(|bytes| String::from_utf8(bytes).ok())
                })
                .filter(|s| !s.contains('\0') && s.len() + self.styles.bytes <= 4 * 1024 * 1024);
            let Some(source) = source else {
                self.styles.skipped.insert(path.clone());
                self.styles.warnings.insert(format!(
                    "読み取れない、または容量を超えたスタイルを省略: {path}"
                ));
                continue;
            };
            self.styles.bytes += source.len();
            let revision = super::stamp(&source);
            if let Some(old) = self.files.insert(path.clone(), revision.clone()) {
                anyhow::ensure!(revision == old, "{path} が更新されました");
            }
            self.styles.loaded.insert(path.clone());
            let folder = path.rsplit_once('/').map_or("", |p| p.0);
            let source = normalize::strip_comments(&source);
            self.style_block(project, folder, &source, requested, depth + 1, out)?;
        }
        Ok(())
    }

    fn style_block(
        &mut self,
        project: &Project,
        folder: &str,
        mut rest: &str,
        requested: &str,
        depth: usize,
        out: &mut String,
    ) -> Result<()> {
        if depth > 16 {
            self.styles
                .warnings
                .insert("スタイルの入れ子が深すぎます".into());
            return Ok(());
        }
        // Interpret finite, declared option actions only in their own package.
        // The selected declarations and switches are also needed by macros
        // expanded later, inside the manuscript.
        let mut actions = Vec::new();
        let opts = requested
            .split(',')
            .map(str::trim)
            .take(256)
            .collect::<Vec<_>>();
        while !rest.is_empty() {
            if let Some(after) = opaque(rest) {
                rest = after;
                continue;
            }
            if let Some((cmd, t)) = command(rest) {
                if cmd == "endinput" {
                    break;
                }
                if cmd == "DeclareOption" {
                    if let Some((_, tail)) = t.strip_prefix('*').and_then(group) {
                        rest = tail;
                        continue;
                    }
                    if let Some((name, body, tail)) = group(t)
                        .and_then(|(name, t)| group(t).map(|(body, tail)| (name, body, tail)))
                    {
                        if let Some(i) = opts.iter().position(|s| *s == name.trim()) {
                            if actions.len() < 256 {
                                actions.push((i, body));
                            }
                        }
                        rest = tail;
                        continue;
                    }
                }
                if cmd == "ProcessOptions" {
                    rest = if let Some(tail) = t.strip_prefix('*') {
                        actions.sort_by_key(|p| p.0);
                        tail
                    } else {
                        t
                    };
                    for (_, body) in actions.drain(..) {
                        self.style_block(project, folder, body, requested, depth + 1, out)?;
                    }
                    continue;
                }
                if let Some((flag, after)) = (cmd == "newif")
                    .then(|| command(t.trim_start()))
                    .flatten()
                    .and_then(|(name, tail)| {
                        name.strip_prefix("if")
                            .filter(|f| !f.is_empty())
                            .map(|f| (f, tail))
                    })
                {
                    self.styles.switches.insert(flag.into(), false);
                    out.push_str(&format!("\n\\newif\\if{flag}\n"));
                    rest = after;
                    continue;
                }
                if let Some(value) = cmd
                    .strip_suffix("true")
                    .or_else(|| cmd.strip_suffix("false"))
                    .and_then(|flag| self.styles.switches.get_mut(flag))
                {
                    *value = cmd.ends_with("true");
                    out.push_str(&format!("\n\\{cmd}\n"));
                    rest = t;
                    continue;
                }
                if let Some(&take) = cmd
                    .strip_prefix("if")
                    .and_then(|f| self.styles.switches.get(f))
                {
                    if let Some((yes, no, after)) = branch(t, &self.styles.switches) {
                        self.style_block(
                            project,
                            folder,
                            if take { yes } else { no },
                            requested,
                            depth + 1,
                            out,
                        )?;
                        rest = after;
                        continue;
                    }
                }
                if let Some((ext, names, after)) = package(cmd, t) {
                    if matches!(cmd, "LoadClass" | "LoadClassWithOptions")
                        && matches!(
                            names.trim(),
                            "article"
                                | "report"
                                | "book"
                                | "amsart"
                                | "jsarticle"
                                | "jsbook"
                                | "jsreport"
                                | "beamer"
                                | "ltjsarticle"
                                | "ltjsbook"
                                | "ltjsreport"
                                | "bxjsarticle"
                                | "bxjsbook"
                                | "bxjsreport"
                        )
                    {
                        let opts = option(t).map_or("", |p| p.0);
                        self.styles.base = Some((names.trim().into(), opts.into()));
                    } else if ext == "sty" {
                        // Expose class-local package options to the ordinary
                        // layout readers (geometry, font selection, ...).
                        out.push_str("\n\\usepackage");
                        out.push_str(&t[..t.len() - after.len()]);
                        out.push('\n');
                    }
                    let opts =
                        if matches!(cmd, "RequirePackageWithOptions" | "LoadClassWithOptions") {
                            requested
                        } else {
                            options(t)
                        };
                    self.load_packages(project, folder, names, ext, opts, depth, out)?;
                    rest = after;
                } else if let Some((names, after)) = theme(cmd, t) {
                    out.push('\n');
                    out.push_str(&rest[..rest.len() - after.len()]);
                    out.push('\n');
                    self.load_packages(project, folder, &names, "sty", options(t), depth, out)?;
                    rest = after;
                } else if let Some((dirs, after)) = (cmd == "def").then(|| input_path(t)).flatten()
                {
                    self.set_style_dirs(dirs);
                    rest = after;
                } else if let Some((file, ext, after)) =
                    (cmd == "input").then(|| style_input(t)).flatten()
                {
                    self.load_packages(project, folder, file, ext, "", depth, out)?;
                    rest = after;
                } else if let Some((test, yes, no, after)) =
                    (cmd == "IfFileExists").then(|| conditional(t)).flatten()
                {
                    let side = if self.style_path(project, folder, test).is_some() {
                        yes
                    } else {
                        no
                    };
                    self.style_block(project, folder, side, requested, depth + 1, out)?;
                    rest = after;
                } else if let Some(after) = normalize::style_declaration(rest) {
                    if let Some((key, arity)) = normalize::style_setter(rest) {
                        self.styles.setters.insert(key.into(), arity);
                    }
                    out.push('\n');
                    out.push_str(&rest[..rest.len() - after.len()]);
                    out.push('\n');
                    rest = after;
                } else if let Some(after) = self
                    .styles
                    .setters
                    .get(cmd)
                    .and_then(|n| (0..*n).try_fold(t, |s, _| group(s).map(|p| p.1)))
                {
                    out.push('\n');
                    out.push_str(&rest[..rest.len() - after.len()]);
                    out.push('\n');
                    rest = after;
                } else {
                    rest = t
                }
            } else if rest.starts_with('{') {
                let Some((_, after)) = group(rest) else { break };
                rest = after;
            } else {
                rest = &rest[rest.chars().next().unwrap().len_utf8()..];
            }
        }
        Ok(())
    }
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    }
}

// Shared styles often sit next to a directory of manuscripts. Resolve
// relative names before probing and deduplicate the normalized paths.
// No parent component is ever passed to the filesystem.
fn local_path(path: &str) -> Option<String> {
    if path.len() > 4096 {
        return None;
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "." => (),
            ".." => {
                parts.pop()?;
            }
            ".agents" if parts.is_empty() => parts.push(part),
            p if project_component(p) && !p.eq_ignore_ascii_case("reference") => parts.push(p),
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}
