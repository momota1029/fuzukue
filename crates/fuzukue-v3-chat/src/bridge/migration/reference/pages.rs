//! A \pageref outside the selected chapter belongs to the whole book.
//! Recreate the parent from its inputs. Never trust an adjacent .yu, an
//! old .aux file, or the physical page index of a different edition.
mod cache;
use super::{pdf_figure_size, stamp, BTreeMap, Context, Host, Project, Result, TexExport, Value};
use std::sync::{Arc, Mutex, OnceLock};
type Index = BTreeMap<String, String>;
type Cell = Arc<OnceLock<Option<Index>>>;

fn folio(page: &str) -> bool {
    (1..=32).contains(&page.len()) && page.bytes().all(|c| c.is_ascii_alphanumeric())
}

fn cached(changes: Value, map: &Value) -> Result<Index> {
    // Share only final folios, never the draft or a source file. The
    // request includes the manuscript, bibliography, PDF adjustments
    // and measured figure sizes. A new edit invalidates the entry.
    static CACHE: Mutex<Vec<(String, Cell)>> = Mutex::new(Vec::new());
    let fonts = std::env::var("YUMARK_FONTS")?;
    let canvas = std::env::var("FUZUKUE_YUMARK_CANVAS")?;
    let labels = map["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["target"].as_str())
        .collect::<Vec<_>>();
    let revision = cache::engine(&canvas, &fonts);
    let key = stamp(serde_json::to_vec(&(
        &fonts, &canvas, &revision, &changes, &labels,
    ))?);
    let cell = {
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, cell)) = cache.iter().find(|(hash, _)| hash == &key) {
            cell.clone()
        } else {
            let cell = Cell::default();
            if cache.len() >= 4 {
                cache.remove(0);
            }
            cache.push((key.clone(), cell.clone()));
            cell
        }
    };
    let build = || {
        let mut host = Host::launch(
            "FUZUKUE_YUMARK_CANVAS",
            &["--reference-index", "main.yu", &fonts, ""],
        )
        .ok()?
        .for_batch();
        let reply = host
            .request(
                serde_json::json!({"op":"build","revision":1,"english":false,"changes":changes}),
            )
            .ok()?;
        if reply["version"] != 1 {
            return None;
        }
        let mut pages = Index::new();
        for (key, target) in reply["labels"].as_object()? {
            let Some(page) = target["page"].as_str() else {
                continue;
            };
            if folio(page) {
                pages.insert(key.clone(), page.to_owned());
            }
        }
        Some(pages)
    };
    let result = cell.get_or_init(|| {
        if revision.is_some() {
            cache::reuse(&key, &labels, build)
        } else {
            build()
        }
    });
    if result.is_none() {
        CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(_, c)| !Arc::ptr_eq(c, &cell));
    }
    result
        .clone()
        .context("親原稿のページ番号を取得できませんでした")
}

fn index(map: &Value, pages: &Index) -> Index {
    let mut names = BTreeMap::new();
    for item in map["items"].as_array().into_iter().flatten() {
        if let Some(key) = item["label"].as_str() {
            let page = item["target"].as_str().and_then(|name| pages.get(name));
            names.entry(key).and_modify(|v| *v = None).or_insert(page);
        }
    }
    let mut found: Index = names
        .into_iter()
        .filter_map(|(name, page)| Some((name.to_owned(), page?.clone())))
        .collect();
    for (key, primary) in map["project"]["label_aliases"]
        .as_object()
        .into_iter()
        .flatten()
    {
        if let Some(page) = primary.as_str().and_then(|p| found.get(p)).cloned() {
            found.entry(key.clone()).or_insert(page);
        }
    }
    found
}

impl Project {
    pub(in super::super) fn parent_pages(&self, entry: &str) -> Result<Index> {
        let options = TexExport {
            images: true,
            allow_missing: true,
            ..TexExport::default()
        };
        let draft = self.document_export_config(entry, String::new(), options)?;
        let (folder, source, map) = self.automatic_reference(entry, draft, options);
        let (mut files, assets) = self.verify_export(&folder, &source, &map, true)?;
        fuzukue_v3::yumark_images::measure_attachments(
            &source,
            &mut files,
            &assets,
            pdf_figure_size,
        );
        if let Some(guide) = map["layout_guide"].as_str() {
            files.insert(fuzukue_v3::layout::REFERENCE_INPUT.into(), guide.to_owned());
        }
        let pages = cached(super::changes(&source, &files), &map)?;
        Ok(index(&map, &pages))
    }
}

#[test]
fn match_exact_assigned_handles_and_ignore_ambiguous_destinations() {
    let map = serde_json::json!({"items":[
        {"label":"a-b","target":"thm_a_b"},{"label":"a:b","target":"thm_a_b_2"},
        {"label":"a.b","target":"thm_a_b_3"},{"label":"a.b","target":"thm_a_b_4"}],
        "project":{"label_aliases":{"alias":"a:b"}}});
    let pages = Index::from([
        ("thm_a_b".into(), "iv".into()),
        ("thm_a_b_2".into(), "7".into()),
        ("thm_a_b_3".into(), "1".into()),
    ]);
    assert_eq!(
        index(&map, &pages),
        Index::from([
            ("a-b".into(), "iv".into()),
            ("a:b".into(), "7".into()),
            ("alias".into(), "7".into())
        ])
    );
}
