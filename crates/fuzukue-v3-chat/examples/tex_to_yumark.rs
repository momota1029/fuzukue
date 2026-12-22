//! Standalone converter. JSON to stdout by default. With --out create a
//! fresh directory containing a verified draft, its inputs and optional PDF.
#[path = "tex_to_yumark/reference.rs"]
mod reference;
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{layout::Composer, math};
use fuzukue_v3_chat::{Project, TexExport};
use std::{fs, path::PathBuf};

/// IPA covers some accented Latin letters missing from the default
/// Japanese faces. Never degrade a name to ASCII or rewrite the BibTeX.
#[cfg(target_os = "linux")]
fn alternate_fonts() -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    let base =
        PathBuf::from(std::env::var_os("YUMARK_FONTS").context("Missing fonts")?).canonicalize()?;
    for entry in fs::read_dir(&base)? {
        let entry = entry?;
        if entry.path().extension() != Some(std::ffi::OsStr::new("otf")) {
            continue;
        }
        let font = match entry.file_name().to_str() {
            Some("HaranoAjiMincho-Regular.otf") => {
                PathBuf::from("/usr/share/fonts/opentype/ipafont-mincho/ipamp.ttf")
            }
            Some("HaranoAjiGothic-Medium.otf") => {
                PathBuf::from("/usr/share/fonts/opentype/ipafont-gothic/ipagp.ttf")
            }
            _ => entry.path(),
        };
        ensure!(font.is_file(), "Missing fallback font");
        std::os::unix::fs::symlink(font, dir.path().join(entry.file_name()))?;
    }
    Ok(dir)
}

fn export(source: &str, files: &fuzukue_v3::Files) -> Result<Vec<u8>> {
    let result = Composer::default()
        .for_batch()
        .export("main.yu", source, files, "pdf");
    #[cfg(target_os = "linux")]
    if result
        .as_ref()
        .is_err_and(|e| e.to_string().contains("MissingGlyph"))
    {
        if let Ok(dir) = alternate_fonts() {
            if let Ok(pdf) = Composer::with_fonts(dir.path().to_string_lossy().into_owned())
                .for_batch()
                .export("main.yu", source, files, "pdf")
            {
                eprintln!(
                    "既定フォントにない文字のため、このPDFでは IPA P明朝・IPA Pゴシックを使用"
                );
                return Ok(pdf);
            }
        }
    }
    result
}

