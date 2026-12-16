//! Local, one-row-per-item classification. These are author declarations,
//! separate from the evidence and the review status of a claim.
use super::*;

#[derive(Deserialize, Serialize)]
struct Row {
    item: String,
    product: String,
    category: String,
    locator: String,
    url: String,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    detail: Option<[String; 2]>,
}
#[derive(Deserialize)]
pub(super) struct Registry {
    label: String,
    overview: String,
    diagrams: Vec<String>,
    items: Vec<Row>,
}

fn valid_link(link: &str) -> bool {
    let Some(rest) = link.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    host.len() <= 253
        && host.split('.').all(|s| {
            !s.is_empty()
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
        && !link.contains(['\\', '<', '>', '"', '\''])
        && !link.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn load(
    input: &mut Input<'_>,
    config: &toml::Value,
    maps: &[navigation::Document],
) -> Result<Registry> {
    let path = config
        .get("primary_classification")
        .and_then(|v| v.get("file"))
        .and_then(|v| v.as_str())
        .filter(|p| relative(p))
        .context("expected [primary_classification].file inside the corpus")?;
    let raw = read_value(input, path)?.context("missing classification file")?;
    let table: Registry = serde_yaml::from_value(raw)?;
    let mut items = BTreeSet::new();
    for (id, _) in keyed(Some(
        read_value(input, "pool/items.yaml")?.context("missing pool/items.yaml")?,
    ))? {
        ensure!(items.insert(id), "duplicate item ID");
    }
    let names = table.diagrams.iter().collect::<BTreeSet<_>>();
    ensure!(
        !table.label.trim().is_empty()
            && names.len() == table.diagrams.len()
            && names.contains(&table.overview),
        "expected unique diagrams including the overview"
    );
    let mut nodes = BTreeMap::new();
    let mut parents = BTreeMap::new();
    let mut known = BTreeSet::new();
    for m in maps.iter().filter(|m| names.contains(&m.id)) {
        known.insert(&m.id);
        for region in m.data["regions"].as_array().unwrap() {
            let id = text(region, "id");
            if !id.is_empty() {
                ensure!(
                    parents
                        .insert((m.id.as_str(), id), text(region, "kind_of"))
                        .is_none(),
                    "ambiguous region"
                );
            }
        }
        for node in m.data["nodes"].as_array().unwrap() {
            let id = text(node, "id");
            ensure!(
                nodes
                    .insert((m.id.as_str(), id), text(node, "region"))
                    .is_none(),
                "ambiguous node"
            );
        }
    }
    ensure!(known == names, "missing classification diagram");
    for row in &table.items {
        ensure!(items.remove(&row.item), "unknown or repeated item");
        ensure!(
            [&row.product, &row.category, &row.locator]
                .iter()
                .all(|s| !s.trim().is_empty())
                && valid_link(&row.url),
            "supply title, category, locator and HTTPS reference"
        );
        if let Some(parent) = &row.overview {
            ensure!(
                nodes.contains_key(&(table.overview.as_str(), parent.as_str())),
                "unknown overview node"
            );
        }
        if let Some([did, nid]) = &row.detail {
            let region = *nodes
                .get(&(did.as_str(), nid.as_str()))
                .context("unknown detail node")?;
            let parent = row.overview.as_deref().context("missing parent node")?;
            ensure!(
                *did != table.overview
                    && parents.get(&(did.as_str(), region)).copied() == Some(parent),
                "detail region does not match overview"
            );
        }
    }
    ensure!(
        items.is_empty(),
        "missing classification for {} items",
        items.len()
    );
    Ok(table)
}

impl Registry {
    fn at<'a>(&self, row: &'a Row, map: &str) -> Option<&'a str> {
        if self.overview == map {
            return row.overview.as_deref();
        }
        row.detail
            .as_ref()
            .filter(|[id, _]| id == map)
            .map(|[_, node]| node.as_str())
    }

    pub(super) fn markers(&self, map: &str) -> BTreeMap<&str, Vec<usize>> {
        let mut refs = BTreeMap::new();
        for (i, row) in self.items.iter().enumerate() {
            if let Some(id) = self.at(row, map) {
                refs.entry(id).or_insert_with(Vec::new).push(i)
            }
        }
        refs
    }

    pub(super) fn list(&self, map: Option<&str>) -> Result<String> {
        let mut html = String::from("<section><h2>項目別の出典</h2>");
        for (i, row) in self.items.iter().enumerate() {
            let node = map.and_then(|m| self.at(row, m)).or_else(|| {
                if map.is_none() {
                    row.overview.as_deref()
                } else {
                    None
                }
            });
            write!(
                html,
                r#"<details id="item{i}"><summary>{}　{}　·　{}　/　{}</summary><p>{}　<a rel="noreferrer noopener" href="{}">出典を開く ↗</a></p></details>"#,
                esc(&row.item),
                esc(&row.product),
                esc(&row.category),
                esc(node.unwrap_or("図中の位置なし")),
                esc(&row.locator),
                esc(&row.url)
            )?;
            ensure!(
                html.len() <= 8 * 1024 * 1024,
                "classification output too large"
            );
        }
        html.push_str("</section>");
        Ok(html)
    }
}

pub(in crate::literature) fn run(
    input: &mut Input<'_>,
    config: &toml::Value,
    args: &[String],
) -> Result<String> {
    let maps = navigation::maps(input)?;
    let table = load(input, config, &maps)?;
    let (map, html) = match args {
        [] => (None, false),
        [flag] if flag == "--summary" => {
            return Ok(
                json!({"items":table.items.len(),"diagrams":table.diagrams.len(),
                "unplaced":table.items.iter().filter(|item|item.overview.is_none()).count()})
                .to_string(),
            )
        }
        [flag] if flag == "--html" => (None, true),
        [flag, id] if flag == "--map" => (Some(id.as_str()), false),
        [flag, id, opt] if flag == "--map" && opt == "--html" => (Some(id.as_str()), true),
        _ => bail!("expected classification [--map ID] [--html]"),
    };
    if let Some(id) = map {
        ensure!(
            table.diagrams.iter().any(|x| x == id),
            "not a classified map"
        );
        if html {
            return super::render_view(&maps, id, &["--html".into()], Some(&table));
        }
    }
    if html {
        return Ok(format!("{}<p>登録した {} 件を1項目1分類で表示。リンクを選ぶと外部の出典に移動する。</p>{}</body></html>",page(&table.label,"分類一覧"),table.items.len(),table.list(None)?));
    }
    let marks: Vec<_> = map
        .into_iter()
        .flat_map(|d| {
            table.items.iter().filter_map(|row| {
                Some(json!({"item":row.item,"at":table.at(row,d)?,"primary":true}))
            })
        })
        .collect();
    Ok(json!({"label":table.label,"overview":table.overview,"diagrams":table.diagrams,"count":table.items.len(),"items":table.items,"marks":marks}).to_string())
}

pub(in crate::literature) fn validate(input: &mut Input<'_>, config: &toml::Value) -> Result<()> {
    let maps = navigation::maps(input)?;
    load(input, config, &maps)?;
    Ok(())
}
