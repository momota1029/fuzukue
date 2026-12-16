//! Local candidate discovery. Co-occurrence in one entry is a reading lead.
use super::*;
use regex::RegexSet;

const USAGE: &str = "expected inhibitor-find --drug TEXT [--alias TEXT]... --target TEXT \
    [--gene TEXT]... [--background ID]... [--citation ID]... [--limit N] (ID: PMID:123 or DOI:10.0000/example)";
const DIFFERENTIATION: &[&str] = &[
    "differentiation",
    "differentiate",
    "differentiated",
    "differentiating",
    "分化",
];
const MYOGENIC: &[&str] = &["myogenesis", "myogenic differentiation", "筋分化", "筋形成"];
const MUSCLE: &[&str] = &[
    "muscle",
    "myoblast",
    "myoblasts",
    "myotube",
    "myotubes",
    "c2c12",
    "骨格筋",
    "筋芽細胞",
    "筋管",
];

#[derive(Default, Serialize)]
struct Listing {
    sections: BTreeSet<&'static str>,
    keyword_candidates: usize,
    bibliographic_only: usize,
    excluded: usize,
    conflicting: usize,
    unknown: usize,
    capped: usize,
}

type Listings = BTreeMap<String, Listing>;
const MAX_REFERENCES: usize = 128;
const MAX_SEARCH_OPTIONS: usize = 67;

// Bibliographic identifiers never go through the compound name tokenizer.
fn pmid(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let digits = match raw.split_once(':') {
        Some((prefix, digits)) if prefix.eq_ignore_ascii_case("pmid") => digits,
        _ => raw,
    };
    ((1..=20).contains(&digits.len())
        && !digits.starts_with('0')
        && digits.bytes().all(|b| b.is_ascii_digit()))
    .then(|| format!("PMID:{digits}"))
}

fn doi(raw: &str) -> Option<String> {
    if raw.len() > 540 {
        return None;
    }
    static DOI: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^10\.[0-9]{4,9}/[-._;()/:a-z0-9]+$").unwrap());
    let raw = raw.trim().to_ascii_lowercase();
    let id = [
        "doi:",
        "https://doi.org/",
        "http://doi.org/",
        "https://dx.doi.org/",
        "http://dx.doi.org/",
    ]
    .into_iter()
    .find_map(|prefix| raw.strip_prefix(prefix))
    .unwrap_or(&raw);
    (DOI.is_match(id)
        && id
            .split_once('/')?
            .1
            .bytes()
            .any(|b| b.is_ascii_alphanumeric()))
    .then(|| format!("DOI:{id}"))
}

fn listed_id(value: &str) -> Option<String> {
    let (prefix, raw) = value.split_once(':')?;
    if prefix.eq_ignore_ascii_case("pmid") && raw.bytes().all(|b| b.is_ascii_digit()) {
        pmid(raw)
    } else if prefix.eq_ignore_ascii_case("doi") && raw.starts_with("10.") {
        doi(raw)
    } else {
        None
    }
}

#[derive(Default)]
struct Options<'a> {
    drug: &'a str,
    aliases: Vec<&'a str>,
    target: &'a str,
    genes: Vec<&'a str>,
    listings: Listings,
    limit: Option<usize>,
}

impl<'a> Options<'a> {
    fn parse(args: &'a [String]) -> Result<Self> {
        ensure!(
            args.len() % 2 == 0 && args.len() / 2 <= MAX_SEARCH_OPTIONS + MAX_REFERENCES,
            "{USAGE}"
        );
        let mut opts = Self::default();
        let mut references = 0;
        for pair in args.chunks_exact(2) {
            let (flag, value) = (pair[0].as_str(), pair[1].trim());
            if matches!(flag, "--background" | "--citation") {
                references += 1;
                ensure!(
                    references <= MAX_REFERENCES && value.len() <= 516,
                    "{USAGE}"
                );
                let id = listed_id(value).context(USAGE)?;
                let section = if flag == "--background" {
                    "background"
                } else {
                    "citations"
                };
                opts.listings
                    .entry(id)
                    .or_default()
                    .sections
                    .insert(section);
                continue;
            }
            ensure!(
                !value.starts_with('-')
                    && value.len() <= 128
                    && !value.chars().any(char::is_control)
                    && value.chars().any(char::is_alphanumeric),
                "{USAGE}"
            );
            match flag {
                "--drug" if opts.drug.is_empty() => opts.drug = value,
                "--alias" => opts.aliases.push(value),
                "--target" if opts.target.is_empty() => opts.target = value,
                "--gene" => opts.genes.push(value),
                "--limit" if opts.limit.is_none() => {
                    let limit = value.parse().context("expected --limit from 1 to 200")?;
                    ensure!((1..=200).contains(&limit), "expected --limit from 1 to 200");
                    opts.limit = Some(limit);
                }
                _ => bail!("{USAGE}"),
            }
        }
        ensure!(
            args.len() / 2 - references <= MAX_SEARCH_OPTIONS
                && !opts.drug.is_empty()
                && !opts.target.is_empty(),
            "{USAGE}"
        );
        Ok(opts)
    }
}

