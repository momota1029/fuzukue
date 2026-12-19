//! The importer's card.md ranges describe the original manuscript. The
//! harness's .sources.json instead maps generated TeX back to Markdown.
use super::*;

#[derive(serde::Deserialize)]
struct Generated {
    path: PathBuf,
    card: String,
    lines: Vec<u64>,
}

#[derive(Default)]
struct Card {
    id: String,
    statement: Vec<String>,
    proof: Vec<String>,
    hashes: BTreeMap<String, String>,
}

fn scalar(value: &str) -> Option<String> {
    let v = value.trim();
    if v.starts_with('"') {
        serde_json::from_str(v).ok()
    } else if v.starts_with('\'') {
        Some(v.strip_prefix('\'')?.strip_suffix('\'')?.replace("''", "'"))
    } else {
        Some(v.to_owned())
    }
}

impl Card {
    // Read only the block lists and string map emitted by import-latex.
    // Unknown metadata cannot authorize a path or substitute for a hash.
    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != "---" {
            return None;
        }
        let mut card = Card::default();
        let mut key = "";
        for line in lines {
            if line == "---" {
                return (!card.id.is_empty()).then_some(card);
            }
            if let Some(value) = line.trim().strip_prefix("- ") {
                match key {
                    "proof_sources" => card.proof.push(scalar(value)?),
                    "additional_sources" => card.statement.push(scalar(value)?),
                    _ => {}
                }
            } else if line.starts_with(' ') {
                if key == "source_sha256" {
                    let (range, hash) = line.rsplit_once(": ")?;
                    card.hashes.insert(scalar(range)?, scalar(hash)?);
                }
            } else if let Some((name, value)) = line.split_once(':') {
                key = name;
                match key {
                    "id" => card.id = scalar(value)?,
                    "source" => card.statement.push(scalar(value)?),
                    "additional_sources" | "proof_sources" if value.trim().starts_with('[') => {
                        let ranges = if key == "proof_sources" {
                            &mut card.proof
                        } else {
                            &mut card.statement
                        };
                        for v in value
                            .trim()
                            .strip_prefix('[')?
                            .strip_suffix(']')?
                            .split(',')
                            .filter(|v| !v.trim().is_empty())
                        {
                            ranges.push(scalar(v)?)
                        }
                    }
                    _ => {}
                }
            }
        }
        None
    }
}

fn text(path: &Path) -> Option<String> {
    regular(path).ok()?;
    fs::read_to_string(path).ok()
}

fn part(path: &Path) -> Option<&'static str> {
    match path.file_name()?.to_str()? {
        "proof.tex" => Some("proof"),
        "statement.tex" => Some("statement"),
        _ => None,
    }
}

struct Range {
    file: PathBuf,
    first: u64,
    lines: Vec<String>,
}

impl Build {
    fn verified(&self, dir: &Path, spec: &str, hash: &str) -> Option<Range> {
        let (path, numbers) = spec.rsplit_once(':')?;
        let (first, last) = numbers.split_once('-')?;
        let first = first.parse::<usize>().ok()?;
        let last = last.parse::<usize>().ok()?;
        let count = last.checked_sub(first)?.checked_add(1)?;
        let file = self.resolve(dir, Path::new(path)).ok()?;
        let contents = text(&file)?;
        let bytes: String = contents
            .split_inclusive('\n')
            .skip(first.checked_sub(1)?)
            .take(count)
            .collect();
        if !format!("{:x}", Sha256::digest(bytes.as_bytes())).eq_ignore_ascii_case(hash) {
            return None;
        }
        let lines = bytes.lines().map(str::to_owned).collect::<Vec<_>>();
        (lines.len() == count).then_some(Range {
            file,
            first: first as u64,
            lines,
        })
    }

    fn generated(&self) -> Result<BTreeMap<PathBuf, Generated>, Error> {
        let path = self.pdf.with_extension("sources.json");
        match regular(&path) {
            Err(Error::NotFound) => Ok(BTreeMap::new()),
            Err(e) => Err(e),
            Ok(_) => serde_json::from_reader(File::open(path)?).map_err(|_| Error::NotFound),
        }
    }

    pub(super) fn deck(&self) -> &Path {
        let dir = self.pdf.parent().unwrap();
        manuscript_base(&self.pdf)
            .filter(|p| p.starts_with(&self.root))
            .unwrap_or(dir)
    }

    fn config(&self, deck: &Path) -> Option<toml::Table> {
        let path = ["deck.toml", "cards.toml", "harness.toml"]
            .into_iter()
            .find_map(|name| self.resolve(deck, Path::new(name)).ok())?;
        text(&path)?.parse().ok()
    }

