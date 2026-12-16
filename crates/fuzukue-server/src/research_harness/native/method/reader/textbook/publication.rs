//! Native excerpt editions, their reviewed source bundles, and a local catalog.
//! Recompute every selected edition from source before linking it. A saved plan
//! provides a query hint only and never supplies an output name or HTML.
use super::*;
use crate::research_harness::native::method::{hash, json_tokens, planning};
use paths::Edition;
use std::path::PathBuf;

fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(in crate::research_harness::native::method) fn command(
    root: &Root,
    args: &Args<'_>,
) -> Result<i32> {
    let route = args
        .get("--route")
        .filter(|s| ID.is_match(s))
        .context("invalid route")?;
    let count = ["--reader", "--bundle", "--catalog"]
        .iter()
        .filter(|k| args.get(k).is_some())
        .count()
        + usize::from(args.flags.contains("--plan"))
        + usize::from(args.flags.contains("--suggest"));
    ensure!(
        count == 1,
        "choose one of --suggest, --plan, --reader, --bundle or --catalog"
    );
    let check = args.flags.contains("--check");
    let full = args.flags.contains("--with-sources");
    let compare = args.get("--compare-output");
    if let Some(parent) = args.get("--catalog") {
        ensure!(
            !args.pos.is_empty() && valid_id(parent) && !full && args.values.len() == 2,
            "expected --catalog TEXTBOOK_PIN EDITION... [--check]"
        );
        return catalog(root, route, parent, &args.pos, &args.multi, check);
    }
    let planning = args.flags.contains("--plan");
    let suggest = args.flags.contains("--suggest");
    let bundle = args.get("--bundle").is_some();
    ensure!(
        args.pos.is_empty()
            && (!full || planning || bundle)
            && (!check || bundle || args.get("--reader").is_some())
            && (compare.is_none() || (check && full && bundle))
            && (args.multi.is_empty() || !(planning || suggest)),
        "invalid excerpt options"
    );
    let query = args.get("--target").context("missing --target")?;
    let mode = args.get("--mode").unwrap_or("standard");
    let limit = args
        .get("--max-cards")
        .map(str::parse::<usize>)
        .transpose()?;
    let mut plan = planning::selection(root, route, query, mode, limit, suggest)?;
    let files = if full {
        sources(root, &mut plan)?
    } else {
        Artifacts::new()
    };
    if planning || suggest {
        println!("{plan}");
        return Ok(0);
    }
    let id = args
        .get("--bundle")
        .or_else(|| args.get("--reader"))
        .context("missing plan ID")?;
    ensure!(
        plan["plan_id"] == id,
        "excerpt changed; inspect a new --plan"
    );
    ensure!(plan["over_limit"] == false, "excerpt exceeds --max-cards");
    let name = stem(route, id, bundle)?;
    let out = paths::out_path(&root.path, &name, None, Edition::Pinned)?;
    let data = edition(root, route, &plan, bundle, files, &args.multi)?;
    if check {
        paths::verify_pinned(&out, &data)?;
        if let Some(request) = compare {
            workbook::compare(root, &data, request)?;
        }
        println!(
            "{}",
            json!({"verified":true,"plan_id":id,"compared":compare.is_some()})
        );
    } else {
        paths::publish(&out, &data, Edition::Pinned)?;
        println!("-> {}", out.join("index.html").display());
    }
    Ok(0)
}

fn stem(route: &str, id: &str, bundle: bool) -> Result<String> {
    ensure!(valid_id(id), "invalid edition ID");
    let kind = if bundle { "workbook" } else { "excerpt" };
    Ok(format!("{route}-{kind}-{id}"))
}

// Only the explicit --with-sources operation can stage an entire source file.
// Bind every extra byte to the reviewed ID, even outside a selected range.
fn sources(root: &Root, plan: &mut Json) -> Result<Artifacts> {
    let data = workbook::build(root, plan, true)?;
    let files: BTreeMap<_, _> = data
        .iter()
        .map(|(path, bytes)| (path, hash(bytes)))
        .collect();
    plan["workbook"] = json!({"files":files});
    plan.as_object_mut()
        .context("expected selection")?
        .remove("plan_id");
    plan["plan_id"] = json!(hash(json_tokens(plan, true)));
    Ok(data)
}