fn normalize(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| {
            c.is_whitespace() || matches!(c, '-' | '‐' | '‑' | '‒' | '–' | '—' | '−' | '－')
        })
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn compact(text: &str) -> String {
    normalize(text).replace(' ', "")
}

fn expression(term: &str, optional_spaces: bool) -> String {
    let mut pattern = String::new();
    let mut previous: Option<char> = None;
    for current in normalize(term).chars() {
        if current == ' ' {
            pattern.push_str(if optional_spaces { " ?" } else { " " });
        } else {
            // Letter/number boundaries cover compact identifier spellings.
            if previous.is_some_and(|p| {
                p.is_ascii_alphanumeric()
                    && current.is_ascii_alphanumeric()
                    && p.is_ascii_digit() != current.is_ascii_digit()
            }) {
                pattern.push_str(" ?");
            }
            pattern.push_str(&regex::escape(current.encode_utf8(&mut [0; 4])));
        }
        previous = Some(current);
    }
    if term
        .chars()
        .any(|c| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}'))
        && !term.chars().any(|c| c.is_ascii_alphanumeric())
    {
        pattern
    } else {
        // Japanese prose commonly places an ASCII identifier next to kana
        // or kanji without spaces.
        let boundary = r"[\p{Han}\p{Hiragana}\p{Katakana}[^\p{L}\p{M}\p{N}_]]";
        format!(r"(?:^|{boundary}){pattern}(?:$|{boundary})")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    Compound,
    Target,
    Gene,
    Differentiation,
    Muscle,
}

struct Matcher<'a> {
    terms: Vec<(Role, &'a str)>,
    patterns: RegexSet,
}

type Reasons<'a> = BTreeMap<Role, BTreeSet<&'a str>>;

impl<'a> Matcher<'a> {
    fn scan(&self, text: &str, reasons: &mut Reasons<'a>) {
        for index in self.patterns.matches(&normalize(text)) {
            let (role, term) = self.terms[index];
            reasons.entry(role).or_default().insert(term);
        }
    }

    fn value(&self, value: &Value, reasons: &mut Reasons<'a>) {
        match value {
            Value::String(text) => self.scan(text, reasons),
            Value::Sequence(values) => {
                for value in values {
                    self.value(value, reasons);
                }
            }
            Value::Mapping(fields) => self.fields(fields, reasons),
            _ => {}
        }
    }

    fn fields(&self, fields: &Mapping, reasons: &mut Reasons<'a>) {
        for key in [
            "title",
            "name",
            "product",
            "compound",
            "drug",
            "inhibitor",
            "alias",
            "aliases",
            "description",
            "text",
            "abstract",
            "keywords",
            "tags",
            "about",
            "scope",
            "context",
            "target",
            "targets",
            "molecular_target",
            "gene",
            "genes",
            "system",
            "cell_type",
            "process",
            "endpoint",
            "intervention",
            "treatment",
            "condition",
            "conditions",
            "assay",
            "observation",
            "observations",
            "outcome",
            "finding",
            "methods",
            "summary",
        ] {
            if let Some(value) = fields.get(key) {
                self.value(value, reasons);
            }
        }
    }
}

type ItemNames<'a> = BTreeMap<&'a str, Vec<&'a str>>;

fn item_names<'a>(items: &'a Value, opts: &Options<'_>) -> Result<(ItemNames<'a>, ItemNames<'a>)> {
    let mut by_id = BTreeMap::new();
    let mut by_source: ItemNames<'a> = BTreeMap::new();
    let seeded: BTreeSet<_> = std::iter::once(opts.drug)
        .chain(opts.aliases.iter().copied())
        .map(compact)
        .collect();
    let mut visit = |id, item: &'a Mapping| -> Result<()> {
        let mut names = Vec::new();
        for key in [
            "name", "title", "product", "compound", "drug", "alias", "aliases",
        ] {
            names.extend(text_values(item.get(key)));
        }
        if seeded.contains(&compact(id)) || names.iter().any(|name| seeded.contains(&compact(name)))
        {
            names.retain(|name| name.len() <= 128 && name.chars().any(char::is_alphanumeric));
            ensure!(
                by_id.insert(id, names.clone()).is_none(),
                "duplicate item ID"
            );
            for src in text_values(item.get("src").or_else(|| item.get("sources"))) {
                by_source.entry(src).or_default().push(id);
            }
        }
        Ok(())
    };
    match items {
        Value::Sequence(rows) => {
            for row in rows {
                let row = row.as_mapping().context("expected an item mapping")?;
                visit(string(row.get("id")).context("missing item ID")?, row)?;
            }
        }
        Value::Mapping(rows) => {
            for (id, row) in rows {
                visit(
                    id.as_str().context("expected an item ID")?,
                    row.as_mapping().context("expected an item mapping")?,
                )?;
            }
        }
        Value::Null => {}
        _ => bail!("expected pool/items.yaml to contain a list or mapping"),
    }
    Ok((by_id, by_source))
}

