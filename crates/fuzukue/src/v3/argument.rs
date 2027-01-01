//! Per-edition reading index. Only the printed passage, its explicit references
//! and inert author metadata are used. Candidate links never become evidence.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct OverviewState {
    pub scope: u8,
    pub density: u8,
    pub pin: Option<String>,
    pub folds: BTreeMap<String, bool>,
    pub follow: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Argument {
    label: String,
    pub name: String,
    pub point: String,
    basis: String,
    pub steps: Vec<String>,
    anchors: Vec<String>,
    #[serde(skip)]
    pub locations: Vec<Option<usize>>,
    claim: String,
    formula: String,
    uses: Vec<String>,
    pub role: String,
    pub status: String,
    pub premise: String,
    pub conclusion: String,
    pub source: String,
    pub card: String,
    pub code: String,
    pub lean: String,
    pub record: String,
    #[serde(skip)]
    pub math: String,
    #[serde(skip)]
    pub primary: Option<usize>,
    #[serde(skip)]
    pub candidates: Vec<usize>,
    #[serde(skip)]
    pub excerpt: String,
    #[serde(skip)]
    pub sequence: Vec<String>,
    #[serde(skip)]
    pub heading_items: Vec<usize>,
    #[serde(skip)]
    pub missing_terms: Vec<String>,
}

impl Argument {
    pub(super) fn explicit_claim(&self) -> bool {
        !self.claim.is_empty()
    }
}

pub fn excerpt(s: &str, n: usize) -> String {
    let text = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= n {
        return text;
    }
    let prefix = short(&text, n);
    let head = prefix
        .rsplit_once(['。', '！', '？'])
        .map(|(p, _)| p.len())
        .filter(|&k| k > prefix.len() / 3)
        .map_or(prefix.as_str(), |k| {
            &prefix[..k + prefix[k..].chars().next().unwrap().len_utf8()]
        });
    format!("{head}…")
}

fn steps(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    let push = |text: &str, out: &mut Vec<String>| {
        let sentence = text
            .trim()
            .trim_end_matches(['□', '∎', '\u{fffc}'])
            .trim_end();
        if !sentence.is_empty() {
            out.push(excerpt(sentence, 140))
        }
    };
    for (at, ch) in s.char_indices() {
        let end = at + ch.len_utf8();
        if matches!(ch, '。' | '！' | '？' | '\n')
            || ch == '.' && s[end..].starts_with(char::is_whitespace)
        {
            push(&s[start..end], &mut out);
            start = end;
        }
    }
    push(&s[start..], &mut out);
    out
}