fn edition(
    root: &Root,
    route: &str,
    plan: &Json,
    bundle: bool,
    mut code: Artifacts,
    figures: &[&str],
) -> Result<Artifacts> {
    let (mut study, _, _) = prepare(root, route, Some(plan))?;
    if bundle {
        if code.is_empty() {
            code = workbook::build(root, plan, false)?;
        }
        study.guide.push_str("<h2>計算の抜粋</h2><p><a href=\"code/README.md\">確認手順</a> · <a href=\"code/checks.json\">照合情報</a></p><ol>");
        for row in plan["calculations"]
            .as_array()
            .context("missing calculations")?
        {
            let id = row["card"].as_str().context("missing calculation")?;
            write!(
                study.guide,
                "<li><a href=\"code/ranges/{id}.txt\">{id} · {}–{} 行</a></li>",
                row["lines"][0], row["lines"][1]
            )?;
        }
        study.guide.push_str("</ol>");
    }
    let mut artifacts = render(root, route, &study, figures)?;
    artifacts.append(&mut code);
    artifacts.insert("selection.json".into(), serde_json::to_vec_pretty(plan)?);
    Ok(artifacts)
}

struct Reviewed {
    dir: String,
    plan: Json,
    files: Json,
    bundle: bool,
}

fn reviewed(root: &Root, route: &str, name: &str, figures: &[&str]) -> Result<Reviewed> {
    let (id, bundle) = name
        .strip_prefix("workbook:")
        .map_or((name, false), |id| (id, true));
    let stem = stem(route, id, bundle)?;
    let out = paths::out_path(&root.path, &stem, None, Edition::Pinned)?;
    let file = paths::local(&out, &out, "selection.json")?;
    let stored: Json = serde_json::from_slice(&workbook::bounded(&file, 16 * 1024 * 1024)?)?;
    let target = stored["target"]["focus"]
        .as_str()
        .context("missing focus")?;
    let mode = stored["mode"].as_str().context("missing mode")?;
    let mut plan = planning::selection(root, route, target, mode, None, false)?;
    let code = if bundle && stored.get("workbook").is_some() {
        sources(root, &mut plan)?
    } else {
        Artifacts::new()
    };
    ensure!(
        plan["plan_id"] == id && plan == stored,
        "changed selection {id}"
    );
    let data = edition(root, route, &plan, bundle, code, figures)?;
    paths::verify_pinned(&out, &data)?;
    let files = edition_plan(route, "excerpt", &data)?["files"].take();
    Ok(Reviewed {
        dir: format!("{stem}-pinned"),
        plan,
        files,
        bundle,
    })
}

fn parent_edition(
    root: &Root,
    route: &str,
    id: &str,
    figures: &[&str],
) -> Result<(PathBuf, Vec<String>)> {
    let (study, order, _) = prepare(root, route, None)?;
    let mut files = render(root, route, &study, figures)?;
    let plan = edition_plan(route, "textbook", &files)?;
    ensure!(
        plan["pin_id"] == id,
        "the textbook has changed; inspect --plan-pins"
    );
    let out = paths::out_path(
        &root.path,
        &format!("{route}-textbook-{id}"),
        None,
        Edition::Pinned,
    )?;
    files.insert("edition.json".into(), serde_json::to_vec_pretty(&plan)?);
    paths::verify_pinned(&out, &files)?;
    Ok((out, order.into_iter().map(str::to_owned).collect()))
}