fn text_values(value: Option<&Value>) -> impl Iterator<Item = &str> {
    match value {
        Some(Value::Sequence(values)) => values.as_slice(),
        Some(value) => std::slice::from_ref(value),
        None => &[],
    }
    .iter()
    .filter_map(Value::as_str)
}

fn item_refs(fields: &Mapping) -> impl Iterator<Item = &str> {
    [
        Some(fields),
        fields.get("about").and_then(Value::as_mapping),
        fields.get("scope").and_then(Value::as_mapping),
    ]
    .into_iter()
    .flatten()
    .flat_map(|fields| {
        ["item", "items"]
            .into_iter()
            .flat_map(|key| text_values(fields.get(key)))
    })
}

struct Route {
    id: &'static str,
    label: &'static str,
    hint: &'static str,
    total: usize,
    ranked: [Vec<(usize, Json)>; 3],
}

impl Route {
    fn new(id: &'static str, label: &'static str, hint: &'static str) -> Self {
        Self {
            id,
            label,
            hint,
            total: 0,
            ranked: Default::default(),
        }
    }

    fn json(self, limit: usize, returned: &mut BTreeSet<usize>, listings: &mut Listings) -> Json {
        let candidates: Vec<_> = self
            .ranked
            .into_iter()
            .flatten()
            .take(limit)
            .map(|(index, row)| {
                // Count an entry once even when several routes return it.
                if returned.insert(index) {
                    for id in row["tocris_matches"].as_object().unwrap().keys() {
                        listings.get_mut(id).unwrap().capped -= 1;
                    }
                }
                row
            })
            .collect();
        json!({
            "id": self.id, "label": self.label, "total": self.total,
            "returned": candidates.len(), "truncated": self.total > candidates.len(),
            "candidates": candidates,
            "next_search_hint": (self.total == 0).then_some(self.hint),
        })
    }
}

struct Discovery {
    routes: [Route; 4],
    limit: usize,
    listings: Listings,
    bibliography: Route,
    index: usize,
}

impl Discovery {
    fn json(mut self) -> Json {
        let mut returned = BTreeSet::new();
        let mut render = |route: Route| route.json(self.limit, &mut returned, &mut self.listings);
        let routes = self.routes.map(&mut render);
        let bibliography = render(self.bibliography);
        let missing: Vec<_> = self
            .listings
            .iter()
            .filter(|(_, entry)| entry.keyword_candidates + entry.bibliographic_only == 0)
            .map(|(id, _)| id)
            .collect();
        json!({
            "version": 1, "limit_per_route": self.limit, "routes": routes,
            "bibliographic_leads": bibliography, "tocris_references": self.listings,
            "tocris_missing": missing,
        })
    }

