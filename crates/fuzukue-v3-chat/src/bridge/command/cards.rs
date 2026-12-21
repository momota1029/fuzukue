//! No model is needed to list a paper's cards or replace a literal excerpt.
//! Never accept a revision or metadata from the command text.
use super::*;
use anyhow::{bail, ensure};
use fuzukue_v3::{
    cards::{CardPage, CardQuery},
    WorkspaceOp,
};

const HELP:&str="［プロジェクト］で原稿のフォルダを選び、/cards で一覧を確認してください。複数の登録先がある場合は /cards lab :: writing/notes/harness のように指定します。\n変更案を作るには、次のように本文中で一度だけ現れる箇所を指定してください。\n/card writing/notes/harness/cards/prop/step.md\n変更前\n=>\n変更後";

fn run(
    bridge: &Bridge,
    queue: &Path,
    workspace: &str,
    path: &str,
    index: bool,
    change: Option<&str>,
) -> Result<String> {
    let page = |query| -> Result<CardPage> {
        Ok(serde_json::from_value(
            bridge.query(workspace, WorkspaceOp::Cards { query })?,
        )?)
    };
    if index {
        let deck = if path.is_empty() {
            let CardPage::Decks { decks } = page(CardQuery::Decks)? else {
                bail!("Invalid response")
            };
            if decks.is_empty() {
                return Ok(format!("{workspace} に執筆用カードが見つかりません。harness.toml または structure.yaml と cards/ があるフォルダを選んでください。"));
            }
            if decks.len() != 1 {
                let list = decks
                    .iter()
                    .map(|deck| {
                        format!(
                            "/cards {workspace} :: {}",
                            if deck.is_empty() { "." } else { deck }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                return Ok(format!(
                    "原稿が {} 件あります。読みたい原稿を指定してください。\n{list}",
                    decks.len()
                ));
            }
            decks[0].clone()
        } else if path == "." {
            String::new()
        } else {
            path.into()
        };
        let mut offset = 0;
        let mut reply = String::new();
        loop {
            let CardPage::Index {
                rows, total, next, ..
            } = page(CardQuery::Index {
                deck: deck.clone(),
                offset,
            })?
            else {
                bail!("Invalid index")
            };
            if offset == 0 {
                reply=format!("{workspace}  {deck}  ·  {total} 枚\n本文を指定して変更案を作るには、/card の行に続けて「変更前」「=>」「変更後」を改行して入力してください。［カード］でも編集できます。")
            }
            for r in rows {
                if reply.len() + r.path.len() + workspace.len() > 12000 {
                    reply.push_str("\n残りは［カード］で検索できます。");
                    return Ok(reply);
                }
                let status = r.status.or(r.role).unwrap_or_default();
                let flags = r.warnings.join(", ");
                reply.push_str(&format!(
                    "\n\n{}  {status}  {flags}\n/card {workspace} :: {}",
                    r.id, r.path
                ));
            }
            let Some(n) = next else { break };
            ensure!(n > offset && n < total && total <= 4096, "Invalid offset");
            offset = n;
        }
        return Ok(reply);
    }
    let CardPage::Document {
        row,
        revision,
        body,
        ..
    } = page(CardQuery::Read { path: path.into() })?
    else {
        bail!("Invalid card")
    };
    let Some(change) = change else {
        let state = row.status.or(row.role).unwrap_or_default();
        return Ok(format!(
            "{}  ·  {}  ·  {state}\n{path}\n{}\n{HELP}",
            row.id,
            row.title,
            row.warnings.join(", ")
        ));
    };
    let Some((before, after)) = change.split_once("\n=>\n") else {
        return Ok(HELP.into());
    };
    if before.trim().is_empty() || before == after || after.contains("\n=>\n") {
        return Ok(HELP.into());
    }
    let text = body.replace("\r\n", "\n");
    if !text.contains(before) || text.find(before) != text.rfind(before) {
        return Ok("変更前の文字列を本文で一か所に特定できません。前後の文を含め、原文どおりに指定してください。保存していません。".into());
    }
    let report=bridge.call(&json!({"name":"project_edit","arguments":{"workspace":workspace,"path":path,"revision":revision,"replacements":[{"before":before,"after":after}]}}),Some(queue))?;
    let card = &report["card"];
    ensure!(card["id"].as_str() == Some(&row.id), "Unexpected card");
    let mut reply = format!("{} の本文の変更案を作りました。", row.id);
    if card["fact_changed"] == true {
        let status = card["status"].as_str().context("Missing status")?;
        reply.push_str(&format!(
            "反映後の検証状態は {status} です。関連する説明は {} 枚です。",
            row.explained_by.len()
        ));
    }
    reply.push_str(
        "\nまだ保存していません。［変更案を見る］で差分を確認し、［変更を反映］を選んでください。",
    );
    Ok(reply)
}

pub(super) async fn direct(
    config: &Config,
    message: &str,
    tx: &mpsc::Sender<Event>,
) -> Result<Option<Output>> {
    let message = message.trim_start().replace("\r\n", "\n");
    let (line, change) = message
        .split_once('\n')
        .map_or((message.as_str(), None), |(l, c)| (l, Some(c)));
    let (cmd, arg) = line
        .trim()
        .split_once(char::is_whitespace)
        .unwrap_or((line.trim(), ""));
    let index = match cmd {
        "/cards" => true,
        "/card" => false,
        _ => return Ok(None),
    };
    let arg = arg.trim();
    let bridge = &config.bridge;
    let names = bridge.project_names();
    let selected = if index && names.contains(&arg) {
        Some((arg, ""))
    } else {
        workspace(bridge, arg)
    };
    let Some((name, path)) = selected else {
        let list = names
            .iter()
            .take(12)
            .copied()
            .collect::<Vec<_>>()
            .join("、");
        return Ok(Some(response(format!("{list}\n{HELP}").trim().to_string())));
    };
    if index && change.is_some_and(|s| !s.trim().is_empty()) || !index && !path.ends_with(".md") {
        return Ok(Some(response(HELP.into())));
    }
    let name = name.to_owned();
    let path = path.to_owned();
    let change = change.map(str::to_owned);
    let result = request(config, tx, move |bridge, queue| {
        run(bridge, queue, &name, &path, index, change.as_deref())
    })
    .await;
    let mut reply=result.unwrap_or_else(|_|"カードの確認に失敗しました。［カード］でパスと本文、依存関係を確認してください。保存していません。".into());
    if reply.len() > 15500 {
        reply.truncate(reply.floor_char_boundary(15400));
        reply.push_str("\n… ［カード］で続きを確認できます。");
    }
    Ok(Some(response(reply)))
}