fn main() -> Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--measure-tex-pdf")) {
        return fuzukue_v3_chat::serve_tex_pdf();
    }
    let mut args = std::env::args_os().skip(1);
    let path = std::path::absolute(
        args.next()
            .context("Expected an entry .tex or structure.yaml path")?,
    )?;
    let private = tempfile::tempdir()?;
    let mut root = None;
    let mut output = None;
    let mut images = false;
    let mut pdf = false;
    let mut reference = None;
    let mut auto = true;
    let mut allow_missing = false;
    while let Some(flag) = args.next() {
        if flag == "--root" && root.is_none() {
            root = Some(PathBuf::from(
                args.next().context("Expected a project root")?,
            ));
        } else if flag == "--out" && output.is_none() {
            output = Some(PathBuf::from(
                args.next().context("Expected output directory")?,
            ));
        } else if flag == "--pdf" && !pdf {
            pdf = true;
        } else if flag == "--images" && !images {
            images = true;
        } else if flag == "--allow-missing" && !allow_missing {
            allow_missing = true;
        } else if flag == "--no-reference" && auto && reference.is_none() {
            auto = false;
        } else if flag == "--reference" && auto && reference.is_none() {
            reference = Some(PathBuf::from(
                args.next().context("Expected a reference PDF path")?,
            ));
        } else {
            anyhow::bail!("usage: tex_to_yumark ENTRY.tex|structure.yaml [--root PROJECT] [--out NEW_DIRECTORY [--pdf] [--images] [--allow-missing] [--reference ORIGINAL.pdf | --no-reference]]")
        }
    }
    ensure!(
        output.is_some() || !(pdf || images || reference.is_some() || allow_missing),
        "Expected --out NEW_DIRECTORY"
    );
    let parent = path
        .parent()
        .context("Missing parent directory")?
        .canonicalize()?;
    let root = match root {
        Some(dir) => dir.canonicalize()?,
        None => parent.clone(),
    };
    let entry = parent
        .strip_prefix(&root)
        .context("The entry must be inside --root")?
        .join(path.file_name().context("Missing file name")?);
    let name = entry
        .to_str()
        .context("Expected a UTF-8 path")?
        .replace(std::path::MAIN_SEPARATOR, "/");
    let entry = name.as_str();
    let project = Project {
        root,
        label: "source".into(),
        private: private.path().to_owned(),
        library: None,
    };
    let cards = fuzukue_v3::leaf(entry) == "structure.yaml";
    if cards {
        ensure!(
            !images && !allow_missing && reference.is_none(),
            "カード原稿は --images / --allow-missing / --reference に未対応です"
        );
        auto = false;
    }
    let day = reference
        .as_deref()
        .map(reference::day)
        .transpose()?
        .flatten();
    let options = TexExport {
        images,
        day,
        allow_missing,
        ..TexExport::default()
    };
    let (folder, mut source, mut map) = match &output {
        Some(out) => project.document_export_config(
            entry,
            out.file_name()
                .and_then(|s| s.to_str())
                .context("Expected UTF-8 folder name")?
                .into(),
            options,
        )?,
        None if auto => project.document_draft(entry)?,
        None => project.document_draft_for(entry, String::new())?,
    };
    if auto && output.is_some() && reference.is_none() {
        (_, source, map) =
            project.automatic_reference(entry, (folder.clone(), source, map), options);
    }
    let (mut files, attachments) = project.verify_export(&folder, &source, &map, images)?;
    let mut report = map["reference_pdf"].get("layout").cloned();
    if let Some(path) = reference {
        ensure!(
            attachments.is_empty(),
            "外部画像のある文書は --reference に未対応です"
        );
        let mut stats = reference::fit(&path, &source, &files)?;
        let guide = stats["guides"].take();
        let coords = guide.as_str().context("Missing reference measurements")?;
        let (_, s, m) = project.document_export_config(
            entry,
            folder.clone(),
            TexExport {
                guide: Some(coords),
                ..options
            },
        )?;
        let (f, a) = project.verify_export(&folder, &s, &m, images)?;
        ensure!(
            a.is_empty() && map["origin"] == m["origin"] && files == f,
            "原稿または文献が更新されました。変換をやり直してください"
        );
        let check = reference::measure(&s, &f)?;
        ensure!(
            check["guided"] == true,
            "参照 PDF の座標が原稿と一致しません"
        );
        source = s;
        map = m;
        files = f;
        stats
            .as_object_mut()
            .context("Invalid report")?
            .remove("guides");
        report = Some(stats);
    }
    let Some(out) = output else {
        serde_json::to_writer(
            std::io::stdout(),
            &serde_json::json!({"source":source,"native":math::lower(&source).text,"folder":folder,"map":map,"files":files}),
        )?;
        return Ok(());
    };
    let native = math::lower(&source).text;
    let pdf = if !pdf {
        None
    } else if attachments.is_empty() {
        Some(export(&source, &files)?)
    } else {
        // The interactive canvas has no filesystem image resolver. Export
        // the verified native copy in a fresh directory containing only
        // the associated inputs, never in the source project.
        let scratch = private.path();
        fs::write(scratch.join("native.yu"), &native)?;
        if let Some(bib) = files.get("refs.bib") {
            fs::write(scratch.join("refs.bib"), bib)?
        }
        for (name, data) in &attachments {
            fs::write(scratch.join(name), data)?;
        }
        let status = std::process::Command::new("yulang")
            .current_dir(scratch)
            .args(["run", "native.yu", "-o", "native.pdf"])
            .status()
            .context("画像付きPDFには yulang が必要です")?;
        ensure!(status.success(), "画像付きPDFを生成できません");
        let bytes = fs::read(scratch.join("native.pdf"))?;
        ensure!(bytes.starts_with(b"%PDF-"), "Invalid native PDF");
        Some(bytes)
    };
    if let Some(missing) = map["project"]["missing_inputs"].as_array() {
        for name in missing {
            eprintln!("入力ファイル不足 {name}");
        }
        eprintln!("未解決箇所を含む下書き。元の命令は main.yu.map.json の project.pending に保存");
    }
    fs::create_dir(&out)?;
    let write = |name: &str, data: &[u8]| -> Result<()> {
        use std::io::Write;
        fs::File::create_new(out.join(name))?.write_all(data)?;
        Ok(())
    };
    write("main.yu", source.as_bytes())?;
    write("main.yu.map.json", &serde_json::to_vec_pretty(&map)?)?;
    write("native.yu", native.as_bytes())?;
    for (name, data) in attachments {
        write(&name, &data)?;
    }
    for (name, text) in files {
        write(&name, text.as_bytes())?;
    }
    if let Some(stats) = report {
        write("layout.json", &serde_json::to_vec_pretty(&stats)?)?;
    }
    if let Some(bytes) = pdf {
        write("main.pdf", &bytes)?;
    }
    Ok(())
}
