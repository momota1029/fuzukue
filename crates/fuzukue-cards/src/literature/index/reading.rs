//! Offline presentation. Source documents are untrusted; text is always a
//! text node, and anchors and SVG coordinates are generated locally.
use super::*;
pub(in crate::literature) mod registry;
pub(in crate::literature) mod sketch;
use std::{collections::VecDeque, fmt::Write as _};

const STYLE: &str = r#"<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<style>
*{box-sizing:border-box}body{background:#f4f6f7;color:#16313a;font:16px/1.8 system-ui,sans-serif;margin:0 auto;padding:42px 5vw;max-width:1200px}
small,summary,a{color:#00695a}small{font-weight:650;letter-spacing:.08em}h1,h2{font-family:Georgia,serif;line-height:1.35;margin:10px 0 22px}
a{text-underline-offset:4px}summary{cursor:pointer}a:focus,summary:focus{outline:2px solid #008275}
figure,article{background:white;border:1px solid #d1dfe1;padding:20px;border-radius:12px;margin:0 0 22px;overflow:auto}
article{max-width:46em;padding:36px;margin:24px auto}p{white-space:pre-wrap;overflow-wrap:anywhere;line-height:2}details{border-bottom:1px solid #cad8da;padding:10px 0}
summary{font-weight:550}details[open],:target{background:#fffae9}nav a{display:block}svg{display:block;margin:auto}li{overflow-wrap:anywhere}
</style>"#;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn text<'a>(row: &'a Json, key: &str) -> &'a str {
    row[key].as_str().unwrap_or("")
}

fn page(title: &str, category: &str) -> String {
    let title = esc(title);
    format!("<!doctype html><html lang=\"ja\"><head>{STYLE}<title>{title}</title></head><body><small>FUZUKUE　 /　{category}</small><h1>{title}</h1>")
}

pub(in crate::literature) fn paper(h: &Harness, ids: &[String]) -> Result<String> {
    ensure!(
        (1..=100).contains(&ids.len()),
        "paper requires 1 to 100 claim IDs"
    );
    let mut seen = BTreeSet::new();
    let title = h
        .config
        .get("project")
        .and_then(|p| p.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or("文献ノート");
    let mut out = page(title, "文献ノート");
    let mut body = String::new();
    out.push_str("<nav id=\"contents\">");
    for (i, id) in ids.iter().enumerate() {
        ensure!(seen.insert(id), "duplicate claim");
        let c = h.claims.get(id).context("unknown claim")?;
        let title = esc(string(c.metadata.fields.get("title")).unwrap_or(id));
        let n = i + 1;
        let status = &h.statuses[id];
        write!(out, "<a href=\"#c{n}\">{n:02}　{title}</a>")?;
        let evidence = if !status.basis_complete {
            "参照先に不足"
        } else if status.groups.iter().next().is_none() {
            "根拠の記載なし"
        } else {
            "参照先あり"
        };
        let class = match status.classification {
            Classification::Conflict => "反対の根拠あり",
            Classification::Gap => "未解明",
            Classification::Common => "共通",
            Classification::Conditional => "条件付き",
            Classification::Single
                if !status
                    .groups
                    .supports
                    .iter()
                    .any(|r| h.records.contains_key(r)) =>
            {
                "支持資料なし"
            }
            Classification::Single => "単一の情報源",
        };
        let review = match status.review.as_str() {
            "unread" => "未レビュー",
            "stale" => "再確認が必要",
            result => result,
        };
        write!(body,"<article id=\"c{n}\"><small>{n:02}　{}　/　{evidence}</small><h2>{title}</h2><p>{}</p><details><summary>根拠とレビュー</summary>{class} · {}<ul>",
            esc(id),esc(c.body.trim()),esc(review))?;
        for (kind, id) in status.groups.iter() {
            let kind = match kind {
                "supports" => "支持",
                "against" => "反対",
                "null" => "差なし",
                _ => "背景",
            };
            write!(
                body,
                "<li>{kind}　{} {}</li>",
                esc(id),
                if h.records.contains_key(id) {
                    ""
                } else {
                    "（未解決）"
                }
            )?;
        }
        body.push_str("</ul></details><a href=\"#contents\">目次に戻る</a></article>");
        ensure!(body.len() <= 8 * 1024 * 1024, "paper too large");
    }
    Ok(format!("{out}</nav>{body}</body></html>"))
}

fn declared(e: &Json) -> bool {
    !text(e, "basis").trim().is_empty()
        || ["claims", "evidence"]
            .iter()
            .any(|k| e[*k].as_array().is_some_and(|v| !v.is_empty()))
}

fn pair(e: &Json) -> (&str, &str) {
    (text(e, "from"), text(e, "to"))
}

pub(in crate::literature) fn view(
    input: &mut Input<'_>,
    name: &str,
    options: &[String],
) -> Result<String> {
    let maps = navigation::maps(input)?;
    render_view(&maps, name, options, None)
}

fn render_view(
    maps: &[navigation::Document],
    name: &str,
    options: &[String],
    registry: Option<&registry::Registry>,
) -> Result<String> {
    let map = maps.iter().find(|m| m.id == name).context("unknown map")?;
    let nodes = map.data["nodes"].as_array().unwrap();
    let edges = map.data["edges"].as_array().unwrap();
    ensure!(nodes.len() <= 2000 && edges.len() <= 4000, "map too large");
    let mut labels = BTreeMap::new();
    for n in nodes {
        ensure!(
            labels.insert(text(n, "id"), text(n, "label")).is_none(),
            "duplicate map node"
        );
    }
    for e in edges {
        let (a, b) = pair(e);
        ensure!(!a.is_empty() && !b.is_empty(), "missing map endpoint");
    }
    match options {
        [opt, q] if opt == "--search" && !q.trim().is_empty() && q.len() <= 512 => {
            let query = q.to_lowercase();
            let mut hits = Vec::new();
            for (i, e) in edges.iter().enumerate() {
                let (a, b) = pair(e);
                let found = [
                    a,
                    b,
                    labels.get(a).copied().unwrap_or(""),
                    labels.get(b).copied().unwrap_or(""),
                    text(e, "label"),
                    text(e, "type"),
                    text(e, "id"),
                ]
                .into_iter()
                .chain(
                    ["claims", "evidence"]
                        .into_iter()
                        .flat_map(|k| e[k].as_array().unwrap().iter().filter_map(Json::as_str)),
                )
                .any(|s| s.to_lowercase().contains(&query));
                if found {
                    hits.push(json!({"edge":i+1,"from":a,"to":b,"label":e["label"],"declared":declared(e)}));
                }
            }
            return Ok(
                json!({"count":hits.len(),"matches":hits.iter().take(100).collect::<Vec<_>>()})
                    .to_string(),
            );
        }
        [opt] if opt == "--suggest" => {
            // Never infer facts from labels. Return pointers to declarations
            // on identical directed endpoints for human inspection.
            let mut refs = BTreeMap::new();
            for doc in maps {
                for (i, e) in doc.data["edges"].as_array().unwrap().iter().enumerate() {
                    if declared(e) {
                        let list = refs
                            .entry((pair(e), text(e, "type")))
                            .or_insert_with(Vec::new);
                        if list.len() < 8 {
                            list.push(json!({"map":doc.id,"edge":i+1}));
                        }
                    }
                }
            }
            let rows = edges
                .iter()
                .enumerate()
                .filter(|(_, e)| !declared(e))
                .filter_map(|(i, e)| {
                    refs.get(&(pair(e), text(e, "type")))
                        .map(|p| json!({"edge":i+1,"inspect":p}))
                })
                .take(100)
                .collect::<Vec<_>>();
            return Ok(json!({"candidates":rows,"applied":false}).to_string());
        }
        [opt] if opt == "--html" || opt == "--svg" => {}
        _ => bail!("expected --html, --svg, --search TEXT or --suggest"),
    }
    let html = options[0] == "--html";
    let mut ids = BTreeMap::new();
    for n in nodes {
        ids.insert(text(n, "id"), ids.len());
    }
    for e in edges {
        for id in [pair(e).0, pair(e).1] {
            let next = ids.len();
            ids.entry(id).or_insert(next);
        }
    }
    ensure!(
        !ids.is_empty() && ids.len() <= 500 && edges.len() <= 1000,
        "use --audit for an empty or oversized rendering"
    );
    let mut incoming = vec![0; ids.len()];
    let mut links = vec![vec![]; ids.len()];
    for edge in edges {
        let (a, b) = pair(edge);
        links[ids[a]].push(ids[b]);
        incoming[ids[b]] += 1;
    }
    // Breadth-first levels, then a new root for each remaining cycle.
    let mut queue = (0..ids.len())
        .filter(|&i| incoming[i] == 0)
        .map(|i| (i, 0usize))
        .collect::<VecDeque<_>>();
    let mut levels = vec![None; ids.len()];
    let mut heights = vec![0usize; ids.len()];
    let mut positions = vec![(0., 0.); ids.len()];
    for seed in 0..ids.len() {
        if queue.is_empty() && levels[seed].is_none() {
            queue.push_back((seed, 0));
        }
        while let Some((i, level)) = queue.pop_front() {
            if levels[i].is_some() {
                continue;
            }
            levels[i] = Some(level);
            heights[level] += 1;
            queue.extend(links[i].iter().map(|&next| (next, level + 1)));
        }
    }
    let max = *heights.iter().max().unwrap();
    let mut rows = vec![0; ids.len()];
    for (i, level) in levels.iter().enumerate() {
        let col = level.unwrap();
        positions[i] = (
            (114 + 298 * col) as f64,
            (66 + 122 * rows[col] + 61 * (max - heights[col])) as f64,
        );
        rows[col] += 1;
    }
    let width = 228 + 298 * levels.into_iter().flatten().max().unwrap();
    let height = 132 + 122 * (max - 1);
    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}" font-family="system-ui,sans-serif"><title>{}</title><defs><marker id="tip" markerWidth="7" markerHeight="7" refX="6" refY="3" orient="auto"><path d="M0 0 L6 3 0 6Z" fill="#507886"/></marker></defs>"##,
        esc(&map.title)
    );
    let mut table = String::new();
    for (i, edge) in edges.iter().enumerate() {
        let (a, b) = pair(edge);
        let (x, y) = positions[ids[a]];
        let (u, v) = positions[ids[b]];
        let n = i + 1;
        let label = esc(text(edge, "label"));
        let dash = if declared(edge) { "" } else { "6 4" };
        let path = if u > x {
            format!(
                "M{} {y} C{} {y} {} {v} {} {v}",
                x + 94.,
                x + 154.,
                u - 154.,
                u - 96.
            )
        } else if a == b {
            format!("M{} {} c0 -46 70 -46 70 -2", x - 35., y - 27.)
        } else {
            let bend = y.min(v) - 51.;
            format!(
                "M{x} {} Q{x} {bend} {} {bend} T{u} {}",
                y - 27.,
                (x + u) / 2.,
                v - 29.
            )
        };
        if html {
            write!(svg, "<a href=\"#e{n}\">")?;
        }
        let (tx, ty) = (
            (x + u) / 2.,
            if u > x { (y + v) / 2. } else { y.min(v) - 51. },
        );
        write!(
            svg,
            r##"<g><title>{label}</title><path d="{path}" stroke="#507886" stroke-width="1.7" stroke-dasharray="{dash}" marker-end="url(#tip)" fill="none"/><circle cx="{tx}" cy="{ty}" r="12" fill="#fff" stroke="#507886"/><text x="{tx}" y="{}" font-size="12" text-anchor="middle" fill="#154255">{n}</text></g>"##,
            ty + 4.
        )?;
        if html {
            svg.push_str("</a>");
            let claims = |k: &str| {
                edge[k]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Json::as_str)
                    .map(esc)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let state = if declared(edge) {
                "参照あり"
            } else {
                "根拠の記載なし"
            };
            write!(
                table,
                "<details id=\"e{n}\"><summary>{n:02}　{} → {}　{label}　·　{state}</summary><ul>",
                esc(a),
                esc(b)
            )?;
            for (kind, value) in [
                ("主張", claims("claims")),
                ("資料", claims("evidence")),
                ("根拠", esc(text(edge, "basis"))),
            ] {
                if !value.is_empty() {
                    write!(table, "<li>{kind}　{value}</li>")?;
                }
            }
            table.push_str("</ul></details>");
        }
    }
    let badges = registry
        .map(|table| table.markers(name))
        .unwrap_or_default();
    for (id, i) in ids {
        let (x, y) = positions[i];
        let label = labels.get(id).copied().unwrap_or(id);
        let short = if label.chars().count() > 11 {
            format!("{}…", label.chars().take(10).collect::<String>())
        } else {
            label.to_owned()
        };
        let fill = if labels.contains_key(id) {
            "#e4f4ee"
        } else {
            "#fff2d9"
        };
        write!(
            svg,
            r##"<g transform="translate({x},{y})"><title>{}</title><rect x="-94" y="-27" width="188" height="54" rx="11" fill="{fill}" stroke="#56887b"/><text text-anchor="middle" font-size="15" y="5" fill="#173831">{}</text></g>"##,
            esc(label),
            esc(&short)
        )?;
        if let Some(list) = badges.get(id) {
            write!(
                svg,
                r##"<a class="primary" href="#item{}"><title>分類を表示</title><circle cx="{}" cy="{}" r="14" fill="#00695a"/><text x="{}" y="{}" font-size="12" fill="white" text-anchor="middle">{}</text></a>"##,
                list[0],
                x + 83.,
                y - 24.,
                x + 83.,
                y - 20.,
                list.len()
            )?;
        }
    }
    svg.push_str("</svg>");
    if let Some(reg) = registry {
        return Ok(format!(
            r#"{}<style>#marks:not(:checked)~figure .primary{{display:none}}summary{{overflow-wrap:anywhere}}</style><input type="checkbox" id="marks" checked> <label for="marks">主分類の件数を表示</label><figure>{svg}</figure>{}<h2>参照関係</h2>{table}</body></html>"#,
            page(&map.title, "文献マップ"),
            reg.list(Some(name))?
        ));
    }
    if html {
        Ok(format!(
            "{}<figure>{svg}</figure><h2>参照関係</h2>{table}</body></html>",
            page(&map.title, "文献マップ")
        ))
    } else {
        Ok(svg)
    }
}