    fn push<'a>(
        &mut self,
        reasons: Reasons<'_>,
        screening: Option<&str>,
        citation: impl FnOnce() -> Citation<'a>,
        row: impl FnOnce() -> Json,
    ) {
        let compound = reasons.contains_key(&Role::Compound);
        let target = reasons.contains_key(&Role::Target);
        let differentiation = reasons.contains_key(&Role::Differentiation);
        let muscle = reasons.contains_key(&Role::Muscle);
        let selected = [
            compound && differentiation && muscle,
            compound && !(differentiation && muscle),
            target && differentiation,
            target && reasons.contains_key(&Role::Gene),
        ];
        let keyword_match = selected.contains(&true);

        // Count all matches, even after a route fills. Keep only bounded prefixes
        // of each stable priority group, and skip rendering rows beyond the cap.
        let mut matches = BTreeMap::new();
        let citation = LazyLock::new(citation);
        if !self.listings.is_empty() {
            let pmid_id = match &citation.pmid {
                Some(Json::Number(n)) => pmid(&n.to_string()),
                Some(Json::String(s)) => pmid(s),
                _ => None,
            };
            let doi_id = citation.doi.and_then(doi);
            for id in [pmid_id, doi_id].into_iter().flatten() {
                if let Some(entry) = self.listings.get_mut(&id) {
                    if keyword_match {
                        entry.keyword_candidates += 1;
                    } else {
                        entry.bibliographic_only += 1;
                    }
                    match screening {
                        Some("excluded") => entry.excluded += 1,
                        Some("conflicting") => entry.conflicting += 1,
                        Some("unknown") => entry.unknown += 1,
                        _ => {}
                    }
                    entry.capped += 1;
                    matches.insert(id, entry.sections.clone());
                }
            }
        }
        if !keyword_match && matches.is_empty() {
            return;
        }
        let rank = if self.listings.is_empty() {
            1 // Preserve the original order without product references.
        } else if matches!(screening, Some("excluded" | "conflicting" | "unknown")) {
            2
        } else if matches.is_empty() {
            1
        } else {
            0
        };
        self.index += 1;
        let result = LazyLock::new(|| {
            let mut result = row();
            result["citation"] = json!(&*citation);
            result["tocris_matches"] = json!(matches);
            result["matched"] = json!(reasons);
            result["candidate_only"] = json!(true);
            result
        });
        for (route, include) in self
            .routes
            .iter_mut()
            .zip(selected)
            .chain([(&mut self.bibliography, !keyword_match)])
        {
            if include {
                route.total += 1;
                if route.ranked[..=rank].iter().map(Vec::len).sum::<usize>() < self.limit {
                    route.ranked[rank].push((self.index, result.clone()));
                }
            }
        }
    }
}

#[derive(Serialize)]
struct Citation<'a> {
    title: Option<&'a str>,
    pmid: Option<Json>,
    doi: Option<&'a str>,
}

fn citation<'a>(
    fields: &'a Mapping,
    id: Option<&'a str>,
    fallback: Option<&'a Mapping>,
) -> Citation<'a> {
    // A linked source can supply a missing bibliography, but must not add a
    // second paper's identifiers to an entry with its own bibliography.
    let fallback = fallback.filter(|_| {
        id.is_some()
            || !["pmid", "pubmed", "doi"]
                .iter()
                .any(|key| fields.get(*key).is_some_and(|v| !v.is_null()))
    });
    let field = |key| {
        fields
            .get(key)
            .filter(|v| !v.is_null())
            .or_else(|| fallback?.get(key))
    };
    let pmid = field("pmid")
        .or_else(|| field("pubmed"))
        .and_then(scalar)
        .or_else(|| {
            let (prefix, digits) = id?.split_once(':')?;
            (prefix.eq_ignore_ascii_case("pmid") && digits.bytes().all(|c| c.is_ascii_digit()))
                .then(|| json!(digits))
        });
    let doi = string(field("doi")).or_else(|| {
        let id = id?;
        doi(id)?;
        Some(
            id.split_once(':')
                .filter(|(prefix, _)| prefix.eq_ignore_ascii_case("doi"))
                .map(|(_, key)| key)
                .or_else(|| id.strip_prefix("https://doi.org/"))
                .unwrap_or(id),
        )
    });
    Citation {
        title: string(field("title")),
        pmid,
        doi,
    }
}

fn scalar(value: &Value) -> Option<Json> {
    match value {
        Value::String(text) => Some(json!(text)),
        Value::Number(number) => Some(json!(number)),
        _ => None,
    }
}

