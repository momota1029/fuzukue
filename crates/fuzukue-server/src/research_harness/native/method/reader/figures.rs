use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Cursor, ErrorKind, Read};
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use image::ImageFormat;

use super::super::check::passages::local_workspace;
use super::super::{hash, Root};
use super::{paths, translation};

const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SIDE: u32 = 8192;
const MAX_PIXELS: u64 = 16 * 1024 * 1024;

pub(in crate::research_harness::native::method) type Figures<'a> = HashMap<&'a str, Figure>;

pub(in crate::research_harness::native::method) struct Figure {
    pub bytes: Vec<u8>,
    pub digest: String,
    pub dimensions: (u32, u32),
    pub format: ImageFormat,
    pub inline_png: bool,
}

pub(super) struct FigureRoots<'a> {
    harness: &'a Path,
    workspace: &'a Path,
    allowed: Vec<PathBuf>,
}

impl<'a> FigureRoots<'a> {
    pub(super) fn new(root: &'a Root, args: &[&str]) -> Result<Self> {
        let harness = &root.path;
        let workspace = if args.is_empty() {
            harness
        } else {
            local_workspace(root)
        };
        let mut allowed = Vec::new();
        for &name in args {
            let path = (|| -> Result<PathBuf> {
                let dir = Path::new(name);
                let resolved = if dir.is_absolute() {
                    let relative = dir
                        .strip_prefix(workspace)
                        .context("outside the workspace")?;
                    let relative = if relative.as_os_str().is_empty() {
                        Path::new(".")
                    } else {
                        relative
                    };
                    paths::local(
                        workspace,
                        workspace,
                        &super::super::super::portable_path(relative),
                    )?
                } else {
                    paths::local(workspace, harness, name)?
                };
                ensure!(resolved.is_dir(), "expected an existing directory");
                Ok(resolved)
            })()
            .with_context(|| format!("READER-FIGURE-ROOT {name}"))?;
            allowed.push(path);
        }
        Ok(Self {
            harness,
            workspace,
            allowed,
        })
    }

    pub(super) fn resolve(&self, name: &str) -> Result<PathBuf> {
        let mut visited = Vec::new();
        let path = paths::walk_local(self.workspace, self.harness, name, |component| {
            visited.push(component.to_owned());
            Ok(())
        })?;
        let permitted = |path: &Path| {
            path.starts_with(self.harness) || self.allowed.iter().any(|dir| path.starts_with(dir))
        };
        ensure!(
            permitted(&path),
            "READER-PATH: figure directory requires --figure-root: {name}"
        );
        ensure!(
            path.starts_with(self.harness) || is_png(&path),
            "READER-PATH: figures outside the harness must be PNG: {name}"
        );
        for component in &visited {
            ensure!(
                permitted(component)
                    || path.starts_with(component)
                    || self.harness.starts_with(component),
                "READER-PATH: figure path crosses an unapproved directory: {name}"
            );
        }
        for component in visited {
            paths::checked(&component)?;
        }
        Ok(path)
    }

    pub(super) fn load(&self, root: &Root, ids: &[&'a str]) -> Result<Figures<'a>> {
        let mut figures = HashMap::new();
        for &id in ids {
            let Some(name) = root
                .card(id)
                .filter(|card| card.kind() == "figure")
                .and_then(|card| card.get("image").as_str())
                .filter(|name| !name.is_empty())
            else {
                continue;
            };
            let path = self.resolve(name)?;
            if translation::is_raster(&path) {
                let figure = self
                    .read(&path)
                    .with_context(|| format!("READER-FIGURE {id}: {name}"))?;
                if let Some(figure) = figure {
                    figures.insert(id, figure);
                }
            }
        }
        Ok(figures)
    }

    fn read(&self, path: &Path) -> Result<Option<Figure>> {
        let Some(file) = self.open(path)? else {
            return Ok(None);
        };
        let meta = file.metadata()?;
        ensure!(meta.is_file(), "expected a regular image file");
        ensure!(meta.len() <= MAX_BYTES, "image exceeds 16 MiB");
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= MAX_BYTES, "image exceeds 16 MiB");

        let inline_png = is_png(path);
        let format = if inline_png {
            ImageFormat::Png
        } else {
            image::guess_format(&bytes)?
        };
        let dimensions = if format == ImageFormat::Png {
            png_dimensions(&bytes)?
        } else {
            let dimensions =
                image::ImageReader::with_format(Cursor::new(&bytes), format).into_dimensions()?;
            check_dimensions(dimensions)?;
            dimensions
        };
        Ok(Some(Figure {
            digest: hash(&bytes),
            bytes,
            dimensions,
            format,
            inline_png,
        }))
    }

    fn open(&self, path: &Path) -> Result<Option<File>> {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() => return Ok(None),
            Ok(meta) => ensure!(meta.is_file(), "expected a regular image file"),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        #[cfg(unix)]
        {
            use crate::confined_fs::{open_beneath, open_root};
            use rustix::fs::OFlags;

            let workspace = open_root(self.workspace)?;
            let relative = path.strip_prefix(self.workspace)?;
            let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW;
            Ok(Some(
                open_beneath(&workspace, relative, flags, false)?.into(),
            ))
        }
        #[cfg(not(unix))]
        {
            ensure!(
                path.canonicalize()? == path,
                "image path contains a symlink"
            );
            Ok(Some(File::open(path)?))
        }
    }
}

fn is_png(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
}

fn check_dimensions((width, height): (u32, u32)) -> Result<()> {
    ensure!(
        width > 0
            && height > 0
            && width <= MAX_SIDE
            && height <= MAX_SIDE
            && u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "image dimensions exceed 8192 pixels per side or 16777216 pixels total"
    );
    Ok(())
}

fn png_dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    let mut cursor = Cursor::new(bytes);
    let mut options = png::DecodeOptions::default();
    options.set_ignore_adler32(false);
    let mut decoder = png::Decoder::new_with_options(&mut cursor, options);
    let header = decoder.read_header_info().context("invalid PNG header")?;
    let dimensions = (header.width, header.height);
    check_dimensions(dimensions)?;
    let mut png = decoder.read_info().context("invalid PNG")?;
    ensure!(
        png.info().animation_control.is_none(),
        "expected a static PNG"
    );
    while png
        .next_interlaced_row()
        .context("invalid PNG data")?
        .is_some()
    {}
    png.finish().context("invalid PNG end")?;
    drop(png);
    ensure!(
        cursor.position() == bytes.len() as u64,
        "trailing data after PNG"
    );
    Ok(dimensions)
}
