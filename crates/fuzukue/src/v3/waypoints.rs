//! Search the accepted edition. Layout IDs are never used as persistent addresses.
use fuzukue_v3::layout::source_labels;
use fuzukue_v3::{stamp, PreviewSite as Site};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::Arc,
};

pub fn short(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}
pub fn contents_name(site: Site, title: &str) -> String {
    format!(
        "{} · p.{} · {}",
        tr!("v3-paper-contents"),
        site.page + 1,
        title
    )
}
pub fn answer_key(s: &str) -> bool {
    let k = s.strip_prefix("point-").unwrap_or(s);
    k.starts_with("answer-")
        || k.starts_with("answer_")
        || k.starts_with("solution-")
        || k.ends_with("_sol")
}
fn unnumbered(s: &str) -> &str {
    s.trim_start_matches(|c: char| c.is_whitespace() || c.is_ascii_digit() || c == '.')
}
// A Japanese book may be read in the English UI and vice versa. These
// are input terms in manuscripts, independent of the selected UI locale.
fn terms(role: &str) -> &'static [&'static str] {
    static TERMS: std::sync::LazyLock<HashMap<&str, Vec<&str>>> = std::sync::LazyLock::new(|| {
        include_str!("reading-terms.tsv")
            .lines()
            .filter_map(|line| {
                let (key, words) = line.split_once('\t')?;
                Some((key, words.split('\t').collect()))
            })
            .collect()
    });
    &TERMS[role]
}
fn reading_role(s: &str, role: &str) -> bool {
    s.split(" › ").any(|part| {
        let text = unnumbered(part);
        terms(role).iter().any(|p| {
            text.strip_prefix(*p).is_some_and(|rest| {
                rest.is_empty()
                    || rest.starts_with(|c: char| {
                        c.is_whitespace() || c.is_ascii_digit() || "：:（(.".contains(c)
                    })
            })
        })
    })
}
pub fn is_answer(s: &str) -> bool {
    reading_role(s, "answer")
}
pub fn is_clue(s: &str) -> bool {
    reading_role(s, "hint")
}
pub fn numeral(s: &str) -> &str {
    let n = s
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_end_matches('.');
    if n.split('.')
        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        n
    } else {
        ""
    }
}
pub fn fold(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '！'..='～' => char::from_u32(c as u32 - 0xfee0).unwrap(),
            '　' => ' ',
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

#[derive(Deserialize)]
pub struct Part {
    #[serde(default)]
    outline: Vec<(usize, String)>,
    #[serde(default)]
    passages: Vec<Passage>,
    targets: Vec<Node>,
}
#[derive(Deserialize)]
struct Passage {
    #[serde(default)]
    equations: Vec<usize>,
    #[serde(default)]
    cited_claims: Vec<usize>,
    display: Option<String>,
    #[serde(default)]
    bounds: Vec<Site>,
    display_name: Option<String>,
    claim: Option<usize>,
    id: usize,
    site: Site,
    text: String,
    section: Option<usize>,
}
#[derive(Deserialize)]
struct Node {
    id: usize,
    level: Option<i8>,
    sites: Vec<Site>,
    title: String,
    labels: Vec<String>,
    #[serde(default)]
    family: String,
    #[serde(default)]
    number: String,
    contents: Vec<Place>,
    uses: Vec<Usage>,
}
#[derive(Deserialize)]
struct Place {
    site: Site,
}
#[derive(Deserialize)]
struct Usage {
    caption: Option<String>,
    site: Site,
    source: Option<usize>,
    group: Option<usize>,
    excerpt: String,
    context: Option<String>,
    section: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    #[default]
    Body,
    Contents,
    Use,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Heading,
    Statement,
    Definition,
    Proof,
    Formula,
    Figure,
    Exercise,
    Citation,
    #[default]
    Text,
}
impl Kind {
    pub const ALL: [Self; 9] = [
        Self::Heading,
        Self::Definition,
        Self::Statement,
        Self::Proof,
        Self::Formula,
        Self::Figure,
        Self::Exercise,
        Self::Citation,
        Self::Text,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Heading => tr!("nav-heading"),
            Self::Statement => tr!("nav-statement"),
            Self::Definition => tr!("nav-definition"),
            Self::Proof => tr!("nav-proof"),
            Self::Formula => tr!("nav-formula"),
            Self::Figure => tr!("nav-figure"),
            Self::Exercise => tr!("nav-exercise"),
            Self::Citation => tr!("nav-citation"),
            Self::Text => tr!("nav-text"),
        }
    }
    pub fn detect(f: &str, s: &str) -> Self {
        if f == "definition" || s.starts_with(source_labels::DEFINITION) {
            Self::Definition
        } else if matches!(f, "theorem" | "proposition" | "lemma" | "corollary")
            || [
                source_labels::THEOREM,
                source_labels::LEMMA,
                source_labels::PROPOSITION,
                source_labels::COROLLARY,
                "Theorem",
                "Lemma",
                "Proposition",
            ]
            .iter()
            .any(|t| s.starts_with(t))
        {
            Self::Statement
        } else if f == "proof"
            || [
                source_labels::PROOF,
                source_labels::ALTERNATIVE_PROOF,
                "Proof",
            ]
            .iter()
            .any(|t| {
                s.strip_prefix(t)
                    .is_some_and(|u| u.is_empty() || u.starts_with(['　', ' ', '.', '。', '（']))
            })
        {
            Self::Proof
        } else if f == "equation" || s.starts_with(source_labels::EQUATION) {
            Self::Formula
        } else if matches!(f, "figure" | "table") || s.starts_with(['図', '表']) {
            Self::Figure
        } else if f == "exercise"
            || [
                source_labels::EXERCISE,
                source_labels::ANSWER,
                source_labels::HINT,
                source_labels::PROBLEM,
                "Exercise",
            ]
            .iter()
            .any(|t| s.starts_with(t))
        {
            Self::Exercise
        } else if matches!(f, "bib" | "citation") || s.starts_with(source_labels::BIBLIOGRAPHY) {
            Self::Citation
        } else {
            Self::Text
        }
    }
}