// Return figure and section pointers without local file references.
fn locator(value: &Value) -> Option<Json> {
    match value {
        Value::String(text) if text.contains(['/', '\\']) => None,
        Value::Sequence(values) => {
            Some(json!(values.iter().filter_map(locator).collect::<Vec<_>>()))
        }
        Value::Mapping(fields) => {
            let mut out = serde_json::Map::new();
            for key in [
                "fig",
                "figure",
                "panel",
                "table",
                "supplement",
                "supplementary",
                "page",
                "section",
                "paragraph",
                "methods",
            ] {
                if let Some(value) = fields.get(key).and_then(locator) {
                    out.insert(key.into(), value);
                }
            }
            (!out.is_empty()).then_some(Json::Object(out))
        }
        _ => scalar(value),
    }
}

fn locations(fields: &Mapping, inline: Option<&Mapping>) -> Json {
    let mut out = serde_json::Map::new();
    for key in [
        "loc",
        "location",
        "fig",
        "figure",
        "panel",
        "table",
        "supplement",
        "supplementary",
    ] {
        if let Some(value) = fields
            .get(key)
            .or_else(|| inline?.get(key))
            .and_then(locator)
        {
            out.insert(key.into(), value);
        }
    }
    Json::Object(out)
}

fn scan_location(value: &Json, key: &str, scan: &mut impl FnMut(&str)) {
    match value {
        Json::Object(fields) => {
            for (key, value) in fields {
                scan_location(value, key, scan);
            }
        }
        Json::Array(values) => {
            for value in values {
                scan_location(value, key, scan);
            }
        }
        Json::String(text) => scan(&format!("{key} {text}")),
        Json::Number(_) => scan(key),
        _ => {}
    }
}

// These are pointers to fields to read, never findings. Do not follow a
// citation, a search query, derived keywords or a product description.
fn leads(fields: &Mapping, inline: Option<&Mapping>, body: &str, locations: &Json) -> Json {
    let vendor = |row: &Mapping| {
        ["kind", "type", "provenance"]
            .iter()
            .filter_map(|key| string(row.get(*key)))
            .any(|tag| {
                matches!(
                    tag.to_ascii_lowercase().as_str(),
                    "vendor"
                        | "manufacturer"
                        | "catalogue"
                        | "catalog"
                        | "product"
                        | "product_description"
                )
            })
    };
    if vendor(fields) || inline.is_some_and(vendor) {
        return json!({});
    }
    static PATTERNS: LazyLock<RegexSet> = LazyLock::new(|| {
        RegexSet::new([
            r"(?i)\b(?:gene expression|expression profil(?:e|es|ing)|mrna|(?:sc|sn)?rna ?seq(?:uencing)?|transcriptom(?:e|es|ic|ics)|rt ?qpcr|qpcr|microarrays?)\b|遺伝子発現|発現量|トランスクリプトーム",
            r"(?i)\b(?:degs?|differential(?:ly expressed genes?| (?:gene )?expression))\b|発現変動遺伝子|差次的発現",
            r"(?i)\b(?:supplementary|supplemental|supplements?|suppl?|supporting information|(?:fig(?:ure)?\.?|table|data(?:set)?) ?s[0-9]+[a-z]?)\b|補足(?:資料|図|表|データ)|付表",
        ]).unwrap()
    });
    let mut pointers: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    let mut scan = |key, text: &str| {
        for index in PATTERNS.matches(&normalize(text)) {
            let label = ["expression", "deg", "supplement"][index];
            pointers.entry(label).or_default().insert(key);
        }
    };
    scan("body", body);
    for row in std::iter::once(fields).chain(inline) {
        for scope in [
            Some(row),
            row.get("about").and_then(Value::as_mapping),
            row.get("scope").and_then(Value::as_mapping),
        ]
        .into_iter()
        .flatten()
        {
            for key in [
                "title",
                "abstract",
                "text",
                "about",
                "assay",
                "endpoint",
                "methods",
                "observation",
                "observations",
                "outcome",
                "finding",
                "results",
                "summary",
                "legend",
            ] {
                for text in text_values(scope.get(key)) {
                    scan(key, text);
                }
            }
        }
    }
    scan_location(locations, "", &mut |text| scan("locations", text));
    json!(pointers)
}

fn screening(value: Option<&Value>) -> &'static str {
    match value.and_then(|v| v.as_str().or_else(|| v.get("decision")?.as_str())) {
        Some("include") => "included",
        Some("exclude") => "excluded",
        _ if value.is_some() => "unknown",
        _ => "unscreened",
    }
}