    // A deck can build ./main.tex from a manuscript subdirectory, writing
    // the PDF to build/main.pdf or build/entries/<subdir>/main.pdf.
    pub(super) fn manuscript_dir(&self) -> Option<PathBuf> {
        let deck = self.deck();
        let config = self.config(deck)?;
        let build = config.get("build")?;
        let output = self.pdf.strip_prefix(deck).ok()?;
        let entry = build
            .get("entries")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|item| item.get("tex_root")?.as_str())
            .map(Path::new)
            .find(|path| Path::new("build/entries").join(path).with_extension("pdf") == output);
        let root = entry.or_else(|| {
            let path = Path::new(build.get("tex_root")?.as_str()?);
            let declared = config
                .get("outputs")
                .and_then(|o| o.as_array())
                .into_iter()
                .flatten()
                .filter_map(|o| o.as_str())
                .any(|name| Path::new(name) == output);
            (declared
                || Path::new("build")
                    .join(path.file_name()?)
                    .with_extension("pdf")
                    == output)
                .then_some(path)
        })?;
        if root.file_name() != self.index.inputs.first()?.file_name() {
            return None;
        }
        let source = self.resolve(deck, root).ok()?;
        source.strip_prefix(deck).ok()?;
        Some(source.parent()?.to_owned())
    }

    fn namespaced(&self, dir: &Path, id: String) -> String {
        let external = || {
            let deck = self.deck();
            let config = self.config(deck)?;
            let names = config.get("external")?.as_table()?;
            names
                .iter()
                .filter_map(|(name, path)| {
                    let root = self.resolve(deck, Path::new(path.as_str()?)).ok()?;
                    (root != deck && dir.starts_with(&root))
                        .then_some((root.components().count(), name))
                })
                .max()
                .map(|(_, name)| format!("{name}:{id}"))
        };
        external().unwrap_or(id)
    }

    fn folder_card(&self, file: &Path) -> Option<SourceCard> {
        let part = part(file)?;
        let dir = file.parent()?;
        if !dir.parent()?.ends_with("cards") {
            return None;
        }
        let id = self
            .resolve(dir, Path::new("card.md"))
            .ok()
            .and_then(|p| Card::parse(&text(&p)?))
            .map(|c| c.id)
            .unwrap_or_else(|| dir.file_name().unwrap().to_string_lossy().into_owned());
        Some(SourceCard {
            id: self.namespaced(dir, id),
            part: part.into(),
        })
    }

    // Include an adjacent imported deck when the PDF is still in the
    // original manuscript directory, as in import-latex manuscript/main.tex book.
    fn decks(&self) -> Vec<(PathBuf, PathBuf)> {
        let mut candidates = vec![self.deck().to_owned(), self.root.clone()];
        let main = self.index.inputs.first().and_then(|p| self.input(p).ok());
        if let Some(folder) = main.as_ref().and_then(|p| p.parent()) {
            candidates.push(folder.to_owned());
            if let Some(parent) = folder.parent().filter(|p| p.starts_with(&self.root)) {
                candidates.push(parent.to_owned());
            }
        }
        candidates.sort();
        candidates.dedup();
        for base in candidates.clone() {
            if let Ok(items) = fs::read_dir(base) {
                for entry in items.flatten() {
                    if entry.file_type().is_ok_and(|t| t.is_dir())
                        && paths::relative(Path::new(&entry.file_name()))
                        && self.resolve(&entry.path(), Path::new("deck.toml")).is_ok()
                    {
                        candidates.push(entry.path());
                    }
                }
            }
        }
        candidates.sort();
        candidates.dedup();
        candidates
            .into_iter()
            .filter_map(|deck| {
                let dir = match self
                    .config(&deck)
                    .and_then(|cfg| cfg.get("manuscript_main")?.as_str().map(str::to_owned))
                {
                    Some(file) => {
                        let manuscript = self.resolve(&deck, Path::new(&file)).ok()?;
                        if main.as_ref() != Some(&manuscript) {
                            return None;
                        }
                        manuscript.parent()?.to_owned()
                    }
                    None if deck == self.deck() || deck == self.root => deck.clone(),
                    None => return None,
                };
                let cards = self.resolve(&deck, Path::new("cards")).ok()?;
                Some((cards, dir))
            })
            .collect()
    }

    // Build a bijection only when the verified ranges reproduce the
    // fragment line for line. A split line, edit or missing hash must not
    // invent an offset. We can still identify the part on reverse lookup.
    fn imported(
        &self,
        file: &Path,
        line: u64,
        forward: bool,
    ) -> Option<(PathBuf, u64, SourceCard)> {
        let mut found = None;
        for (cards, base) in self.decks() {
            for entry in fs::read_dir(cards).ok()?.flatten() {
                if !entry.file_type().ok()?.is_dir() {
                    continue;
                }
                let dir = entry.path();
                if forward && file.parent() != Some(dir.as_path()) {
                    continue;
                }
                let Some(card) = self
                    .resolve(&dir, Path::new("card.md"))
                    .ok()
                    .and_then(|p| Card::parse(&text(&p)?))
                else {
                    continue;
                };
                for (part, specs) in [("statement", &card.statement), ("proof", &card.proof)] {
                    if specs.is_empty() {
                        continue;
                    }
                    let Ok(fragment) = self.resolve(&dir, Path::new(&format!("{part}.tex"))) else {
                        continue;
                    };
                    if forward && file != fragment {
                        continue;
                    }
                    // In a large book most cards point at the same chapter.
                    // Only read and hash the manuscript for a candidate hit.
                    if !forward
                        && !specs.iter().any(|spec| {
                            let Some((path, span)) = spec.rsplit_once(':') else {
                                return false;
                            };
                            let Some((start, end)) = span.split_once('-') else {
                                return false;
                            };
                            start.parse::<u64>().is_ok_and(|n| n <= line)
                                && end.parse::<u64>().is_ok_and(|n| n >= line)
                                && self.resolve(&base, Path::new(path)).as_deref() == Ok(file)
                        })
                    {
                        continue;
                    }
                    let ranges: Vec<_> = specs
                        .iter()
                        .map(|spec| self.verified(&base, spec, card.hashes.get(spec)?))
                        .collect();
                    let rows: Vec<_> = ranges
                        .iter()
                        .flatten()
                        .flat_map(|range| {
                            range
                                .lines
                                .iter()
                                .enumerate()
                                .map(|(i, s)| (&range.file, range.first + i as u64, s.as_str()))
                        })
                        .collect();
                    let exact = ranges.iter().all(Option::is_some)
                        && text(&fragment).is_some_and(|s| {
                            // import-latex appends a comment marker to a
                            // fragment cut before the source newline.
                            let matches = |s: &str| s.lines().eq(rows.iter().map(|row| row.2));
                            matches(&s) || s.strip_suffix("%\n").is_some_and(matches)
                        });
                    let target = if forward {
                        if !exact {
                            continue;
                        }
                        let row = rows.get(usize::try_from(line.checked_sub(1)?).ok()?)?;
                        (row.0.clone(), row.1)
                    } else {
                        let Some(index) =
                            rows.iter().position(|row| row.0 == file && row.1 == line)
                        else {
                            continue;
                        };
                        if exact {
                            (fragment, index as u64 + 1)
                        } else {
                            (file.to_owned(), line)
                        }
                    };
                    let hit = (
                        target.0,
                        target.1,
                        SourceCard {
                            id: self.namespaced(&dir, card.id.clone()),
                            part: part.into(),
                        },
                    );
                    if found.is_some() {
                        return None;
                    }
                    found = Some(hit);
                }
            }
        }
        found
    }

    pub(super) fn source_hit(&self, file: &Path, line: u64) -> Result<PdfSourceLocation, Error> {
        let location = |path: &Path, line, card| {
            Ok(PdfSourceLocation {
                file: self.relative(path)?,
                line,
                column: None,
                card,
                stale: false,
            })
        };
        let build = self.pdf.parent().ok_or(Error::InvalidInput)?;
        if let Ok(input) = file.strip_prefix(build) {
            if let Some(source) = self.generated()?.get(input) {
                let mapped = *source
                    .lines
                    .get(
                        usize::try_from(line)
                            .ok()
                            .and_then(|n| n.checked_sub(1))
                            .ok_or(Error::NotFound)?,
                    )
                    .ok_or(Error::NotFound)?;
                let path = self.resolve(self.deck(), &source.path)?;
                if mapped == 0
                    || mapped > text(&path).ok_or(Error::NotFound)?.lines().count() as u64
                {
                    return Err(Error::NotFound);
                }
                let part = if input.to_string_lossy().ends_with("proof.tex") {
                    "proof"
                } else {
                    "statement"
                };
                return location(
                    &path,
                    mapped,
                    Some(SourceCard {
                        id: source.card.clone(),
                        part: part.into(),
                    }),
                );
            }
        }
        if line == 0 || line > text(file).ok_or(Error::NotFound)?.lines().count() as u64 {
            return Err(Error::NotFound);
        }
        if let Some(card) = self.folder_card(file) {
            return location(file, line, Some(card));
        }
        if let Some((path, mapped, card)) = self.imported(file, line, false) {
            return location(&path, mapped, Some(card));
        }
        location(file, line, None)
    }

    pub(super) fn pdf_input(&self, file: &Path, line: u64) -> Result<(PathBuf, u64), Error> {
        if line == 0 || line > text(file).ok_or(Error::NotFound)?.lines().count() as u64 {
            return Err(Error::NotFound);
        }
        if self
            .index
            .inputs
            .iter()
            .any(|p| self.input(p).as_deref() == Ok(file))
        {
            return Ok((file.to_owned(), line));
        }
        for (input, source) in self.generated()? {
            if self.resolve(self.deck(), &source.path).as_deref() != Ok(file) {
                continue;
            }
            if let Some(i) = source.lines.iter().position(|n| *n == line) {
                let input = self.resolve(self.pdf.parent().unwrap(), &input)?;
                if text(&input).is_none_or(|s| s.lines().nth(i).is_none()) {
                    return Err(Error::NotFound);
                }
                return Ok((input, i as u64 + 1));
            }
        }
        self.imported(file, line, true)
            .map(|(path, line, _)| (path, line))
            .ok_or(Error::NotFound)
    }
}