#[derive(Debug, Clone)]
pub struct Row {
    pub site: Site,
    pub id: usize,
    pub owner: Option<usize>,
    pub role: Role,
    pub kind: Kind,
    pub title: String,
    pub body: Arc<str>,
    pub section: String,
    pub chapter: usize,
    pub group: usize,
    pub labels: Vec<String>,
    pub number: String,
    pub search: String,
    pub level: i8,
    pub link_text: Option<String>,
    pub clue: bool,
    protected: bool,
}
impl Row {
    pub fn key(&self) -> &str {
        self.labels.first().map_or("", String::as_str)
    }
    // A generated label may be followed by a name and the opening
    // sentence. Do not copy the sentence into the label on the side.
    pub fn reading_parts(&self) -> (String, &str) {
        let body = self.body.trim();
        if self.role == Role::Body && self.kind == Kind::Heading {
            return (self.caption(), "");
        }
        if self.role != Role::Body || self.number.is_empty() {
            return (String::new(), body);
        }
        let rest = body.strip_prefix(&self.number).unwrap_or(body).trim_start();
        if let Some((name, text)) = rest.split_once('　') {
            if !name.is_empty()
                && !text.trim().is_empty()
                && name.chars().count() <= 36
                && !name.contains(['。', '、', '？', '！', '\n'])
            {
                return (format!("{}　{}", self.number, name), text.trim_start());
            }
        }
        (self.number.clone(), rest)
    }
    pub fn safe_caption(&self) -> String {
        if self.concealed() {
            format!("{} {}", tr!("nav-answer-kind"), numeral(&self.title))
                .trim()
                .into()
        } else {
            self.caption()
        }
    }
    pub fn caption(&self) -> String {
        if self.role == Role::Body
            && matches!(
                self.kind,
                Kind::Statement | Kind::Definition | Kind::Exercise
            )
            && !self.number.is_empty()
        {
            return self.reading_parts().0;
        }
        if self.role != Role::Body || self.number.is_empty() || self.title.contains(&self.number) {
            self.title.clone()
        } else {
            format!("{}　{}", self.number, self.title)
        }
    }

    pub fn concealed(&self) -> bool {
        self.protected
            || is_answer(&self.section)
            || (self.role != Role::Use
                && (is_answer(&self.title) || self.labels.iter().any(|s| answer_key(s))))
    }

    pub fn numbered_match(&self, query: &str) -> bool {
        if self.number.is_empty() || !query.chars().any(|c| c.is_ascii_digit()) {
            return false;
        }
        let number = fold(&self.number).split_whitespace().collect::<String>();
        number == query
            || number
                .split(|c: char| !c.is_ascii_digit() && c != '.')
                .any(|s| s.trim_matches('.') == query)
    }
    pub fn rank(&self, words: &[&str]) -> Option<u8> {
        if words.is_empty() {
            return Some(0);
        }
        if !words.iter().all(|q| self.search.contains(*q)) {
            return None;
        }
        let title = fold(&self.title);
        let exact_number = words.iter().any(|q| {
            q.starts_with(|c: char| c.is_ascii_digit())
                && q.chars().all(|c| c.is_ascii_digit() || c == '.')
                && [fold(&self.number), title.clone()].iter().any(|s| {
                    s.split(|c: char| !c.is_ascii_digit() && c != '.')
                        .any(|n| n.trim_matches('.') == *q)
                })
        });
        Some(
            if exact_number || title == words[0] || fold(&self.number) == words[0] {
                0
            } else if title.starts_with(words[0])
                || self
                    .title
                    .split_whitespace()
                    .any(|s| fold(s).starts_with(words[0]))
            {
                1
            } else if title.contains(words[0]) {
                2
            } else {
                3
            },
        )
    }
}