fn ledger_candidates(h: &Harness, matcher: &Matcher<'_>, discovery: &mut Discovery) {
    let requested: BTreeSet<_> = discovery.listings.keys().cloned().collect();
    let empty = Mapping::new();
    for (search_id, search) in &h.searches {
        let metadata = search.fields.get("hits").and_then(Value::as_mapping);
        let decisions = search.fields.get("decisions").and_then(Value::as_mapping);
        let mut seen = BTreeSet::new();
        let mut visit = |id: &str, inline: Option<&Mapping>| {
            let saved = metadata
                .and_then(|rows| rows.get(id))
                .and_then(Value::as_mapping);
            let primary = saved.or(inline).unwrap_or(&empty);
            let mut reasons = Reasons::new();
            matcher.fields(primary, &mut reasons);
            if let Some(inline) = inline.filter(|_| saved.is_some()) {
                matcher.fields(inline, &mut reasons);
            }
            if (requested.is_empty() && reasons.is_empty()) || !seen.insert(id.to_owned()) {
                return;
            }
            let mut choices = [
                decisions.and_then(|rows| rows.get(id)),
                inline.and_then(|row| row.get("decisions")),
                saved.and_then(|row| row.get("decisions")),
            ]
            .into_iter()
            .flatten();
            let state = match (choices.next(), choices.next()) {
                (Some(_), Some(_)) => "conflicting",
                (choice, _) => screening(choice),
            };
            discovery.push(
                reasons,
                Some(state),
                || citation(primary, Some(id), inline),
                || {
                    let locations = locations(primary, inline);
                    json!({
                        "kind": "ledger_hit", "id": id, "search_id": search_id,
                        "search_source_id": string(search.fields.get("src")),
                        "screening": state, "leads": leads(primary, inline, "", &locations),
                        "locations": locations,
                    })
                },
            );
        };
        let mut bare = BTreeSet::new();
        if let Some(raw) = ledger::ids(h, search) {
            // Use the canonical ledger line separators for inline hit metadata.
            for line in raw.split([
                '\r', '\n', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}',
                '\u{2029}',
            ]) {
                let line = line.trim_matches(space);
                if line.starts_with('{') {
                    if let Ok(inline) = serde_json::from_str::<Mapping>(line) {
                        match inline.get("id") {
                            Some(Value::String(id)) => visit(id, Some(&inline)),
                            Some(Value::Number(id)) => visit(&id.to_string(), Some(&inline)),
                            _ => {}
                        }
                    }
                } else if !requested.is_empty()
                    && line.len() <= 540
                    && listed_id(line)
                        .or_else(|| doi(line))
                        .is_some_and(|id| requested.contains(&id))
                {
                    bare.insert(line);
                }
            }
        }
        for id in metadata
            .into_iter()
            .flat_map(Mapping::keys)
            .filter_map(Value::as_str)
            .chain(bare)
        {
            visit(id, None);
        }
    }
}

