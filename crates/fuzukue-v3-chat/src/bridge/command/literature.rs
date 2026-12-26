use super::{request, response, workspace, Config, Event, Output};
use fuzukue_v3::WorkspaceOp;
use serde_json::Value;
use tokio::sync::mpsc;

const HELP: &str = "［対話］の［プロジェクト］で対象のフォルダを選び、/literature と入力してください。登録先を指定する場合は /literature lab のようにプロジェクト名だけを同じ行に入力してください。";

pub(super) async fn direct(
    config: &Config,
    message: &str,
    tx: &mpsc::Sender<Event>,
) -> Option<Output> {
    let arg = message
        .trim_start()
        .strip_prefix("/literature")
        .filter(|s| s.is_empty() || s.starts_with(char::is_whitespace))?;
    if arg.contains(['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}']) {
        return Some(response(HELP.into()));
    }
    let arg = arg.trim();
    let bridge = &config.bridge;
    let name = if arg.is_empty() {
        workspace(bridge, "").map(|(name, _)| name)
    } else {
        bridge.project_names().into_iter().find(|&name| name == arg)
    };
    let Some(name) = name else {
        return Some(response(HELP.into()));
    };
    let name = name.to_owned();
    let result = request(config, tx, move |bridge, _| {
        bridge.query(&name, WorkspaceOp::Literature)
    })
    .await;
    // Host errors can include private paths or notes.
    let reply = result.as_ref().ok().and_then(Value::as_str).unwrap_or(
        "文献の選別結果を確認できませんでした。プロジェクトへの接続と読み取り権限、references/selection.toml と台帳の内容を確認してください。",
    );
    Some(response(reply.to_owned()))
}
