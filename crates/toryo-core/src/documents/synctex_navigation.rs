//! SyncTeX navigation runs on the agent's blocking document worker.
use super::*;
use crate::synctex;
use fuzukue_server_protocol::{
    PdfRevision, PdfSourceLocation, SourceCard, SourcePdfLocation, ENVIRONMENT_DOCUMENT_ROOT,
};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    path::Component,
    process::{Command, Stdio},
};

mod cards;

fn regular(path: &Path) -> Result<u64, Error> {
    let meta = fs::symlink_metadata(path).map_err(read_error)?;
    if !meta.is_file() {
        return Err(Error::OutsideWorkspace);
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(Error::DocumentTooLarge);
    }
    Ok(meta.len())
}

fn hash(path: &Path) -> Result<String, Error> {
    let len = regular(path)?;
    let mut digest = Sha256::new();
    if io::copy(&mut File::open(path)?.take(MAX_FILE_BYTES + 1), &mut digest)? != len {
        return Err(Error::DocumentRevisionChanged);
    }
    Ok(format!("{:x}", digest.finalize()))
}

// Never let synctex pick a different sibling by mtime, or follow a link.
fn sidecar(pdf: &Path) -> Result<PathBuf, Error> {
    let mut found = None;
    for ext in ["synctex.gz", "synctex", "synctex(busy)", "synctex.gz(busy)"] {
        let path = pdf.with_extension(ext);
        match regular(&path) {
            Err(Error::NotFound) => continue,
            Err(e) => return Err(e),
            Ok(_) if found.is_some() || ext.ends_with("(busy)") => {
                return Err(Error::DocumentRevisionChanged)
            }
            Ok(_) => found = Some(path),
        }
    }
    found.ok_or(Error::NotFound)
}

struct Index {
    pages: usize,
    inputs: Vec<PathBuf>,
}

impl Index {
    // A partial gzip stream, missing postamble or unfinished sheet is not a build.
    fn parse(input: impl Read) -> Option<Self> {
        let mut input = BufReader::new(input.take(MAX_FILE_BYTES * 8));
        let mut buf = Vec::new();
        let mut pages = 0;
        let mut sheet = false;
        let mut content = false;
        let mut postamble = false;
        let mut complete = false;
        let mut inputs = Vec::new();
        input.by_ref().take(1024).read_until(b'\n', &mut buf).ok()?;
        if !buf.starts_with(b"SyncTeX Version:") {
            return None;
        }
        loop {
            buf.clear();
            if input
                .by_ref()
                .take(1024 * 1024)
                .read_until(b'\n', &mut buf)
                .ok()?
                == 0
            {
                break;
            }
            if buf.len() == 1024 * 1024 {
                return None;
            }
            let line = std::str::from_utf8(&buf).ok()?.trim_end();
            if let Some(file) = line.strip_prefix("Input:") {
                inputs.push(PathBuf::from(file.split_once(':')?.1));
            } else if line == "Content:" {
                content = true;
            } else if let Some(n) = line.strip_prefix('{') {
                if !content || postamble || sheet || n.parse::<usize>().ok()? != pages + 1 {
                    return None;
                }
                sheet = true;
            } else if let Some(n) = line.strip_prefix('}') {
                if !sheet || n.parse::<usize>().ok()? != pages + 1 {
                    return None;
                }
                pages += 1;
                sheet = false;
            } else if line == "Postamble:" {
                postamble = !sheet && pages > 0;
            } else if line == "Post scriptum:" {
                complete = postamble;
            }
        }
        (complete && !sheet && pages > 0 && !inputs.is_empty()).then_some(Self { pages, inputs })
    }

    fn read(path: &Path) -> Option<Self> {
        if path.extension()? != "gz" {
            return Self::parse(File::open(path).ok()?);
        }
        // Pass a file descriptor, not a name that gzip could expand.
        let mut gzip = Command::new("gzip")
            .arg("-dc")
            .stdin(File::open(path).ok()?)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let index = Self::parse(gzip.stdout.take()?);
        gzip.wait().ok()?.success().then_some(index)?
    }
}