pub(super) fn run(root: &Path, args: &[String]) -> Result<Json> {
    let opts = Options::parse(args)?;
    let limit = opts.limit.unwrap_or(20);
    let mut input = Input::new(root)?;
    let h = Harness::load_input(&mut input, &BTreeMap::new())?;
    let path = Path::new("pool/items.yaml");
    let item_table = match input.read_optional(path)? {
        Some(raw) => {
            input
                .parse_yaml(&raw)
                .context("invalid pool/items.yaml")?
                .value
        }
        None => Value::Null,
    };
    let (items, source_items) = item_names(&item_table, &opts)?;
    let mut compounds = BTreeMap::new();
    for name in std::iter::once(opts.drug)
        .chain(opts.aliases.iter().copied())
        .chain(items.values().flatten().copied())
    {
        compounds.entry(normalize(name)).or_insert(name);
        ensure!(
            compounds.len() <= 128,
            "too many compound aliases; narrow the input"
        );
    }
    let target = normalize(opts.target);
    let genes = opts.genes.iter().copied().filter(|gene| {
        // One mention of the target should not also count as a gene mention.
        !Regex::new(&expression(gene, false))
            .expect("escaped gene pattern")
            .is_match(&target)
    });
    let mut terms = Vec::new();
    for (role, names) in [
        (Role::Compound, compounds.into_values().collect::<Vec<_>>()),
        (Role::Target, vec![opts.target]),
        (Role::Gene, genes.collect()),
        (
            Role::Differentiation,
            DIFFERENTIATION.iter().chain(MYOGENIC).copied().collect(),
        ),
        (
            Role::Muscle,
            MUSCLE.iter().chain(MYOGENIC).copied().collect(),
        ),
    ] {
        terms.extend(names.into_iter().map(|name| (role, name)));
    }
    let patterns = RegexSet::new(
        terms
            .iter()
            .map(|(role, name)| expression(name, *role == Role::Compound)),
    )?;
    let matcher = Matcher { terms, patterns };
    let gene_hint = if opts.genes.is_empty() {
        "Supply one or more differentiation-related gene names with --gene."
    } else {
        "Check the target with each distinct gene symbol and its full name in local records."
    };
    let routes = [
        Route::new("same_compound_muscle_differentiation", "Same compound + muscle differentiation",
            "Check compound names with myogenesis, skeletal muscle differentiation or myoblast differentiation."),
        Route::new("same_compound_other_systems", "Same compound in other systems",
            "Look for compound names with a specific model, cell type or experimental system."),
        Route::new("same_target_differentiation", "Same molecular target + differentiation",
            "Check target synonyms with differentiation, lineage or maturation terms."),
        Route::new("target_differentiation_gene", "Target + differentiation-related gene", gene_hint),
    ];
    let mut discovery = Discovery {
        routes,
        limit,
        listings: opts.listings,
        index: 0,
        bibliography: Route::new(
            "bibliographic_only",
            "Listed references outside the keyword routes",
            "Check the supplied identifiers and the four keyword routes.",
        ),
    };
    let mut visit = |kind,
                     id: &str,
                     fields: &Mapping,
                     body: &str,
                     source_ids: BTreeSet<&str>,
                     record_ids: BTreeSet<&str>| {
        let mut reasons = Reasons::new();
        matcher.fields(fields, &mut reasons);
        matcher.scan(body, &mut reasons);
        if let Some(value) = fields.get("value") {
            // A description record can carry derived keys beside the vendor text.
            for text in [value.as_str(), value.get("text").and_then(Value::as_str)]
                .into_iter()
                .flatten()
            {
                matcher.scan(text, &mut reasons);
            }
        }
        let linked_items = item_refs(fields).filter(|id| items.contains_key(id));
        let source_item_ids = source_items
            .get(id)
            .into_iter()
            .flatten()
            .copied()
            .filter(|_| kind == "source");
        let item_ids: BTreeSet<_> = linked_items.chain(source_item_ids).collect();
        if !item_ids.is_empty() {
            reasons.entry(Role::Compound).or_default().insert(opts.drug);
        }
        discovery.push(
            reasons,
            None,
            || {
                let source = source_ids
                    .first()
                    .filter(|_| source_ids.len() == 1)
                    .and_then(|id| h.sources.get(*id))
                    .map(|card| &card.metadata.fields);
                citation(fields, None, source)
            },
            || {
                let locations = locations(fields, None);
                json!({
                    "kind": kind, "id": id, "source_ids": source_ids, "record_ids": record_ids,
                    "item_ids": item_ids,
                    "leads": leads(fields, None, body, &locations), "locations": locations,
                })
            },
        );
    };
    // Stable record IDs preserve different experiments from the same paper.
    for (id, record) in &h.records {
        visit(
            "record",
            id,
            &record.fields,
            "",
            text_values(record.fields.get("src")).collect(),
            BTreeSet::new(),
        );
    }
    for (id, card) in &h.sources {
        visit(
            "source",
            id,
            &card.metadata.fields,
            &card.body,
            BTreeSet::from([id.as_str()]),
            BTreeSet::new(),
        );
    }
    for (id, claim) in &h.claims {
        let record_ids: BTreeSet<_> = h.statuses[id]
            .groups
            .iter()
            .map(|(_, record)| record)
            .collect();
        let source_ids = record_ids
            .iter()
            .filter_map(|id| h.records.get(*id))
            .flat_map(|r| text_values(r.fields.get("src")))
            .collect();
        visit(
            "claim",
            id,
            &claim.metadata.fields,
            &claim.body,
            source_ids,
            record_ids,
        );
    }
    ledger_candidates(&h, &matcher, &mut discovery);
    Ok(discovery.json())
}
