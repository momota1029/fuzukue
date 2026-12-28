//! Direct commands for named TeX entries, cards and literature. Use the same
//! project host, revision, conversion, progress and queue as a model call.
//! Only the current user message can invoke it, never history or a file.
use super::{collect, progress, Bridge};
mod cards;
mod literature;
use crate::{Config, Event, Output};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::Path;
use tokio::sync::mpsc;

fn reference_warning(draft: &Value) -> String {
    match draft["unresolved_references"].as_u64() {
        Some(n) if n > 0 => {
            format!("\n参照先が未確定のキーが {n} 件あり、原稿では「??」と表示されます。")
        }
        _ => String::new(),
    }
}

fn response(reply: String) -> Output {
    Output {
        reply,
        edits: Default::default(),
        saves: vec![],
        suggestions: vec![],
        note: String::new(),
    }
}

fn usage(bridge: &Bridge) -> String {
    let names = bridge.project_names();
    if names.is_empty() {
        return "［対話］の［プロジェクト］で原稿のフォルダを選んでから、/tex papers/talk.tex のように入力してください。".into();
    }
    let shown = names
        .iter()
        .take(12)
        .copied()
        .collect::<Vec<_>>()
        .join("、");
    let rest = if names.len() > 12 {
        format!(" ほか{}件", names.len() - 12)
    } else {
        String::new()
    };
    let save = if bridge.automatic() {
        "元の TeX の隣に .yu と対応表を新規保存します。保存せずに見る場合は /tex --review を使えます。"
    } else {
        "元の TeX の隣に置く .yu と対応表の変更案を作ります。保存には確認が必要です。"
    };
    format!("対象のプロジェクトは {shown}{rest} です。\n/tex {} :: papers/talk.tex のように、名前と相対パスを指定してください。{save}以前の移行結果を退避して置き換えるには /tex --overwrite を使います。複数の原稿には［TeX 一括移行］を使えます。",names[0])
}

fn workspace<'a>(bridge: &'a Bridge, arg: &'a str) -> Option<(&'a str, &'a str)> {
    let names = bridge.project_names();
    let (name, path) = if let Some((label, path)) = arg.split_once(" :: ") {
        (label.trim(), path.trim())
    } else {
        let name = if let Some(project) = &bridge.project {
            project.label.as_str()
        } else if let [one] = names.as_slice() {
            *one
        } else {
            return None;
        };
        (name, arg)
    };
    names.contains(&name).then_some((name, path))
}

fn target<'a>(bridge: &'a Bridge, arg: &'a str) -> Option<(&'a str, &'a str)> {
    let (name, path) = workspace(bridge, arg)?;
    if !path.to_ascii_lowercase().ends_with(".tex")
        || path.len() > 4096
        || !path.split('/').all(super::project_component)
    {
        return None;
    }
    Some((name, path))
}

fn flags(mut arg: &str) -> (&str, bool, bool) {
    let (mut review, mut overwrite) = (false, false);
    while let Some((flag, rest)) = arg.split_once(char::is_whitespace) {
        match flag {
            "--review" => review = true,
            "--overwrite" => overwrite = true,
            "--" => {
                arg = rest.trim_start();
                break;
            }
            _ => break,
        }
        arg = rest.trim_start();
    }
    (arg, review, overwrite)
}

fn propose(
    bridge: &Bridge,
    name: &str,
    path: &str,
    review: bool,
    overwrite: bool,
    queue: &Path,
) -> Result<Value> {
    let read = bridge.call(
        &json!({"name":"project_read","arguments":{"workspace":name,"path":path}}),
        Some(queue),
    )?;
    let revision = read["revision"].as_str().context("Missing revision")?;
    bridge.call(&json!({"name":"project_tex_document","arguments":{"workspace":name,"path":path,"revision":revision,"review":review,"overwrite":overwrite}}),Some(queue))
}

// A blocking host can outlive a cancelled request. Keep the temporary
// directory and permit until it exits. Only import a queue on success.
async fn request<T: Send + 'static>(
    config: &Config,
    tx: &mpsc::Sender<Event>,
    task: impl FnOnce(&Bridge, &Path) -> Result<T> + Send + 'static,
) -> Result<T> {
    let folder = tempfile::Builder::new().prefix("fz3-project-").tempdir()?;
    let queue = folder.path().join("suggestions.json");
    let bridge = config.bridge.clone();
    let work = queue.clone();
    let permit = config.slots.clone().acquire_owned().await?;
    let (_folder, report) = progress::observe(&queue, tx, async move {
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let result = task(&bridge, &work);
            (folder, result)
        })
        .await
        .context("Project request interrupted")
    })
    .await?;
    let value = report?;
    let proposals = collect(&queue)?;
    let saves = collect(&queue.with_file_name("saves.json"))?;
    anyhow::ensure!(saves.len() <= 1, "Unexpected save count");
    *config.saves.lock().unwrap() = saves;
    anyhow::ensure!(proposals.len() <= 1, "Unexpected proposal count");
    *config.actions.lock().unwrap() = proposals;
    Ok(value)
}

