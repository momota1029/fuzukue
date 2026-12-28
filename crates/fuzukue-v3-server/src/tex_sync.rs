//! Local commands for editors. Keep this entry point separate from the
//! network protocol and use only explicit filesystem arguments.
use anyhow::{bail, ensure, Context, Result};
use fuzukue_v3_chat::tex_sync;
use serde_json::{json, Value};
use std::{
    env,
    io::{self, Read},
    path::{Path, PathBuf},
};

fn configure() -> Result<()> {
    if env::var_os("YUMARK_FONTS").is_none() {
        let executable = env::current_exe()?;
        let bin = executable
            .parent()
            .context("実行ファイルの場所が不明です")?;
        // Linux package, macOS application bundle and Windows data tree.
        for path in ["../fonts", "../Resources/fonts", "../../fonts"] {
            let dir = bin.join(path);
            if dir.join("latinmodern-math.otf").is_file() {
                env::set_var("YUMARK_FONTS", dir.canonicalize()?);
                break;
            }
        }
    }
    if env::var_os("FUZUKUE_YUMARK_CANVAS").is_none() {
        let mut exe = env::current_exe()?;
        exe.set_file_name(format!("yumark_canvas{}", env::consts::EXE_SUFFIX));
        if !exe.is_file() {
            let name = exe.file_name().unwrap().to_owned();
            exe.set_file_name("examples");
            exe.push(name);
        }
        ensure!(
            exe.is_file(),
            "yumark_canvas が見つかりません。Fuzukue v3 の配布フォルダから起動してください"
        );
        env::set_var("FUZUKUE_YUMARK_CANVAS", exe);
    }
    Ok(())
}

fn request(path: &Path, root: Option<&Path>, action: &str) -> Result<Value> {
    let root = root.map(Path::canonicalize).transpose()?;
    // An editor can run from outside the project. Accept the same
    // root-relative spelling as --json while retaining shell paths.
    let path = match root.as_ref().filter(|_| path.is_relative()) {
        Some(dir) if dir.join(path).try_exists()? => {
            let target = dir.join(path).canonicalize()?;
            if path.try_exists()? {
                let local = path.canonicalize()?;
                ensure!(
                    local == target || !local.starts_with(dir),
                    "同じ名前の原稿が 2 件あります。絶対パスで指定してください"
                );
            }
            target
        }
        _ => path.canonicalize()?,
    };
    let root = root
        .as_deref()
        .or_else(|| path.parent())
        .context("作業フォルダがありません")?;
    let name = path
        .strip_prefix(root)
        .context("ファイルが作業フォルダの外にあります")?
        .to_str()
        .context("UTF-8 のファイル名が必要です")?
        .replace('\\', "/");
    Ok(json!({"root":root,"path":name,"action":action}))
}

/// Typeset directly from TeX. Do not touch the manuscript, an existing
/// migration or an author's own LaTeX PDF.
pub(super) fn preview() -> Result<()> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use std::io::{IsTerminal, Write};
    const HELP: &str = "fuzukue-v3-server --tex-preview [--root DIR] [--output NEW.pdf] FILE.tex";
    let mut args = env::args_os().skip(2);
    let (mut root, mut file, mut output) = (None, None, None);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--root") if root.is_none() => {
                root = Some(PathBuf::from(args.next().context(HELP)?))
            }
            Some("--output") if output.is_none() => {
                output = Some(PathBuf::from(args.next().context(HELP)?))
            }
            Some("--help" | "-h") => {
                println!("{HELP}\nWithout --output the PDF is written to redirected stdout.");
                return Ok(());
            }
            Some(name) if !name.starts_with('-') && file.is_none() => {
                file = Some(PathBuf::from(arg))
            }
            _ => bail!(HELP),
        }
    }
    let mut req = request(&file.context(HELP)?, root.as_deref(), "preview")?;
    if let Some(dest) = &output {
        ensure!(
            dest.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
                && !dest.try_exists()?,
            "新しい PDF の保存先を指定してください: {}",
            dest.display()
        );
    } else {
        ensure!(!io::stdout().is_terminal(), "{HELP}");
    }
    configure()?;
    req["format"] = json!("pdf");
    let reply = tex_sync(req)?;
    let bytes = STANDARD.decode(reply["pdf"].as_str().context("PDF を取得できません")?)?;
    let commands = reply["literal_commands"].as_u64().unwrap_or(0);
    if reply["pending"] != 0 || reply["raw"] != 0 || commands != 0 {
        eprintln!(
            "変換保留 {} 件、未変換の数式 {} 件、本文に残った TeX 命令 {commands} 件",
            reply["pending"], reply["raw"]
        );
    }
    if let Some(dest) = output {
        let mut f = std::fs::File::create_new(&dest)?;
        if let Err(err) = f.write_all(&bytes).and_then(|_| f.sync_all()) {
            drop(f);
            let _ = std::fs::remove_file(dest);
            return Err(err.into());
        }
    } else {
        io::stdout().lock().write_all(&bytes)?;
    }
    Ok(())
}

