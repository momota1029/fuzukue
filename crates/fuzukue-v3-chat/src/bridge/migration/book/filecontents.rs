//! A self-contained TeX submission may declare a database before the
//! document class. Interpret only bibliography data, entirely in memory.
use super::super::syntax::{command, group, option};
use super::{bibliography, project_component, Book, Project, Result};
use std::borrow::Cow;

pub(super) struct Database {
    contents: Option<String>,
    overwrite: bool,
    nosearch: bool,
}

impl Book {
    fn jobname<'a>(&self, name: &'a str) -> Cow<'a, str> {
        let name = name.trim().trim_start_matches("./");
        if let Some(("jobname", rest)) = command(name) {
            let entry = fuzukue_v3::leaf(&self.stack[0]);
            let job = entry.rsplit_once('.').map_or(entry, |(stem, _)| stem);
            Cow::Owned(format!("{job}{}", rest.trim_start()))
        } else {
            Cow::Borrowed(name)
        }
    }

    pub(super) fn embedded_database<'s>(&mut self, s: &'s str) -> Option<&'s str> {
        let ("begin", tail) = command(s)? else {
            return None;
        };
        let (kind @ ("filecontents" | "filecontents*"), tail) = group(tail)? else {
            return None;
        };
        let (flags, tail) = option(tail).unwrap_or(("", tail));
        let mut overwrite = false;
        let mut nosearch = false;
        for flag in flags.split(',').map(str::trim) {
            match flag {
                "force" | "overwrite" => overwrite = true,
                "nosearch" => nosearch = true,
                "" | "noheader" | "nowarn" => {}
                _ => return None,
            }
        }
        let (name, tail) = group(tail)?;
        let name = self.jobname(name);
        if !name.to_ascii_lowercase().ends_with(".bib")
            || name.contains(['{', '}', '#', '%'])
            || !name
                .split('/')
                .all(|p| project_component(p) && !p.eq_ignore_ascii_case("reference"))
        {
            return None;
        }
        let (header, body) = tail.split_once('\n')?;
        if !header.trim().is_empty() && !header.trim_start().starts_with('%') {
            return None;
        }
        let (contents, after) = body.split_once(&format!("\\end{{{kind}}}"))?;
        let end = contents.rfind('\n').map_or(0, |i| i + 1);
        if !contents[end..].trim().is_empty() {
            return None;
        }
        if overwrite || !self.embedded.contains_key(&*name) {
            self.embedded.insert(
                name.into_owned(),
                Database {
                    contents: Some(contents[..end].to_owned()),
                    overwrite,
                    nosearch,
                },
            );
        }
        Some(after)
    }

    // Ordinary filecontents defers to an existing file. With [overwrite]
    // the embedded text wins even if a previous TeX run left an old copy.
    // Never create the named file or change an existing one.
    pub(super) fn database_path(
        &mut self,
        project: &Project,
        name: &str,
    ) -> Result<Option<String>> {
        let name = self.jobname(name);
        let mut key = name.to_string();
        if !key.to_ascii_lowercase().ends_with(".bib") {
            key.push_str(".bib");
        }
        let Some(db) = self.embedded.get(&key) else {
            return self.relative(project, &name, ".bib").map(Some);
        };
        if !db.overwrite {
            let file = if db.nosearch {
                self.stack[0]
                    .rsplit_once('/')
                    .map_or_else(|| key.clone(), |(dir, _)| format!("{dir}/{key}"))
            } else {
                self.relative(project, &key, ".bib")?
            };
            if self.buffers.contains_key(&file) {
                return Ok(Some(file));
            }
            match project.resolve(&file) {
                Ok(_) => return Ok(Some(file)),
                Err(e)
                    if e.downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                {
                    self.waiting.insert(&file);
                }
                Err(e) => return Err(e),
            }
        }
        if let Some(text) = self
            .embedded
            .get_mut(&key)
            .and_then(|db| db.contents.take())
        {
            self.bib
                .push_str(&bibliography(text.trim_start_matches('\u{feff}')));
            self.bib.push('\n');
        }
        Ok(None)
    }
}