#[derive(Default, Debug, Clone)]
pub struct Index {
    pub argument: HashMap<usize, Argument>,
    pub warnings: Vec<String>,
    pub proof_members: HashMap<usize, usize>,
    pub proof_map: HashMap<usize, Vec<usize>>,
    pub sources: HashMap<usize, Vec<usize>>,
    pub consumers: HashMap<usize, Vec<usize>>,
    pub masks: (bool, bool),
    pub hidden: HashSet<usize>,
    pub mask_clues: bool,
    pub core: HashSet<usize>,
    pub practice: Vec<usize>,
    pub companions: HashMap<usize, Vec<usize>>,
    pub audit: Vec<(usize, String)>,
    pub link_count: usize,
    pub named_links: usize,
    study_heading: HashMap<usize, usize>,
    pub headings: Vec<usize>,
    pub bands: HashMap<usize, Vec<(usize, Site)>>,
    pub names: HashMap<usize, String>,
    pub claims: HashMap<usize, usize>,
    pub initially_folded: HashSet<usize>,
    pub supplements: HashSet<usize>,
    pub document_title: String,
    pub aliases: HashMap<usize, String>,
    pub kinds: Vec<Kind>,
    pub references: HashMap<usize, Vec<usize>>,
    pub incoming: HashMap<usize, Vec<usize>>,
    pub rows: Vec<Row>,
    pub revision: String,
    pub by_id: HashMap<usize, usize>,
    pages: HashMap<usize, Vec<usize>>,
}
fn order(s: Site) -> (usize, i32, i32) {
    (
        s.page,
        (s.top * 10.).round() as i32,
        (s.left * 10.).round() as i32,
    )
}
impl Index {
    pub fn new(parts: Vec<Part>, revision: String, count: usize, width: f32, height: f32) -> Self {
        let valid = |s: Site| {
            s.valid(count)
                && s.left >= 0.
                && s.top >= 0.
                && s.right <= width
                && s.bottom <= height
                && s.right > s.left
                && s.bottom > s.top
        };
        let mut nodes = BTreeMap::new();
        let mut prose = BTreeMap::new();
        let mut annotations = vec![];
        for part in parts {
            annotations.extend(part.outline);
            for n in part.targets {
                if n.sites.first().is_some_and(|s| valid(*s)) {
                    nodes.insert(n.id, n);
                }
            }
            for p in part.passages {
                if valid(p.site) {
                    prose.insert(p.id, p);
                }
            }
        }
        let mut scopes = HashMap::new();
        let (mut chapter, mut section) = (usize::MAX, usize::MAX);
        for (&id, n) in &nodes {
            if let Some(l) = n.level {
                if l <= 1 {
                    chapter = id
                }
                if l <= 2 {
                    section = id
                }
                scopes.insert(id, (chapter, section));
            }
        }
        let context = |id: Option<usize>| {
            let mut names = vec![];
            let (ch, sec) = id
                .and_then(|k| scopes.get(&k))
                .copied()
                .unwrap_or((usize::MAX, usize::MAX));
            for k in [ch, sec, id.unwrap_or(usize::MAX)] {
                if let Some(n) = nodes.get(&k) {
                    if names.last() != Some(&n.title) {
                        names.push(n.title.clone())
                    }
                }
            }
            (ch, sec, names.join(" › "))
        };
        let passages: HashMap<_, Arc<str>> = prose
            .iter()
            .map(|(&k, p)| (k, Arc::from(p.text.as_str())))
            .collect();
        let mut out = Self {
            revision,
            ..Default::default()
        };
        for (&id, p) in &prose {
            for &b in p.bounds.iter().filter(|b| valid(**b)) {
                out.bands.entry(b.page).or_default().push((id, b));
            }
            if let Some(name) = &p.display_name {
                out.names.insert(id, short(name, 64));
            }
            if let Some(claim) = p.claim {
                out.claims.insert(id, claim);
            }
        }
        for (&id, n) in &nodes {
            let group = prose.get(&id).and_then(|p| p.section);
            let (ch, sec, section) = context(group);
            let kind = if n.level.is_some() {
                Kind::Heading
            } else if n.labels.iter().any(|k| k.starts_with("bib-")) {
                Kind::Citation
            } else {
                Kind::detect(&n.family, &n.title)
            };
            let body = passages
                .get(&id)
                .cloned()
                .unwrap_or_else(|| Arc::from(n.title.as_str()));
            let base = Row {
                site: n.sites[0],
                id,
                owner: None,
                role: Role::Body,
                kind,
                title: n.title.clone(),
                body,
                section,
                chapter: ch,
                group: sec,
                labels: n.labels.clone(),
                number: n.number.clone(),
                search: String::new(),
                level: n.level.unwrap_or_default(),
                link_text: None,
                clue: false,
                protected: false,
            };
            out.push(base.clone());
            for p in n.contents.iter().filter(|p| valid(p.site)) {
                out.push(Row {
                    role: Role::Contents,
                    site: p.site,
                    title: contents_name(p.site, &base.caption()),
                    ..base.clone()
                })
            }
            for u in n.uses.iter().filter(|u| valid(u.site)) {
                let (ch, sec, mut section) = context(u.group);
                if section.is_empty() {
                    section = u.section.clone()
                }
                let body = u
                    .source
                    .and_then(|k| passages.get(&k).cloned())
                    .unwrap_or_else(|| Arc::from(u.excerpt.as_str()));
                let kind = Kind::detect(
                    u.source
                        .and_then(|k| nodes.get(&k))
                        .map_or("", |n| n.family.as_str()),
                    &body,
                );
                out.push(Row {
                    role: Role::Use,
                    site: u.site,
                    title: u.excerpt.clone(),
                    link_text: u.caption.clone(),
                    body: u.context.as_deref().map(Arc::from).unwrap_or(body),
                    kind,
                    section,
                    chapter: ch,
                    group: sec,
                    owner: u.source,
                    ..base.clone()
                });
            }
        }
        for (&id, p) in &prose {
            if nodes.contains_key(&id) {
                continue;
            }
            let (chapter, group, section) = context(p.section);
            out.push(Row {
                site: p.site,
                id,
                owner: None,
                role: Role::Body,
                kind: Kind::detect("", &p.text),
                title: short(&p.text, 70),
                body: passages[&id].clone(),
                section,
                chapter,
                group,
                labels: vec![],
                number: String::new(),
                search: String::new(),
                level: 0,
                link_text: None,
                clue: false,
                protected: false,
            })
        }
        out.rows.sort_by_key(|r| order(r.site));
        // Several outlines may share a page. Only add the physical row
        // number when the page and printed heading are both identical.
        let mut repeated = HashMap::new();
        for r in out.rows.iter().filter(|r| r.role == Role::Contents) {
            *repeated.entry(r.title.clone()).or_insert(0_usize) += 1;
        }
        let mut lines = HashMap::new();
        for r in out.rows.iter_mut().filter(|r| r.role == Role::Contents) {
            let n = lines.entry(r.site.page).or_insert(0_usize);
            *n += 1;
            if repeated[&r.title] > 1 {
                r.title = format!("{}  ({} {})", r.title, tr!("nav-page-row"), n);
            }
        }
        let mut fingerprint = String::new();
        for (i, r) in out.rows.iter().enumerate() {
            use std::fmt::Write as _;
            let _ = write!(
                fingerprint,
                "{:?} {:?} {} {:?}\n",
                r.site, r.role, r.id, r.title
            );
            out.pages.entry(r.site.page).or_default().push(i);
            if r.role == Role::Body {
                out.by_id.insert(r.id, i);
                if r.kind == Kind::Heading {
                    out.headings.push(i);
                }
            } else if r.role == Role::Use {
                out.incoming.entry(r.id).or_default().push(i);
                if let Some(owner) = r.owner {
                    out.references.entry(owner).or_default().push(i);
                }
            }
        }
        out.revision.push_str(&stamp(fingerprint.as_bytes()));
        out.index_reading();
        out.index_argument(&prose, annotations);
        out
    }
    // Only explicit preamble annotations affect the outline. In particular,
    // do not remove numbers from arbitrary headings or evaluate other files.
    pub fn manuscript(mut self, source: &str) -> Self {
        let mut main = HashSet::new();
        let mut extra = HashSet::new();
        let mut fold_by_default = HashSet::new();
        let mut volume = "";
        for l in source
            .lines()
            .take_while(|l| l.trim() != "...")
            .map(str::trim)
        {
            if let Some(keys) = l.strip_prefix("// nav-main:") {
                main.extend(keys.split_whitespace());
            }
            if let Some(keys) = l.strip_prefix("// nav-fold:") {
                fold_by_default.extend(keys.split_whitespace());
            }
            if let Some(keys) = l.strip_prefix("// nav-extra:") {
                extra.extend(keys.split_whitespace());
            }
            if let Some(value) = l.strip_prefix("// nav-volume:") {
                volume = value.trim();
            }
        }
        self.document_title = source
            .lines()
            .skip_while(|l| l.trim() != "...")
            .skip(1)
            .take(20)
            .find_map(|l| l.trim().strip_prefix(r"\title:"))
            .map(|s| short(s.trim(), 96))
            .unwrap_or_default();
        for &i in &self.headings {
            let r = &mut self.rows[i];
            if fold_by_default.contains(r.key()) {
                self.initially_folded.insert(i);
            }
            if extra.contains(r.key()) {
                self.supplements.insert(i);
            }
            if main.contains(r.key()) {
                self.core.insert(i);
            }
            if main.contains(r.key()) && !volume.is_empty() {
                if let Some(n) = r.title.split_whitespace().next().filter(|n| {
                    n.split('.')
                        .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
                }) {
                    let alias = format!("{volume}.{n}");
                    r.search.push(' ');
                    r.search.push_str(&fold(&alias));
                    self.aliases.insert(i, alias);
                }
            }
        }
        self.kinds = Kind::ALL
            .into_iter()
            .filter(|&k| {
                self.rows
                    .iter()
                    .any(|r| r.kind == k && r.role == Role::Body)
            })
            .collect();
        self
    }
    pub fn major_heading(&self, i: usize) -> Option<usize> {
        let h = self.heading(i)?;
        let p = self.headings.partition_point(|&k| k <= h);
        self.headings[..p]
            .iter()
            .rev()
            .copied()
            .find(|&k| self.rows[k].level <= 2)
            .or(Some(h))
    }
    pub fn section_name(&self, i: usize) -> String {
        self.heading(i).map(|k| self.topic(k)).unwrap_or_default()
    }
    fn push(&mut self, mut row: Row) {
        row.search = fold(&format!(
            "{} {} {} {} {} {} p.{}",
            row.title,
            row.body,
            row.section,
            row.labels.join(" "),
            row.number,
            row.kind.name(),
            row.site.page + 1
        ));
        self.rows.push(row)
    }
    pub fn nearest(&self, s: Site) -> Option<usize> {
        self.pages.get(&s.page)?.iter().copied().min_by_key(|&i| {
            let p = self.rows[i].site;
            let dy = (p.top - s.top).abs();
            let dx = (p.left - s.left).abs();
            (p != s, ((dy * 6. + dx) * 100.) as u32)
        })
    }
    pub fn page_rows(&self, page: usize) -> impl Iterator<Item = usize> + '_ {
        self.pages.get(&page).into_iter().flatten().copied()
    }
    pub fn page_links(&self, page: usize) -> impl Iterator<Item = (Site, usize)> + '_ {
        self.pages
            .get(&page)
            .into_iter()
            .flatten()
            .filter_map(|&i| {
                let r = &self.rows[i];
                (r.role != Role::Body)
                    .then(|| self.target(i).map(|j| (r.site, j)))
                    .flatten()
            })
    }
    pub fn target(&self, i: usize) -> Option<usize> {
        self.by_id.get(&self.rows.get(i)?.id).copied()
    }
    pub fn uses(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        self.rows
            .get(i)
            .and_then(|r| self.incoming.get(&r.id))
            .into_iter()
            .flatten()
            .copied()
    }
    pub fn heading(&self, i: usize) -> Option<usize> {
        let r = self.rows.get(i)?;
        if r.role == Role::Contents {
            return self.target(i);
        }
        let k = self.headings.partition_point(|&n| n <= i);
        k.checked_sub(1).map(|n| self.headings[n])
    }
    // A use belongs to the citing paragraph. Its own id denotes the target.
    pub fn paragraph(&self, i: usize) -> usize {
        let r = &self.rows[i];
        r.owner
            .and_then(|k| self.by_id.get(&k).copied())
            .unwrap_or(i)
    }
    pub fn study(&self, proofs: bool, answers: bool, clues: bool) -> Self {
        let mut index = self.clone();
        index.masks = (proofs, answers);
        index.mask_clues = clues;
        for (i, r) in self.rows.iter().enumerate() {
            let p = self.paragraph(i);
            let body = &self.rows[p];
            if (proofs
                && (body.kind == Kind::Proof
                    || self.proof_members.contains_key(&p)
                    || self
                        .target(i)
                        .is_some_and(|k| self.proof_members.contains_key(&k))))
                || (answers && (r.concealed() || body.concealed()))
                || (clues && (r.clue || body.clue))
            {
                index.hidden.insert(i);
                let redacted = &mut index.rows[i];
                redacted.title = if proofs
                    && (body.kind == Kind::Proof || self.proof_members.contains_key(&p))
                {
                    tr!("nav-proof").into()
                } else {
                    self.safe_heading(i)
                };
                redacted.link_text = None;
                redacted.body = Arc::from("");
                redacted.search = fold(&redacted.title);
                redacted.section.clear();
                redacted.number.clear();
                index.names.remove(&body.id);
            }
        }
        index.redact_argument();
        index
    }
    pub fn reading_at(&self, site: Site) -> Option<usize> {
        if let Some(i) = self
            .bands
            .get(&site.page)
            .into_iter()
            .flatten()
            .filter(|(_, b)| b.top <= site.top && b.bottom + 2. >= site.top)
            .filter_map(|(k, _)| self.by_id.get(k).copied())
            .next()
        {
            return Some(i);
        }
        let end = self
            .rows
            .partition_point(|r| (r.site.page, r.site.top) <= (site.page, site.top + 1.));
        self.rows[..end]
            .iter()
            .rposition(|r| r.site.page == site.page && r.role == Role::Body)
            .or_else(|| self.nearest(site).map(|i| self.paragraph(i)))
    }
    pub fn claim(&self, i: usize) -> Option<usize> {
        let r = self.rows.get(i)?;
        if r.kind != Kind::Proof || r.role != Role::Body {
            return None;
        }
        if let Some(&claim) = self.claims.get(&r.id).and_then(|id| self.by_id.get(id)) {
            return (self.rows[claim].kind == Kind::Statement && !self.hidden.contains(&claim))
                .then_some(claim);
        }
        if self.argument.get(&i).is_some_and(|a| a.explicit_claim()) {
            return None;
        }
        let j = self.rows[..i].iter().rposition(|r| r.role == Role::Body)?;
        let claim = &self.rows[j];
        (claim.kind == Kind::Statement
            && claim.group == r.group
            && self
                .references
                .get(&r.id)?
                .iter()
                .any(|&k| self.target(k) == Some(j)))
        .then_some(j)
    }
    pub fn topic(&self, i: usize) -> String {
        let r = &self.rows[i];
        if self.hidden.contains(&i) {
            return r.title.clone();
        }
        if r.concealed() || r.clue {
            return self.safe_heading(i);
        }
        if let Some(j) = self.claim(i) {
            return format!("{}{}", self.topic(j), tr!("nav-proof-of"));
        }
        if r.kind == Kind::Proof {
            let section = self
                .heading(i)
                .map(|h| self.rows[h].safe_caption())
                .unwrap_or_default();
            return format!("{} · {}", tr!("nav-proof"), section)
                .trim_end_matches(" · ")
                .to_owned();
        }
        if let Some(name) = self.names.get(&r.id).filter(|_| r.role == Role::Body) {
            return if r.number.is_empty() {
                name.clone()
            } else {
                format!("{}（{name}）", r.number)
            };
        }
        if r.role == Role::Body
            && r.kind == Kind::Text
            && !r.key().is_empty()
            && r.number.is_empty()
        {
            if let Some(h) = self.heading(i) {
                let n = numeral(&self.rows[h].title);
                if !n.is_empty() {
                    let text = r.title.split('　').next().unwrap_or_default();
                    return format!("{n}　{}", short(text, 48));
                }
            }
        }
        if r.title.trim() == source_labels::CONTENTS
            && self.headings.first().is_some_and(|&h| i < h)
        {
            return tr!("nav-main-toc").into();
        }
        r.safe_caption()
    }
    pub fn path(&self, i: usize, full: bool) -> Vec<usize> {
        let i = self.paragraph(i);
        let mut path = Vec::new();
        if let Some(h) = self.heading(i) {
            let mut depth = i8::MAX;
            let end = self.headings.partition_point(|&k| k <= h);
            for &k in self.headings[..end].iter().rev() {
                let depth_here = self.rows[k].level;
                if depth_here < depth {
                    if full || depth_here <= 2 || k == i {
                        path.push(k)
                    }
                    depth = depth_here;
                    if depth <= 1 {
                        break;
                    }
                }
            }
            path.reverse();
        }
        let r = &self.rows[i];
        if r.role == Role::Body
            && r.kind != Kind::Heading
            && (r.kind != Kind::Text || !r.number.is_empty())
        {
            path.push(i)
        }
        path
    }
    pub fn short_section(&self, i: usize) -> String {
        let title = self.section_name(i);
        if self.rows[i].clue || self.rows[i].concealed() {
            if let Some(n) = title
                .split_whitespace()
                .map(numeral)
                .find(|s| !s.is_empty())
            {
                return format!("§{n}");
            }
        }
        let number = title.split_whitespace().next().unwrap_or_default();
        if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit() || c == '.') {
            format!("§{number}")
        } else {
            short(&title, 12)
        }
    }
    pub fn targets(&self, i: usize) -> Vec<usize> {
        let i = self.paragraph(i);
        let mut seen = HashSet::new();
        if self.hidden.contains(&i) {
            return vec![];
        }
        let claim = self.claim(i);
        self.references
            .get(&self.rows[i].id)
            .into_iter()
            .flatten()
            .filter_map(|&k| self.target(k))
            .filter(|&k| k != i && Some(k) != claim && seen.insert(k))
            .collect()
    }
    pub fn hint(&self, i: usize) -> String {
        let title = self.topic(i);
        let mut parts: Vec<_> = self
            .path(i, true)
            .into_iter()
            .filter(|&k| k != i)
            .map(|k| self.topic(k))
            .collect();
        if parts.last() != Some(&title) {
            parts.push(title)
        }
        let mut hint = parts.join(" › ");
        let body = if self.rows[i].role == Role::Body {
            self.summary(i, &Columns::default(), 150)
        } else {
            self.intro(i, false)
        };
        if !body.is_empty() {
            hint.push_str(&format!("\n{}", short(&body, 240)))
        }
        format!("{hint}\np.{}", self.rows[i].site.page + 1)
    }
    pub fn nearby(&self, i: usize) -> String {
        let Some(r) = self.rows.get(i) else {
            return String::new();
        };
        if r.role == Role::Contents {
            return r.title.clone();
        }
        self.heading(i)
            .map(|j| self.topic(j))
            .unwrap_or_else(|| r.caption())
    }
    pub fn return_title(&self, site: Site) -> String {
        let Some(i) = self.nearest(site).map(|k| {
            if self.rows[k].site == site {
                self.paragraph(k)
            } else {
                self.reading_at(site).unwrap_or(k)
            }
        }) else {
            return format!("p.{}", site.page + 1);
        };
        let k = self.proof_members.get(&i).copied().unwrap_or(i);
        if self.hidden.contains(&i) || self.hidden.contains(&k) {
            return tr!("peek-protected").into();
        }
        if self.rows[k].kind == Kind::Text && !self.rows[k].concealed() && !self.rows[k].clue {
            self.nearby(k)
        } else {
            self.topic(k)
        }
    }
    pub fn source_line(&self, site: Site) -> String {
        let Some(i) = self.nearest(site) else {
            return String::new();
        };
        let k = self.paragraph(i);
        let r = &self.rows[k];
        if self.hidden.contains(&i) || self.hidden.contains(&k) || r.concealed() || r.clue {
            return String::new();
        }
        let text = self.rows[i].link_text.as_deref().unwrap_or("").trim();
        if !text.is_empty() {
            if let Some((before, after)) = r.body.split_once(text) {
                let left = before.rsplit(['。', '\n']).next().unwrap_or("");
                let start = left.char_indices().rev().nth(12).map_or(0, |(n, _)| n);
                let tail = after.split_inclusive(['。', '\n']).next().unwrap_or("");
                return short(&format!("{}{}{}", &left[start..], text, tail), 56);
            }
            return short(text, 56);
        }
        short(&r.body, 56)
    }
    pub fn resolve(&self, v: &Visit) -> Vec<usize> {
        if v.revision == self.revision
            && self
                .rows
                .get(v.index)
                .is_some_and(|r| r.site == v.site && r.role == v.role)
        {
            return vec![v.index];
        }
        let mut hits = Vec::new();
        for (i, r) in self.rows.iter().enumerate() {
            if r.role != v.role {
                continue;
            }
            if !v.label.is_empty() {
                if !r.labels.contains(&v.label) {
                    continue;
                }
                if r.role == Role::Use && short(&r.body, 120) != v.context {
                    continue;
                }
                // A renamed contents row can only be restored if unique.
                // Never resolve one of several outlines by a stale page number.
            } else if short(&r.body, 120) != v.context || r.caption() != v.title {
                continue;
            }
            hits.push(i);
        }
        hits
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Visit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overview: Option<Box<OverviewState>>,
    #[serde(default)]
    pub destination: String,
    #[serde(default)]
    protected: bool,
    pub file: String,
    pub app: String,
    pub revision: String,
    pub index: usize,
    pub role: Role,
    pub kind: Kind,
    pub site: Site,
    pub label: String,
    pub title: String,
    pub context: String,
    pub section: String,
    pub time: i64,
    pub note: String,
    pub caret: Option<usize>,
}
impl Visit {
    pub fn new(idx: &Index, index: usize, file: &str, app: &str, caret: Option<usize>) -> Self {
        let r = &idx.rows[index];
        Self {
            overview: None,
            protected: r.concealed()
                || r.clue
                || idx.hidden.contains(&index)
                || idx.proof_members.contains_key(&idx.paragraph(index)),
            destination: if let Some(&proof) = idx.proof_members.get(&idx.paragraph(index)) {
                idx.topic(proof)
            } else if r.concealed() || r.clue || idx.hidden.contains(&index) {
                idx.topic(index)
            } else if r.role == Role::Use || r.kind == Kind::Text {
                idx.nearby(idx.paragraph(index))
            } else {
                idx.topic(index)
            },
            file: file.into(),
            app: app.into(),
            revision: idx.revision.clone(),
            index,
            role: r.role,
            kind: if idx.proof_members.contains_key(&idx.paragraph(index)) {
                Kind::Proof
            } else {
                r.kind
            },
            site: r.site,
            label: r.key().into(),
            title: r.caption(),
            context: short(&r.body, 120),
            section: short(&r.section, 150),
            time: chrono::Local::now().timestamp(),
            note: String::new(),
            caret,
        }
    }
    pub fn same(&self, v: &Self) -> bool {
        self.file == v.file && self.revision == v.revision && self.index == v.index
    }
    // A numbered location and a paragraph title can differ even for ordinary
    // text. Redact using the row classification, never by comparing captions.
    pub fn protected(&self) -> bool {
        self.protected
            || (self.destination.is_empty()
                && (is_answer(&self.title)
                    || is_answer(&self.section)
                    || is_clue(&self.title)
                    || is_clue(&self.section)
                    || answer_key(&self.label)))
    }
    pub fn safe_name(&self) -> &str {
        if !self.destination.is_empty() {
            return &self.destination;
        }
        if self.protected() {
            tr!("nav-answer")
        } else {
            &self.title
        }
    }
    pub fn when(&self) -> String {
        chrono::DateTime::from_timestamp(self.time, 0)
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%m/%d %H:%M")
                    .to_string()
            })
            .unwrap_or_default()
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Columns {
    pub start_pane: String,
    pub step_unit: String,
    pub sketch_only: bool,
    pub visible: [bool; 2],
    pub widths: [f32; 2],
    pub beside: bool,
    pub style: u8,
    pub detail: u8,
    pub hide_marks: bool,
    pub hide_answers: bool,
    pub hide_clues: bool,
    pub review_answers: bool,
    pub hide_proofs: bool,
    pub notes: [bool; 3],
    pub spread: bool,
}
impl Columns {
    pub fn study_visible(&self, clue: bool) -> bool {
        self.review_answers || (clue && self.hide_answers && !self.hide_clues)
    }
}
impl Default for Columns {
    fn default() -> Self {
        Self {
            sketch_only: false,
            start_pane: String::new(),
            step_unit: String::new(),
            visible: [true, true],
            widths: [256., 310.],
            beside: false,
            style: 0,
            detail: 2,
            hide_marks: false,
            hide_answers: false,
            hide_clues: false,
            review_answers: false,
            hide_proofs: false,
            notes: [false; 3],
            spread: false,
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedSearch {
    pub expanded: bool,
    pub query: String,
    pub kind: Option<Kind>,
    pub position: usize,
    pub period: usize,
    pub scope: u8,
    pub app: Option<String>,
    pub offset: usize,
    pub selected: usize,
    pub scroll: f32,
    pub filters: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowserState {
    pub search: Option<SavedSearch>,
    pub overview: OverviewState,
    pub right: String,
    pub comparison: Option<(String, String, String, usize, Kind)>,
    pub collapsed: Vec<String>,
    pub opened: Vec<String>,
    pub extras: Vec<String>,
    pub expanded: bool,
    pub query: String,
    pub list: String,
    pub kind: Option<Kind>,
    pub position: usize,
    pub period: usize,
    pub paper: bool,
    pub surroundings: bool,
    pub graph: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkspaceMark {
    #[serde(default)]
    pub browser: BrowserState,
    #[serde(default)]
    pub selection: Option<std::ops::Range<usize>>,
    #[serde(default)]
    pub show_pin: bool,
    #[serde(default)]
    pub roles: [String; 3],
    #[serde(default)]
    pub native: [bool; 2],
    pub mode: String,
    pub layout: Columns,
    pub body: Visit,
    pub reference: Option<Visit>,
    pub pinned: Option<Visit>,
    pub writing: bool,
}
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Ledger {
    #[serde(skip)]
    pub forgotten: Vec<(String, String, String, usize, i64)>,
    #[serde(skip)]
    pub cleared: bool,
    pub session_only: bool,
    pub study: Vec<Visit>,
    pub review: Vec<Visit>,
    pub columns: HashMap<String, Columns>,
    pub work: Vec<WorkspaceMark>,
    pub recent: Vec<WorkspaceMark>,
    pub side_history: Vec<Visit>,
    pub paused: bool,
    pub no_hover: bool,
    pub hover_speed: u8,
    pub history: Vec<Visit>,
    pub stars: Vec<Visit>,
    #[serde(skip)]
    pub pins: Vec<Visit>,
}
impl Ledger {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        match std::fs::read(path) {
            Ok(data) => Ok(serde_json::from_slice(&data)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    /// Finish a session without retrospectively recording its private visits.
    /// Explicit bookmarks, removals and preferences are already in the saved copy.
    pub fn toggle_retention(&mut self, path: &Path) -> anyhow::Result<()> {
        self.save(path)?;
        let mut next = Self::load(path)?;
        next.session_only = !self.session_only;
        next.save(path)?;
        next.pins = std::mem::take(&mut self.pins);
        *self = next;
        Ok(())
    }
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        use std::io::Write;
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        if self.session_only {
            let mut saved = self.clone();
            // Session mode must not erase previously persisted visits.
            let old = Self::load(path)?;
            saved.history = old.history;
            saved.side_history = old.side_history;
            saved.recent = old.recent;
            saved.study = old.study;
            if self.cleared {
                saved.history.clear();
                saved.side_history.clear();
                saved.recent.clear();
            }
            for log in [&mut saved.history, &mut saved.side_history] {
                log.retain(|v| {
                    !self.forgotten.iter().any(|(app, file, rev, k, time)| {
                        app == &v.app
                            && file == &v.file
                            && rev == &v.revision
                            && *k == v.index
                            && *time == v.time
                    })
                });
            }
            serde_json::to_writer(&mut tmp, &saved)?;
        } else {
            serde_json::to_writer(&mut tmp, self)?;
        }
        tmp.flush()?;
        tmp.persist(path)?;
        Ok(())
    }
    pub fn add(&mut self, v: Visit) {
        if self.paused {
            return;
        }
        if self
            .history
            .last()
            .is_some_and(|old| old.app == v.app && old.same(&v))
        {
            self.history.pop();
        }
        self.history.push(v);
        if self.history.len() > 512 {
            self.history.drain(0..self.history.len() - 512);
        }
    }
}

#[path = "destinations.rs"]
mod destinations;

#[path = "argument.rs"]
mod argument;
pub use argument::{excerpt, Argument, OverviewState};