pub(crate) async fn direct(
    config: &Config,
    message: &str,
    tx: &mpsc::Sender<Event>,
) -> Result<Option<Output>> {
    if let Some(out) = cards::direct(config, message, tx).await? {
        return Ok(Some(out));
    }
    if let Some(out) = literature::direct(config, message, tx).await {
        return Ok(Some(out));
    }
    let Some(s) = message
        .trim()
        .strip_prefix("/tex")
        .filter(|s| s.is_empty() || s.starts_with(char::is_whitespace))
    else {
        return Ok(None);
    };
    let (arg, review, overwrite) = flags(s.trim());
    let Some((name, path)) = target(&config.bridge, arg) else {
        let prefix = if arg.is_empty() {
            ""
        } else {
            "プロジェクト名と .tex の相対パスを確認してください。\n"
        };
        return Ok(Some(response(format!("{prefix}{}", usage(&config.bridge)))));
    };
    let name = name.to_owned();
    let path = path.to_owned();
    let report = match request(config, tx, move |bridge, queue| {
        propose(bridge, &name, &path, review, overwrite, queue)
    })
    .await
    {
        Ok(report) => report,
        Err(e) => {
            // Host errors may name private files. Only expose actionable
            // categories. The same entry can be examined in the batch panel.
            let text = e.to_string();
            let reason=match text.as_str(){
                "Proposal limit reached"=>"対話で扱える変更案の上限を超えました。［TeX 一括移行］でこの原稿を選んでください。",
                "TeX changed, read again"=>"読み込み中に TeX が変わりました。もう一度同じ依頼を送ってください。",
                "Workspace path unavailable or unsupported"|"Workspace unavailable"=>"指定したプロジェクトで原稿を読めません。登録先と相対パス、接続を確認してください。",
                _=>"変換案を作れませんでした。［プロジェクト］の［TeX 一括移行］で同じ原稿を選び、分割ファイルや変換の診断を確認してください。",
            };
            return Ok(Some(response(format!(
                "{reason}\nファイルは保存していません。"
            ))));
        }
    };
    let draft = &report["draft"];
    let path = draft["path"].as_str().context("Missing draft path")?;
    let count = |v: &Value| v.as_u64().unwrap_or(0);
    let files = count(&draft["inputs"]).max(1);
    let flagged = count(&draft["flagged"]);
    let pending = count(&draft["pending_blocks"]);
    let commands = count(&draft["literal_commands"]);
    let formulas = count(&draft["math"]["formulas"]);
    let literal = count(&draft["math"]["literal"]);
    let info = match draft["reference_pdf"]["status"].as_str() {
        Some("applied") => "元 PDF に合わせて配置を補正しました。",
        _ => "元 PDF による配置補正は使っていません。",
    };
    let warning = reference_warning(draft);
    let applied = report["applied"] == true;
    let action = if applied {
        "と対応表を保存しました。"
    } else {
        "と対応表の案を作りました。"
    };
    let mut reply = format!(
        "{files} ファイルから {path} {action}{info}\n数式 {formulas} 件のうち {} 件を変換しました。",
        formulas.saturating_sub(literal)
    );
    if literal > 0 {
        reply.push_str(&format!("数式 {literal} 件は TeX のままです。"));
    }
    let images = count(&draft["images"]);
    if images > 0 {
        let operation = if applied {
            "コピーしました。"
        } else {
            "コピーする案です。"
        };
        reply.push_str(&format!("原稿の隣に画像を {images} 点{operation}"));
    }
    if pending > 0 {
        reply.push_str(&format!("未変換のブロックが {pending} 件あります。"));
    }
    if commands > 0 {
        reply.push_str(&format!("本文に TeX のまま残った命令が {commands} 件あります。命令名と該当箇所は対応表の literal_commands に記録しました。"));
    }
    if flagged > 0 {
        reply.push_str(&format!(
            "対応表に注意点のある項目が {flagged} 件あります。"
        ));
    }
    reply.push_str(&warning);
    if report["overwriting"] == true {
        if report["previous_edited"] == true {
            reply.push_str("\n前回の移行後に編集された原稿です。");
        }
        reply.push_str(if applied {
            "\n元の .yu と対応表を同じフォルダの Fuzukue-backups に退避して上書きしました。"
        } else {
            "\n保存時に元の .yu と対応表を同じフォルダの Fuzukue-backups に退避して上書きします。"
        });
    }
    if !applied && report["save_on_completion"] != true {
        reply.push_str("\nまだ保存していません。［変更案を見る］から内容を確認して保存できます。");
    }
    Ok(Some(response(reply)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::{Desktop, Project};
    #[test]
    fn reimport_flags_are_explicit_and_independent() {
        assert_eq!(
            flags("d/--overwrite a.tex"),
            ("d/--overwrite a.tex", false, false)
        );
        assert_eq!(
            flags("--review --overwrite doc.tex"),
            ("doc.tex", true, true)
        );
        assert_eq!(
            flags("--overwrite --review   book :: a b.tex"),
            ("book :: a b.tex", true, true)
        );
        assert_eq!(
            flags("-- --overwrite foo.tex"),
            ("--overwrite foo.tex", false, false)
        );
    }
    #[test]
    fn explicit_paths_only() {
        let mut bridge = Bridge::default().with_desktop(Desktop {
            address: "127.0.0.1:1".parse().unwrap(),
            ticket: "unused".into(),
            names: vec!["WSL:lab".into(), "paper box".into()],
        });
        for arg in [
            "",
            "main.tex",
            "unknown :: main.tex",
            "WSL:lab :: ../x.tex",
            "WSL:lab :: a.yu",
            "WSL:lab :: a.tex\nb.tex",
            "paper box :: /main.tex",
            "WSL:lab :: .state/x.tex",
        ] {
            assert!(target(&bridge, arg).is_none(), "{arg}");
        }
        assert_eq!(
            target(&bridge, "paper box :: 子/第 一.TEX"),
            Some(("paper box", "子/第 一.TEX"))
        );
        bridge.project = Some(Project {
            label: "selected".into(),
            root: ".".into(),
            private: "local".into(),
            library: None,
        });
        assert_eq!(
            target(&bridge, "docs/main.tex"),
            Some(("selected", "docs/main.tex"))
        );
        assert_eq!(
            target(&bridge, "WSL:lab :: x.tex"),
            Some(("WSL:lab", "x.tex"))
        );
    }
}