fn catalog(
    root: &Root,
    route: &str,
    parent: &str,
    names: &[&str],
    figures: &[&str],
    check: bool,
) -> Result<i32> {
    ensure!(
        names.iter().collect::<HashSet<_>>().len() == names.len(),
        "duplicate catalog edition"
    );
    let (dir, order) = parent_edition(root, route, parent, figures)?;
    let base = dir
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid parent edition")?;
    let title = escape(root.routes[route]["title"].as_str().unwrap_or(route));
    let mut html = format!(
        r#"<!doctype html><html lang="ja"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'">
<title>{title} · 抜粋索引</title>
<style>body{{font:1rem/1.7 system-ui,sans-serif;color:#1c2c37;max-width:60rem;margin:auto;padding:2rem}}a{{color:#095c63;text-underline-offset:.18em}}h1,h2{{line-height:1.25}}td,th{{padding:.55rem;text-align:left;border-bottom:1px solid #ccdadc;vertical-align:top}}table{{border-collapse:collapse;width:100%}}small{{color:#54616d}}ul{{padding-left:1.25rem}}</style></head>
<body><main><h1>{title}</h1><p><a href="../{base}/index.html">講義読本の全体版</a> · <a href="catalog.json">版と照合情報</a></p>
<h2>抜粋版</h2><ol>"#
    );
    let mut rows = Vec::new();
    let mut links = BTreeMap::<String, Vec<usize>>::new();
    let mut directories = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let Reviewed {
            dir,
            plan,
            files,
            bundle,
        } = reviewed(root, route, name, figures)?;
        let target = &plan["target"];
        let label = escape(target["label"].as_str().context("missing label")?);
        let focus = escape(target["focus"].as_str().context("missing focus")?);
        let mode = match plan["mode"].as_str() {
            Some("summary") => "要約",
            Some("detailed") => "詳細",
            Some("implementation") => "実装",
            _ => "標準",
        };
        let cards = plan["cards"].as_array().context("missing cards")?;
        write!(html,"<li><a href=\"../{dir}/index.html\">{label}</a> · {mode}版（{} 枚） <small>{focus}</small>",cards.len())?;
        if bundle {
            write!(
                html,
                " · <a href=\"../{dir}/code/README.md\">計算の確認</a>"
            )?;
        }
        html.push_str("</li>");
        for card in cards {
            links
                .entry(card.as_str().context("invalid card")?.to_owned())
                .or_default()
                .push(i);
        }
        rows.push(
            json!({"name":name,"directory":dir,"mode":plan["mode"],"target":target,"cards":cards,
            "proofs":plan["proofs"],"calculations":plan["calculations"],"files":files}),
        );
        directories.push(dir);
    }
    html.push_str("</ol><h2>講義順の索引</h2><table><thead><tr><th>全体版</th><th>掲載した抜粋版</th></tr></thead><tbody>");
    let mut index = Vec::new();
    for id in order {
        let card = root.card(&id).context("missing parent card")?;
        let label = card.text("title", &id);
        let entries = links.remove(&id).unwrap_or_default();
        let mut keys = vec![id.clone(), label.clone()];
        write!(
            html,
            "<tr><th><a href=\"../{base}/code.html#c-{id}\">{}</a><br><small>{id}",
            escape(&label)
        )?;
        for key in card
            .refs("equations")
            .into_iter()
            .chain(card.refs("book_displays"))
            .collect::<BTreeSet<_>>()
        {
            write!(html, " · eq:{}", escape(key))?;
            keys.push(format!("eq:{key}"));
        }
        let code = card.get("code");
        if let Some(file) = code["file"].as_str() {
            let key = format!("{file}:{}-{}", yaml_text(&code["lines"][0]), yaml_text(&code["lines"][1]));
            write!(html, " · {}", escape(&key))?;
            keys.push(key);
        }
        html.push_str("</small></th><td>");
        for i in &entries {
            write!(
                html,
                "<a href=\"../{}/code.html#c-{id}\">第{}版</a> ",
                directories[*i],
                i + 1
            )?;
        }
        html.push_str("</td></tr>");
        index.push(json!({"card":id,"keys":keys,"editions":entries.iter().map(|i|names[*i]).collect::<Vec<_>>()}));
    }
    html.push_str("</tbody></table></main></body></html>");
    let mut data = json!({"schema":"method-catalog-v1","route":route,"textbook":parent,"editions":rows,"index":index});
    let id = hash(json_tokens(&data, true));
    data["catalog_id"] = json!(id);
    let out = paths::out_path(
        &root.path,
        &format!("{route}-catalog-{id}"),
        None,
        Edition::Pinned,
    )?;
    let files = Artifacts::from([
        ("catalog.json".into(), serde_json::to_vec_pretty(&data)?),
        ("index.html".into(), html.into_bytes()),
    ]);
    if check {
        paths::verify_pinned(&out, &files)?;
    } else {
        paths::publish(&out, &files, Edition::Pinned)?;
    }
    println!(
        "{}",
        json!({"catalog_id":id,"editions":rows.len(),"verified":check,"index":out.join("index.html")})
    );
    Ok(0)
}