/// Validate the finished sheet set and TeX output record against the same
/// PDF we stream. Check both hashes again after inspecting the artifacts.
pub(super) fn completed_build(pdf: &Path, revision: &str) -> Option<PdfRevision> {
    let sync = sidecar(pdf).ok()?;
    let synctex_sha256 = hash(&sync).ok()?;
    let index = Index::read(&sync)?;
    let info = Command::new("pdfinfo").arg(pdf).output().ok()?;
    let pages = synctex::field(&String::from_utf8_lossy(&info.stdout), "Pages:")?
        .trim()
        .parse::<usize>()
        .ok()?;
    if !info.status.success() || pages != index.pages {
        return None;
    }
    let primary = index.inputs.first()?;
    let log = pdf.with_extension("log");
    match regular(&log) {
        Ok(_) => {
            let log = fs::read(&log).ok()?;
            let log = String::from_utf8_lossy(&log);
            // The engine records the root after "**". Check it separately
            // from the job name, which may be overridden by -jobname.
            if let Some(name) = synctex::field(&log, "**").map(|s| s.trim().trim_matches('"')) {
                let source = Path::new(name);
                if source.extension().is_some_and(|e| e == "tex")
                    && source.file_name() != primary.file_name()
                {
                    return None;
                }
            }
            let record = log.rsplit_once("Output written on ")?.1;
            let (output, stats) = record.split_once(" (")?;
            let output = Path::new(output.trim_matches('"'));
            // upLaTeX / dvipdfmx and XeTeX can report the intermediate
            // size, which must never be compared to the final PDF size.
            if output.file_stem() != pdf.file_stem() || !stats.starts_with(&format!("{pages} page"))
            {
                return None;
            }
            match output.extension()?.to_str()? {
                "pdf"
                    if !stats.contains(" bytes)")
                        || stats.contains(&format!(" {} bytes)", regular(pdf).ok()?)) => {}
                "dvi" | "xdv" => {}
                _ => return None,
            }
        }
        Err(Error::NotFound) if primary.file_stem() == pdf.file_stem() => {}
        _ => return None,
    }
    if !Command::new("synctex")
        .arg("help")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?
        .success()
        || sidecar(pdf).ok()? != sync
        || hash(&sync).ok()? != synctex_sha256
        || hash(pdf).ok()? != revision
    {
        return None;
    }
    Some(PdfRevision {
        pdf_sha256: revision.into(),
        synctex_sha256,
    })
}

struct Build {
    root: PathBuf,
    pdf: PathBuf,
    index: Index,
}

impl Build {
    fn relative(&self, path: &Path) -> Result<String, Error> {
        let path = path
            .strip_prefix(&self.root)
            .map_err(|_| Error::OutsideWorkspace)?;
        Ok(path.to_str().ok_or(Error::InvalidInput)?.replace('\\', "/"))
    }

    // TeX records absolute paths, "./" and parent traversals. Normalize
    // relative to the compiler's directory, then enforce the document policy
    // on every component before opening a source or any of its metadata.
    fn resolve(&self, base: &Path, path: &Path) -> Result<PathBuf, Error> {
        let full = base.join(path);
        let mut local = PathBuf::new();
        for part in full
            .strip_prefix(&self.root)
            .map_err(|_| Error::OutsideWorkspace)?
            .components()
        {
            match part {
                Component::Normal(name) => local.push(name),
                Component::CurDir => {}
                Component::ParentDir if local.pop() => {}
                _ => return Err(Error::OutsideWorkspace),
            }
        }
        if local.as_os_str().is_empty() {
            return Ok(self.root.clone());
        }
        document_path(
            &self.root,
            &local
                .to_str()
                .ok_or(Error::InvalidInput)?
                .replace('\\', "/"),
        )
    }

    fn input(&self, path: &Path) -> Result<PathBuf, Error> {
        if path.is_absolute() {
            return self.resolve(&self.root, path);
        }
        let out = self.pdf.parent().ok_or(Error::InvalidInput)?;
        let main = self
            .index
            .inputs
            .first()
            .filter(|p| p.is_absolute())
            .and_then(|p| p.parent())
            .map(Path::to_owned)
            .or_else(|| self.manuscript_dir());
        for dir in [main.as_deref(), Some(out), out.parent(), Some(&self.root)]
            .into_iter()
            .flatten()
        {
            match self.resolve(dir, path) {
                Err(Error::NotFound) => continue,
                result => return result,
            }
        }
        Err(Error::NotFound)
    }

    fn reverse(&self, (page, x, y): (usize, f32, f32)) -> Result<PdfSourceLocation, Error> {
        if page >= self.index.pages {
            return Err(Error::InvalidInput);
        }
        let (file, line) = lookup(synctex::reverse(&self.root, &self.pdf, page, x, y))?;
        let file = self.input(Path::new(&file))?;
        regular(&file)?;
        if !self
            .index
            .inputs
            .iter()
            .any(|p| self.input(p).as_ref() == Ok(&file))
        {
            return Err(Error::NotFound);
        }
        self.source_hit(&file, line)
    }