pub(super) fn run() -> Result<()> {
    let mut args = env::args_os().skip(2);
    let mut root = None;
    let mut file = None;
    let mut check = false;
    let mut positions = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--json") => {
                let mut data = Vec::new();
                io::stdin()
                    .lock()
                    .take((24 << 20) + 1)
                    .read_to_end(&mut data)?;
                ensure!(data.len() <= 24 << 20, "同期リクエストが大きすぎます");
                let reply = serde_json::from_slice::<Value>(&data)
                    .map_err(anyhow::Error::from)
                    .and_then(|request| {
                        ensure!(
                            request["action"] == "preview" || data.len() <= 1 << 20,
                            "同期リクエストが大きすぎます"
                        );
                        if !matches!(request["action"].as_str(), Some("status" | "positions")) {
                            configure()?;
                        }
                        tex_sync(request)
                    })
                    .unwrap_or_else(|err| json!({"status":"error","error":format!("{err:#}")}));
                serde_json::to_writer(io::stdout().lock(), &reply)?;
                return Ok(());
            }
            Some("--check") => check = true,
            Some("--positions") => positions = true,
            Some("--root") => root = Some(PathBuf::from(args.next().context("--root DIR")?)),
            Some("--help" | "-h") => {
                println!("fuzukue-v3-server --tex-sync [--root DIR] [--check | --positions] FILE\nfuzukue-v3-server --tex-sync --json");
                return Ok(());
            }
            Some(name) if !name.starts_with('-') && file.is_none() => {
                file = Some(PathBuf::from(arg))
            }
            _ => bail!(
                "usage: fuzukue-v3-server --tex-sync [--root DIR] [--check | --positions] FILE"
            ),
        }
    }
    ensure!(
        !positions || !check,
        "--check と --positions は同時に指定できません"
    );
    if !positions {
        configure()?;
    }
    let reply = tex_sync(request(
        &file.context("同期する TeX または Yumark ファイルが必要です")?,
        root.as_deref(),
        if positions {
            "positions"
        } else if check {
            "plan"
        } else {
            "sync"
        },
    )?)?;
    if positions {
        serde_json::to_writer(io::stdout().lock(), &reply)?;
        return Ok(());
    }
    if reply["status"] == "conflict" {
        for item in reply["conflicts"].as_array().unwrap() {
            println!("TeX    {}\nYumark {}", item["tex"], item["yumark"]);
        }
        bail!("同じ箇所が両方で変更されています。どちらの原稿も変更していません")
    }
    if reply["status"] == "clean" {
        println!("同期済み");
    } else {
        println!(
            "{}",
            if check {
                "変更予定"
            } else {
                "同期完了"
            }
        );
        for item in reply["files"].as_array().unwrap() {
            println!("  {}", item["path"].as_str().unwrap());
        }
        if let Some(backup) = reply["backup"].as_str() {
            println!("退避先  {backup}");
        }
    }
    Ok(())
}