impl Default for OverviewState {
    fn default() -> Self {
        Self {
            scope: 2,
            density: 2,
            pin: None,
            folds: BTreeMap::new(),
            follow: true,
        }
    }
}
impl Index {
    pub fn address(&self, i: usize) -> String {
        let r = &self.rows[i];
        if r.key().is_empty() {
            format!("@{}:{}", self.revision, i)
        } else {
            format!("#{}", r.key())
        }
    }
    pub fn address_row(&self, address: &str) -> Option<usize> {
        if let Some(s) = address.strip_prefix('@') {
            let (rev, n) = s.rsplit_once(':')?;
            let k = n.parse::<usize>().ok()?;
            return (rev == self.revision && self.rows.get(k)?.role == Role::Body).then_some(k);
        }
        let name = address.strip_prefix('#')?;
        let mut hits = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.role == Role::Body && r.key() == name);
        let (k, _) = hits.next()?;
        hits.next().is_none().then_some(k)
    }
    pub fn range_for(&self, i: usize, scope: u8) -> std::ops::Range<usize> {
        let i = self.paragraph(i);
        if scope == 0 {
            return i..i + 1;
        }
        if scope >= 4 {
            return 0..self.rows.len();
        }
        let level = 4 - scope as i8;
        let start = self
            .headings
            .iter()
            .copied()
            .take_while(|&k| k <= i)
            .filter(|&k| self.rows[k].level <= level)
            .last();
        let Some(start) = start else {
            return 0..self
                .headings
                .iter()
                .copied()
                .find(|&k| self.rows[k].level <= level)
                .unwrap_or(self.rows.len());
        };
        let end = self
            .headings
            .iter()
            .copied()
            .find(|&k| k > start && self.rows[k].level <= self.rows[start].level)
            .unwrap_or(self.rows.len());
        start..end
    }
    pub fn guarded(&self, i: usize, c: &Columns) -> bool {
        let row = &self.rows[i];
        self.hidden.contains(&i) || ((row.clue || row.concealed()) && !c.study_visible(row.clue))
    }
    fn edge(&mut self, from: usize, to: usize) {
        if from == to {
            return;
        }
        let list = self.sources.entry(from).or_default();
        if !list.contains(&to) {
            list.push(to);
            self.consumers.entry(to).or_default().push(from)
        }
    }
    pub(super) fn index_argument(
        &mut self,
        prose: &BTreeMap<usize, Passage>,
        annotations: Vec<(usize, String)>,
    ) {
        let body: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| (r.role == Role::Body).then_some(i))
            .collect();
        let mut labels = HashMap::new();
        for &i in &body {
            for label in &self.rows[i].labels {
                labels
                    .entry(label.clone())
                    .and_modify(|k| *k = None)
                    .or_insert(Some(i));
            }
        }
        let lookup = |s: &str| {
            labels
                .get(s)
                .or_else(|| labels.get(&format!("point-{s}")))
                .copied()
                .flatten()
        };
        let mut custom = HashMap::new();
        for (line, text) in annotations {
            let parsed = serde_json::from_str::<Argument>(&text).ok();
            if let Some((k, a)) = parsed.and_then(|a| Some((lookup(&a.label)?, a))) {
                if let std::collections::hash_map::Entry::Vacant(e) = custom.entry(k) {
                    e.insert(a);
                    continue;
                }
            }
            self.warnings
                .push(format!("{} · L{line}", tr!("outline-invalid")));
        }
        // A proof may continue across paragraphs and displayed math. Only
        // group the tail when a closing mark actually occurs before a boundary.
        let mut start = None;
        for (pos, &i) in body.iter().enumerate() {
            let r = &self.rows[i];
            match r.kind {
                Kind::Proof => {
                    start = Some(pos);
                    self.proof_members.insert(i, i);
                }
                Kind::Heading | Kind::Definition | Kind::Statement | Kind::Exercise => start = None,
                _ => (),
            }
            if r.body.trim_end().ends_with(['□', '∎']) {
                if let Some(first) = start.take() {
                    for &k in &body[first..=pos] {
                        self.proof_members.insert(k, body[first]);
                    }
                }
            }
        }
        let mut defined = HashSet::new();
        let mut sections = Vec::<usize>::new();
        for &i in &body {
            let mut a = custom.remove(&i).unwrap_or_default();
            let r = &self.rows[i];
            let id = r.id;
            if !a.basis.is_empty() && !r.body.contains(a.basis.as_str()) {
                // A quote supplied by the author belongs to an older edition.
                // Do not display or index its point or its asserted dependencies.
                self.audit.push((i, tr!("outline-review").into()));
                a = Argument::default();
            }
            for key in &a.anchors {
                let target = lookup(key);
                if target.is_none() {
                    self.audit.push((i, tr!("outline-invalid").into()))
                }
                a.locations.push(target);
            }
            let kind = r.kind;
            if !a.name.trim().is_empty() {
                self.names.insert(id, short(a.name.trim(), 96));
            }
            let passage = prose.get(&id);
            if let Some(p) = passage {
                a.math = p.display.clone().unwrap_or_default();
                a.primary = p
                    .equations
                    .iter()
                    .find_map(|id| self.by_id.get(id).copied());
                a.candidates = p
                    .cited_claims
                    .iter()
                    .filter_map(|id| self.by_id.get(id).copied())
                    .collect();
            }
            // Only flag short quoted terms. A missing local name is a
            // drafting prompt, never a claim that a definition is absent.
            if !r.clue && !r.concealed() && !self.proof_members.contains_key(&i) {
                if kind == Kind::Definition {
                    if let Some(name) = self.names.get(&id) {
                        defined.insert(fold(name));
                    }
                } else if kind == Kind::Statement {
                    for term in r
                        .body
                        .split('「')
                        .skip(1)
                        .filter_map(|s| s.split_once('」').map(|(p, _)| p.trim()))
                    {
                        if (2..=22).contains(&term.chars().count())
                            && !term.contains(['。', '、', '？', '！'])
                            && !defined.contains(&fold(term))
                            && !a.missing_terms.iter().any(|t| t == term)
                        {
                            a.missing_terms.push(term.to_owned());
                            if a.missing_terms.len() == 3 {
                                break;
                            }
                        }
                    }
                }
            }
            if kind == Kind::Heading {
                sections.retain(|&h| self.rows[h].level < r.level);
                sections.push(i);
            } else {
                let text = r.reading_parts().1.trim();
                let text = if kind == Kind::Proof {
                    text.split_once('　')
                        .filter(|(s, _)| Kind::detect("", s) == Kind::Proof)
                        .map_or(text, |(_, t)| t)
                } else {
                    text
                };
                let links = self.references.get(&r.id);
                let directory = links.is_some_and(|list| {
                    !list.is_empty()
                        && list.iter().all(|&k| {
                            self.target(k)
                                .is_some_and(|j| self.rows[j].kind == Kind::Heading)
                        })
                        && !text.contains(['。', '？', '！', '?', '!'])
                });
                if !directory
                    && !text.starts_with(['←', '↩', '↑'])
                    && !terms("contents").iter().any(|s| text.starts_with(*s))
                    && text != "\u{fffc}"
                {
                    a.excerpt = excerpt(text, 165);
                    if kind == Kind::Proof {
                        a.sequence = steps(text)
                    }
                }
                for &h in &sections {
                    let parent = self.argument.get_mut(&h).unwrap();
                    if parent.excerpt.is_empty()
                        && kind == Kind::Text
                        && !a.excerpt.is_empty()
                        && !self.proof_members.contains_key(&i)
                        && !r.clue
                        && !r.concealed()
                    {
                        parent.excerpt = a.excerpt.clone()
                    }
                    if matches!(kind, Kind::Statement | Kind::Definition | Kind::Exercise)
                        && parent.heading_items.len() < 6
                        && !self.proof_members.contains_key(&i)
                        && !r.clue
                        && !r.concealed()
                    {
                        parent.heading_items.push(i)
                    }
                }
            }
            let mut edges = self.targets(i);
            if let Some(&j) = self.proof_members.get(&i).filter(|&&j| j != i) {
                if let Some(parent) = self.argument.get_mut(&j) {
                    if parent.steps.is_empty() && !a.excerpt.is_empty() && !r.concealed() && !r.clue
                    {
                        parent.sequence.push(a.excerpt.clone());
                        parent.locations.push(Some(i));
                    }
                }
            }
            if kind == Kind::Proof && a.steps.is_empty() {
                a.locations = vec![Some(i); a.sequence.len()]
            }
            if !a.claim.is_empty() {
                self.claims.remove(&id);
                match lookup(&a.claim)
                    .filter(|&j| kind == Kind::Proof && self.rows[j].kind == Kind::Statement)
                {
                    Some(j) => {
                        self.claims.insert(id, self.rows[j].id);
                    }
                    None => self.audit.push((i, tr!("outline-invalid").into())),
                }
            }
            if !a.formula.is_empty() {
                if let Some(j) = lookup(&a.formula).filter(|&j| self.rows[j].kind == Kind::Formula)
                {
                    a.primary = Some(j);
                    edges.push(j)
                } else {
                    self.audit.push((i, tr!("outline-invalid").into()))
                }
            }
            if a.primary.is_none() {
                a.primary = edges
                    .iter()
                    .copied()
                    .find(|&j| self.rows[j].kind == Kind::Formula);
            }
            for key in &a.uses {
                if let Some(j) = lookup(key).filter(|j| *j != i) {
                    edges.push(j)
                } else {
                    self.audit.push((i, tr!("outline-invalid").into()))
                }
            }
            let claim = if !a.claim.is_empty() && !self.claims.contains_key(&id) {
                None
            } else {
                self.claim(i)
            };
            if kind == Kind::Proof {
                if let Some(j) = claim {
                    self.proof_map.entry(j).or_default().push(i);
                } else {
                    if a.candidates.is_empty() {
                        a.candidates = edges
                            .iter()
                            .copied()
                            .filter(|&j| self.rows[j].kind == Kind::Statement)
                            .collect();
                    }
                    self.audit.push((i, tr!("outline-unbound").into()))
                }
            }
            for j in edges {
                if Some(j) != claim {
                    self.edge(i, j)
                }
            }
            self.argument.insert(i, a);
        }
        self.index_terms();
    }
    fn index_terms(&mut self) {
        for (&i, a) in &self.argument {
            let mut text = vec![
                self.topic(i),
                a.name.clone(),
                a.point.clone(),
                a.steps.join(" "),
                a.math.clone(),
                a.premise.clone(),
                a.conclusion.clone(),
                a.role.clone(),
                a.status.clone(),
                a.source.clone(),
                a.lean.clone(),
                a.record.clone(),
                a.code.clone(),
                a.card.clone(),
            ];
            for k in self
                .sources
                .get(&i)
                .into_iter()
                .flatten()
                .chain(self.consumers.get(&i).into_iter().flatten())
            {
                if !self.hidden.contains(k) && !self.rows[*k].concealed() && !self.rows[*k].clue {
                    text.push(self.topic(*k));
                }
            }
            if let Some(j) = a.primary.and_then(|k| self.argument.get(&k)) {
                if !self.rows[a.primary.unwrap()].concealed() && !self.rows[a.primary.unwrap()].clue
                {
                    if !self.hidden.contains(&a.primary.unwrap()) {
                        text.push(j.math.clone())
                    }
                }
            }
            self.rows[i]
                .search
                .push_str(&fold(&format!(" {}", text.join(" "))));
        }
    }
    pub(super) fn redact_argument(&mut self) {
        self.argument.retain(|i, _| !self.hidden.contains(i));
        for a in self.argument.values_mut() {
            if a.locations
                .iter()
                .flatten()
                .any(|k| self.hidden.contains(k))
            {
                a.steps.clear();
                a.sequence.clear();
                a.locations.clear();
            }
            a.primary = a.primary.filter(|k| !self.hidden.contains(k));
            a.heading_items.retain(|k| !self.hidden.contains(k));
            a.candidates.retain(|k| !self.hidden.contains(k));
            if self.masks.0 {
                a.steps.clear();
            }
        }
        for edges in [&mut self.sources, &mut self.consumers, &mut self.proof_map] {
            edges.retain(|k, links| {
                links.retain(|i| !self.hidden.contains(i));
                !self.hidden.contains(k) && !links.is_empty()
            });
        }
        // Rebuild rather than leaving terms contributed by a now hidden neighbour.
        for (i, r) in self.rows.iter_mut().enumerate() {
            if !self.hidden.contains(&i) {
                r.search = fold(&format!(
                    "{} {} {} {} {} {} {} p.{}",
                    r.title,
                    r.body,
                    r.section,
                    r.labels.join(" "),
                    r.number,
                    r.kind.name(),
                    self.aliases.get(&i).map_or("", String::as_str),
                    r.site.page + 1
                ))
            }
        }
        self.index_terms();
    }
    pub fn summary(&self, i: usize, c: &Columns, n: usize) -> String {
        if self.guarded(i, c) {
            return tr!("peek-protected").into();
        }
        let Some(a) = self.argument.get(&i) else {
            return excerpt(&self.intro(i, true), n);
        };
        let authored = !a.point.is_empty();
        let row = &self.rows[i];
        if row.kind == Kind::Proof && !authored {
            let items = if a.steps.is_empty() {
                &a.sequence
            } else {
                &a.steps
            };
            if let Some(first) = items.first() {
                let first = if a.steps.is_empty()
                    && items.len() > 2
                    && first.chars().count() < 24
                    && self.claim(i).is_some_and(|j| {
                        let number = &self.rows[j].number;
                        !number.is_empty() && first.starts_with(number)
                    }) {
                    &items[1]
                } else {
                    first
                };
                let end = items.last().filter(|_| items.len() > 1);
                return if let Some(end) = end {
                    format!("{} → {}", excerpt(first, n / 2), excerpt(end, n / 2))
                } else {
                    excerpt(first, n)
                };
            }
        }
        if !a.math.is_empty() {
            return excerpt(&a.math, n);
        }
        let mut result = if authored {
            format!("{} · {}", tr!("outline-author"), excerpt(&a.point, n))
        } else {
            excerpt(&a.excerpt.replace('\u{fffc}', "…"), n)
        };
        if let Some(k) = a.primary.filter(|k| !self.guarded(*k, c)) {
            if let Some(eq) = self.argument.get(&k).filter(|eq| !eq.math.is_empty()) {
                result = format!("{}\n{}", excerpt(&eq.math, 90), result);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn synthetic() -> Index {
        let mut nodes = Vec::new();
        let mut passages = Vec::new();
        for (id, (key, level, family, title)) in [
            ("open", Some(2), "", "1.1 Opening"),
            ("term", None, "definition", "Definition"),
            ("consequence", None, "theorem", "Theorem 1"),
            ("relation", None, "equation", "(1)"),
            (
                "reason",
                None,
                "proof",
                "Proof. Assume condition. Apply rule.",
            ),
            ("", None, "", "privateend. □"),
            ("alternate", None, "proof", "Proof. By induction. □"),
            ("after", Some(2), "", "1.2 Next"),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 12 + id * 24;
            let site = json!({"page":0,"left":5,"right":95,"top":y,"bottom":y+12});
            let labels = if key.is_empty() { vec![] } else { vec![key] };
            nodes.push(json!({"id":id,"sites":[site],"level":level,"family":family,"title":title,"labels":labels,"contents":[],"uses":[]}));
            passages.push(json!({"id":id,"site":site,"text":title,"section":0,"display":(id==3).then_some("A ⇒ B")}));
        }
        let annotation = |s: serde_json::Value| s.to_string();
        let notes = vec![
            (
                0,
                annotation(json!({"label":"term","basis":"no longer here","point":"obsolete"})),
            ),
            (
                1,
                annotation(
                    json!({"label":"consequence","name":"Rule","point":"If A then B","formula":"relation","uses":["term"]}),
                ),
            ),
            (
                2,
                annotation(json!({"label":"reason","claim":"consequence"})),
            ),
            (
                3,
                annotation(
                    json!({"label":"alternate","claim":"consequence","steps":["privateauthor"]}),
                ),
            ),
            (4, annotation(json!({"label":"after","formula":"missing"}))),
            (5, annotation(json!({"label":"gone"}))),
        ];
        let part =
            serde_json::from_value(json!({"targets":nodes,"passages":passages,"outline":notes}))
                .unwrap();
        Index::new(vec![part], "edition".into(), 1, 300., 400.)
    }
    #[test]
    fn distant_proofs_named_result_formula_and_reverse_uses() {
        let idx = synthetic();
        assert_eq!(steps("First. Second. \u{fffc}"), ["First.", "Second."]);
        assert!(!idx.rows[1].search.contains("obsolete"));
        assert!(idx.audit.iter().any(|(i, _)| *i == 1));
        assert_eq!(idx.topic(2), "Rule");
        let text = idx.summary(2, &Columns::default(), 120);
        assert!(text.contains("A ⇒ B") && text.contains("If A then B"));
        assert_eq!(idx.proof_map[&2], [4, 6]);
        assert_eq!(idx.consumers[&1], [2]);
        assert_eq!(idx.claim(6), Some(2));
        assert_eq!(idx.proof_members[&5], 4);
        assert_eq!(idx.argument[&4].locations.last(), Some(&Some(5)));
        assert_eq!(idx.audit.last().unwrap().0, 7);
        assert_eq!(idx.warnings.len(), 1);
    }
    #[test]
    fn masking_removes_proof_steps_and_search_terms() {
        let idx = synthetic().study(true, true, true);
        assert!(!idx.proof_map.contains_key(&2));
        for i in 4..=6 {
            assert!(idx.hidden.contains(&i));
            assert!(!idx.argument.contains_key(&i));
            assert!(idx.rows[i].body.is_empty());
        }
        assert!(idx.rows.iter().all(|r| !r.search.contains("private")));
        assert!(idx.argument.contains_key(&2));
    }
    #[test]
    fn same_page_scopes_and_addresses_across_editions() {
        let mut idx = synthetic();
        assert_eq!(idx.range_for(5, 2), 0..7);
        assert_eq!(idx.range_for(3, 0), 3..4);
        assert_eq!(idx.range_for(7, 4), 0..8);
        let labeled = idx.address(2);
        let anonymous = idx.address(5);
        assert_eq!(idx.address_row(&anonymous), Some(5));
        idx.revision.push('x');
        assert_eq!(idx.address_row(&labeled), Some(2));
        assert_eq!(idx.address_row(&anonymous), None);
        let mut state: OverviewState = serde_json::from_str("{}").unwrap();
        assert_eq!(state, OverviewState::default());
        state.pin = Some(labeled.clone());
        state.folds.insert(labeled, true);
        assert_eq!(
            state,
            serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap()
        );
    }
}