    fn forward(
        &self,
        (file, line, column): (&str, u64, Option<u64>),
    ) -> Result<SourcePdfLocation, Error> {
        if line == 0 || column == Some(0) {
            return Err(Error::InvalidInput);
        }
        let source = document_path(&self.root, file)?;
        regular(&source)?;
        let (source, mapped) = self.pdf_input(&source, line)?;
        // synctex view also matches basenames. Don't accept a result for
        // an unrelated document with the same name.
        let input = self
            .index
            .inputs
            .iter()
            .find(|path| self.input(path).as_ref() == Ok(&source))
            .ok_or(Error::NotFound)?;
        let column = if mapped == line && self.relative(&source)? == file {
            column.unwrap_or(1)
        } else {
            1
        };
        let hit = lookup(synctex::forward_location(
            &self.root,
            &self.pdf,
            input,
            usize::try_from(mapped).map_err(|_| Error::InvalidInput)?,
            column,
        ))?;
        if hit.page >= self.index.pages {
            return Err(Error::NotFound);
        }
        Ok(hit)
    }
}

fn lookup<T>(query: impl std::future::Future<Output = anyhow::Result<T>>) -> Result<T, Error> {
    let run = async {
        tokio::time::timeout(std::time::Duration::from_secs(10), query)
            .await
            .map_err(|_| Error::Unavailable)?
            .map_err(|_| Error::NotFound)
    };
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => handle.block_on(run),
        Err(_) => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(run),
    }
}

impl ToryoCore {
    fn with_build<T>(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        path: &str,
        expected: PdfRevision,
        stale: T,
        query: impl FnOnce(&Build) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let pdf = self.resolve_document_path(actor, workspace, path)?;
        if binary_type(&pdf) != Some("application/pdf") {
            return Err(Error::InvalidInput);
        }
        let root = if workspace.0 == ENVIRONMENT_DOCUMENT_ROOT {
            let parent = pdf.parent().ok_or(Error::InvalidInput)?;
            let build = parent
                .ancestors()
                .find(|p| p.ends_with("build/entries"))
                .and_then(Path::parent)
                .or_else(|| parent.ends_with("build").then_some(parent));
            build.and_then(Path::parent).unwrap_or(parent).to_owned()
        } else {
            self.document_root(actor, workspace)?
        };
        let current = || -> Result<PathBuf, Error> {
            if hash(&pdf)? != expected.pdf_sha256 {
                return Err(Error::DocumentRevisionChanged);
            }
            let sync = sidecar(&pdf)?;
            if hash(&sync)? != expected.synctex_sha256 {
                return Err(Error::DocumentRevisionChanged);
            }
            Ok(sync)
        };
        let sync = match current() {
            Err(Error::DocumentRevisionChanged) => return Ok(stale),
            result => result?,
        };
        let result = Index::read(&sync).ok_or(Error::NotFound).and_then(|index| {
            query(&Build {
                root,
                pdf: pdf.clone(),
                index,
            })
        });
        if self.resolve_document_path(actor, workspace, path).as_ref() != Ok(&pdf)
            || current().as_ref() != Ok(&sync)
        {
            return Ok(stale);
        }
        result
    }

    pub(crate) fn locate_pdf(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        path: &str,
        revision: PdfRevision,
        point: (usize, f32, f32),
    ) -> Result<PdfSourceLocation, Error> {
        let stale = PdfSourceLocation {
            file: String::new(),
            line: 0,
            column: None,
            card: None,
            stale: true,
        };
        self.with_build(actor, workspace, path, revision, stale, |build| {
            build.reverse(point)
        })
    }

    pub(crate) fn locate_source_in_pdf(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        path: &str,
        revision: PdfRevision,
        source: (&str, u64, Option<u64>),
    ) -> Result<SourcePdfLocation, Error> {
        let origin = 0f32.try_into().unwrap();
        let stale = SourcePdfLocation {
            page: 0,
            x: origin,
            y: origin,
            width: None,
            height: None,
            stale: true,
        };
        self.with_build(actor, workspace, path, revision, stale, |build| {
            build.forward(source)
        })
    }
}

#[cfg(test)]
mod tests;
