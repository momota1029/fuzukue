//! Compare local claim wording to an explicitly selected text corpus. Return
//! aggregate counts and short terms, never excerpts or file contents.
use super::*;

type Counts = BTreeMap<String, usize>;
struct Counters {
    words: Counts,
    frames: Counts,
}
impl Counters {
    fn new() -> Self {
        Self {
            words: Counts::new(),
            frames: Counts::new(),
        }
    }
    fn add(&mut self, text: &str) -> Result<()> {
        static WORD: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"[一-鿿]{2,}|[ァ-ヶー]{2,}|[A-Za-z][A-Za-z0-9/+-]{1,}").unwrap()
        });
        static FRAME: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"[をがにはで][一-鿿ァ-ヶー]{1,8}(?:する|した|される|された|し|せる)")
                .unwrap()
        });
        for (regex, counts) in [(&*WORD, &mut self.words), (&*FRAME, &mut self.frames)] {
            for term in regex
                .find_iter(text)
                .map(|m| m.as_str())
                .filter(|w| w.len() <= 128)
            {
                if let Some(n) = counts.get_mut(term) {
                    *n += 1;
                } else {
                    ensure!(counts.len() < 200_000, "too many distinct terms");
                    counts.insert(term.into(), 1);
                }
            }
        }
        Ok(())
    }
}

fn rank<'a>(
    terms: &'a Counts,
    other: &Counts,
    min: usize,
    skip: &BTreeSet<&str>,
) -> Vec<(&'a str, usize)> {
    let mut rows = terms
        .iter()
        .filter(|(k, v)| **v >= min && !other.contains_key(*k) && !skip.contains(k.as_str()))
        .map(|(k, v)| (k.as_str(), *v))
        .collect::<Vec<_>>();
    rows.sort_unstable_by_key(|(k, n)| (std::cmp::Reverse(*n), *k));
    rows.truncate(40);
    rows
}

pub(in crate::literature) fn report(
    input: &mut Input<'_>,
    h: &Harness,
    path: Option<&str>,
) -> Result<Json> {
    let ledger = h
        .config
        .get("reader")
        .and_then(|r| r.get("wording"))
        .and_then(|v| v.as_str())
        .unwrap_or("pool/wording.yaml");
    ensure!(relative(ledger), "expected a corpus-relative wording file");
    let config = read_mapping(input, ledger)?;
    let folder = path
        .or_else(|| string(config.get("dir")))
        .context("wording requires --corpus DIR or a local dir in the ledger")?;
    ensure!(
        relative(folder),
        "expected a corpus-relative text directory"
    );
    let paths = input.list(Path::new(folder), "txt")?;
    ensure!(!paths.is_empty(), "no .txt examples in wording directory");
    let mut corpus = Counters::new();
    let mut ours = Counters::new();
    let mut chars = 0;
    for p in &paths {
        let raw = input.read(p)?;
        for line in raw.lines().filter(|l| !l.starts_with('#')) {
            chars += line.chars().count();
            corpus.add(line)?;
        }
    }
    let mut missing = Vec::new();
    for (i, entry) in config
        .get("corpus")
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let absent = ["title", "url", "license", "terms_url", "checked"]
            .into_iter()
            .filter(|k| {
                entry
                    .get(*k)
                    .is_none_or(|v| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty()))
            })
            .collect::<Vec<_>>();
        if !absent.is_empty() {
            missing.push(json!({"entry":i+1,"missing":absent}));
        }
    }
    let mut avoid = BTreeMap::new();
    for entry in config
        .get("avoid")
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
    {
        let word = string(entry.get("word")).context("missing avoid word")?;
        let instead = string(entry.get("instead"));
        ensure!(
            word.len() <= 128 && instead.is_none_or(|v| v.len() <= 256) && avoid.len() < 256,
            "wording ledger too large"
        );
        ensure!(
            avoid.insert(word, instead).is_none(),
            "duplicate avoid word"
        );
    }
    let mut warnings = Vec::new();
    let mut total = 0;
    for (id, claim) in &h.claims {
        ours.add(&claim.body)?;
        for (term, instead) in &avoid {
            if claim.body.contains(term) {
                total += 1;
                if warnings.len() < 100 {
                    warnings.push(json!({"claim":id,"word":term,"instead":instead}));
                }
            }
        }
    }
    Ok(
        json!({"files":paths.len(),"chars":chars,"words":corpus.words.len(),
        "unknown":rank(&ours.words,&corpus.words,2,&avoid.keys().copied().collect()),
        "theirs":rank(&corpus.frames,&ours.frames,1,&BTreeSet::new()),
        "warnings":warnings,"warning_count":total,"corpus_issues":missing}),
    )
}
