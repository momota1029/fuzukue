//! Reading relationships are reconstructed once per accepted layout. Keep
//! navigation addresses distinct from exercise numbering and from history.
use super::*;

impl Index {
    pub(super) fn index_reading(&mut self) {
        let mut scope = Vec::<(i8, usize, bool, bool)>::new();
        let mut roles = HashMap::new();
        for (i, r) in self.rows.iter().enumerate() {
            if r.role != Role::Body {
                continue;
            }
            if r.kind == Kind::Heading {
                scope.retain(|(l, ..)| *l < r.level);
                let answer = is_answer(&r.title) || r.labels.iter().any(|s| answer_key(s));
                let clue = is_clue(&r.title);
                scope.push((r.level, i, answer, clue));
            }
            let answer = scope.iter().any(|s| s.2) || r.concealed();
            let clue = !answer && (scope.iter().any(|s| s.3) || is_clue(&r.section));
            let at = scope.last().map_or(i, |s| s.1);
            roles.insert(r.id, (at, answer, clue));
        }
        for (i, r) in self.rows.iter_mut().enumerate() {
            let id = if r.role == Role::Use {
                r.owner
            } else {
                Some(r.id)
            };
            if let Some(&(h, answer, clue)) = id.and_then(|id| roles.get(&id)) {
                r.protected = answer;
                r.clue = clue;
                self.study_heading.insert(i, h);
            }
        }
        let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let mut captions: HashMap<String, (usize, usize)> = HashMap::new();
        let mut seen = HashSet::new();
        let mut practice = BTreeMap::new();
        for (i, r) in self.rows.iter().enumerate() {
            if r.role == Role::Body && !r.concealed() && !r.clue {
                let heading = r.kind == Kind::Heading && reading_role(&r.title, "exercise");
                if heading {
                    practice.insert(i, i);
                } else if r.kind == Kind::Exercise
                    && !r.number.is_empty()
                    && !practice.contains_key(&self.study_root(i))
                {
                    practice.insert(i, i);
                }
            }
            if r.role != Role::Use {
                continue;
            }
            self.link_count += 1;
            let Some(to) = self.target(i) else {
                self.audit.push((i, tr!("peek-missing").into()));
                continue;
            };
            let dest = &self.rows[to];
            let from = self.study_root(i);
            let h = self.study_root(to);
            let label = r.link_text.as_deref().unwrap_or_default().trim();
            if !self.rows[from].concealed()
                && !self.rows[from].clue
                && from != h
                && self.rows[from].level >= 2
            {
                let source = terms("source").iter().any(|key| label.contains(*key));
                if (dest.concealed() || dest.clue) && dest.level >= 2 || source {
                    let list = groups.entry(from).or_default();
                    let k = if source { to } else { h };
                    if !list.contains(&k) {
                        list.push(k)
                    }
                }
            }
            if dest.title.is_empty() && dest.number.is_empty() {
                self.audit.push((i, tr!("peek-empty").into()));
            }
            if label.is_empty() {
                continue;
            }
            self.named_links += 1;
            let expected = numeral(&dest.title);
            // A source pointer can identify both its index section and the
            // passage it documents. Compare each with its own destination.
            let (caption, qualifier) = label
                .strip_suffix('）')
                .and_then(|s| s.rsplit_once('（'))
                .filter(|(s, n)| {
                    terms("source").iter().any(|key| s.contains(*key)) && !numeral(n).is_empty()
                })
                .map_or((label, None), |(s, n)| (s, Some(n)));
            let shown = caption
                .split_whitespace()
                .map(numeral)
                .find(|s| !s.is_empty());
            let source_section = qualifier
                .and_then(|_| self.major_heading(to))
                .map(|k| numeral(&self.rows[k].title));
            let actual = qualifier.or(shown);
            let problem = if terms("generic").contains(&label) {
                Some(tr!("peek-generic"))
            } else if (!expected.is_empty() && actual.is_some_and(|n| n != expected))
                || source_section
                    .zip(shown)
                    .is_some_and(|(a, b)| !a.is_empty() && a != b)
            {
                Some(tr!("peek-wrong"))
            } else if !expected.is_empty() && shown.is_none() && !label.starts_with('第') {
                Some(tr!("peek-plain"))
            } else if is_answer(label) && !dest.concealed() {
                Some(tr!("peek-conflict"))
            } else {
                None
            };
            if let Some(reason) = problem {
                self.audit.push((i, reason.into()));
            }
            if let Some(&(prev, other)) = captions.get(label) {
                if prev != to {
                    for k in [other, i] {
                        if seen.insert(k) {
                            self.audit.push((k, tr!("peek-ambiguous").into()));
                        }
                    }
                }
            } else {
                captions.insert(label.into(), (to, i));
            }
        }
        for (exercise, mut list) in groups {
            if !list
                .iter()
                .any(|&k| self.rows[k].concealed() || self.rows[k].clue)
            {
                continue;
            }
            if list.iter().any(|&k| self.rows[k].clue)
                && list.iter().any(|&k| self.rows[k].concealed())
            {
                practice.insert(exercise, exercise);
            }
            list.sort_by_key(|&k| {
                if self.rows[k].clue {
                    1
                } else if self.rows[k].concealed() {
                    2
                } else {
                    3
                }
            });
            list.insert(0, exercise);
            for &k in &list {
                if k != exercise && !self.rows[k].clue && !self.rows[k].concealed() {
                    continue;
                }
                let peers = self.companions.entry(k).or_default();
                for &other in &list {
                    if other != k && !peers.contains(&other) {
                        peers.push(other);
                    }
                }
            }
        }
        self.practice = practice
            .into_values()
            .filter(|&i| {
                !self.companions.contains_key(&self.study_root(i)) || self.study_root(i) == i
            })
            .collect();
        self.audit.sort_by_key(|e| e.0);
    }
    pub fn study_root(&self, i: usize) -> usize {
        self.study_heading.get(&i).copied().unwrap_or(i)
    }
    pub fn peers(&self, i: usize) -> &[usize] {
        self.companions
            .get(&i)
            .or_else(|| self.companions.get(&self.study_root(i)))
            .map_or(&[], Vec::as_slice)
    }
    pub fn safe_heading(&self, i: usize) -> String {
        let r = &self.rows[i];
        if !r.concealed() && !r.clue {
            return r.kind.name().into();
        }
        let h = self.study_root(i);
        let title = &self.rows[h].title;
        let n = numeral(title);
        let role = if r.clue {
            tr!("peek-hint")
        } else {
            tr!("nav-answer-kind")
        };
        let question = self.peers(i).iter().copied().find(|&k| {
            !self.rows[k].clue && !self.rows[k].concealed() && self.rows[k].kind == Kind::Heading
        });
        if let Some(k) = question {
            return format!("{role} {n} · {}", self.rows[k].caption());
        }
        if r.kind == Kind::Heading && r.level == 1 && (is_answer(title) || is_clue(title)) {
            return title.clone();
        }
        let key = if n.is_empty() { numeral(&r.title) } else { n };
        format!("{role} {key}").trim().into()
    }
    pub fn intro(&self, i: usize, show: bool) -> String {
        let r = &self.rows[i];
        if self.hidden.contains(&i) || (!show && (r.clue || r.concealed())) {
            return tr!("peek-protected").into();
        }
        if r.kind != Kind::Heading {
            return short(r.reading_parts().1.trim(), 1200);
        }
        let mut lines = Vec::new();
        for (k, p) in self
            .rows
            .iter()
            .enumerate()
            .skip(i + 1)
            .filter(|(_, p)| p.role == Role::Body)
            .take(10)
        {
            if p.kind == Kind::Heading {
                if lines.is_empty()
                    && p.level > r.level
                    && !self.hidden.contains(&k)
                    && !p.clue
                    && !p.concealed()
                {
                    lines.push(self.topic(k));
                    continue;
                }
                break;
            }
            if self.hidden.contains(&k) || (!show && (p.clue || p.concealed())) {
                break;
            }
            let text = p.body.trim();
            if text.is_empty()
                || terms("contents").iter().any(|key| text.starts_with(*key))
                || text.starts_with('←')
                || text.starts_with('↩')
            {
                continue;
            }
            lines.push(short(text, 600));
            if lines.len() == 2 {
                break;
            }
        }
        lines.join("\n")
    }
    pub fn crop(&self, i: usize) -> Option<Site> {
        let row = self.rows.get(i)?;
        if self.hidden.contains(&i) {
            return None;
        }
        let mut b = self
            .bands
            .get(&row.site.page)?
            .iter()
            .find(|(id, _)| *id == row.id)?
            .1;
        if !matches!(
            row.kind,
            Kind::Formula
                | Kind::Figure
                | Kind::Proof
                | Kind::Statement
                | Kind::Definition
                | Kind::Exercise
        ) && !row.body.contains('\u{fffc}')
        {
            return None;
        }
        if row.kind == Kind::Figure {
            for j in [row.id.checked_sub(1), row.id.checked_add(1)]
                .into_iter()
                .flatten()
                .filter_map(|id| self.by_id.get(&id).copied())
            {
                let Some(adj) = self.rows.get(j) else {
                    continue;
                };
                if adj.role == Role::Body
                    && adj.kind == Kind::Text
                    && adj.body.trim() == "\u{fffc}"
                    && adj.site.page == b.page
                    && !self.hidden.contains(&j)
                    && !adj.concealed()
                    && !adj.clue
                {
                    if let Some((_, a)) = self.bands[&b.page].iter().find(|(id, _)| *id == adj.id) {
                        b.top = b.top.min(a.top);
                        b.bottom = b.bottom.max(a.bottom);
                        b.left = b.left.min(a.left);
                        b.right = b.right.max(a.right);
                        break;
                    }
                }
            }
        }
        Some(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn exercise_links_keep_numbers_without_leaking_an_answer() {
        let site = |p| json!({"page":p,"top":10,"bottom":22,"left":10,"right":100});
        let mut targets = Vec::new();
        for (id, (title, key, level)) in [
            ("1.2.1　演習　色を選ぶ", "exercise", 3),
            ("1.2.2　結果の検査", "right-answer", 3),
            ("2　演習の手掛かり", "clues", 1),
            ("2.1　赤の札", "clue", 2),
            ("3　演習の解答", "answers", 1),
            ("3.1　赤の札", "choice-answer", 2),
        ]
        .into_iter()
        .enumerate()
        {
            let uses = match id {
                3 => vec![
                    json!({"site":site(0),"source":0,"group":0,"excerpt":"手掛かり","caption":"手掛かり 2.1","section":""}),
                ],
                5 => vec![
                    json!({"site":site(0),"source":0,"group":0,"excerpt":"解答","caption":"解答 3.1","section":""}),
                ],
                _ => vec![],
            };
            targets.push(json!({"id":id,"level":level,"sites":[site(id)],"title":title,"labels":[key],"contents":[],"uses":uses}));
        }
        let part=serde_json::from_value(json!({"targets":targets,"passages":[{"id":6,"site":site(6),"text":"赤が正解。","section":5}]})).unwrap();
        let idx = Index::new(vec![part], "a".into(), 7, 300., 400.);
        let k = |id| idx.by_id[&id];
        assert_eq!(idx.peers(k(0)), [k(3), k(5)]);
        assert!(idx.hint(k(5)).contains("1.2.1"));
        assert!(idx.hint(k(5)).contains("3.1"));
        assert!(!idx.hint(k(5)).contains("赤"));
        assert!(idx.intro(k(5), true).contains("赤が正解"));
        assert!(!idx.rows[k(1)].concealed());
        assert!(idx.study(false, true, true).hidden.contains(&k(3)));
        let stage = idx.study(false, true, false);
        assert!(!stage.hidden.contains(&k(3)));
        assert!(stage.hidden.contains(&k(6)));
        assert!(!stage.hint(k(5)).contains("赤"));
        assert!(stage.hint(k(5)).contains("1.2.1"));
        let saved = Visit::new(&idx, k(6), "test.yu", "book", None);
        assert!(saved.protected());
        assert!(saved.safe_name().contains("1.2.1"));
        assert!(!saved.safe_name().contains("赤"));
        assert!(!Visit::new(&idx, k(1), "test.yu", "book", None).protected());
        assert_eq!(idx.link_count, 2);
        assert!(idx.audit.is_empty());
    }
    #[test]
    fn a_caption_mismatch_is_reported_without_rewriting_prose() {
        let place = |n| json!({"page":n,"top":10,"bottom":22,"left":10,"right":100});
        let part=serde_json::from_value(json!({"targets":[{"id":2,"level":2,"sites":[place(1)],"title":"1.4　検査","labels":["topic"],"contents":[],"uses":[{"site":place(0),"source":1,"group":null,"section":"","excerpt":"1.3　検査","caption":"1.3　検査"}]}]})).unwrap();
        let idx = Index::new(vec![part], "c".into(), 2, 500., 600.);
        assert_eq!(idx.audit, [(0, tr!("peek-wrong").to_string())]);
        assert_eq!(idx.rows[0].body.as_ref(), "1.3　検査");
    }
}
