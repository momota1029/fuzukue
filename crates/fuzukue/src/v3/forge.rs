//! Invoked only by the local confirmation actions. No credentials or Git
//! configuration are handled here. The user's gh authenticates to github.com.
use super::catalog::{Origin, MAX_APP};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_v3::stamp;
use serde_json::{json, Value};
use std::{
    io::{Read, Seek},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub fn draft(origin: &Origin, source: &str, title: &str, body: &str) -> Result<String> {
    Github {
        cli: Path::new("gh"),
        origin,
    }
    .draft(source, title, body)
}

pub fn issue(origin: &Origin, title: &str, body: &str) -> Result<String> {
    Github {
        cli: Path::new("gh"),
        origin,
    }
    .issue(title, body)
}

struct Github<'a> {
    cli: &'a Path,
    origin: &'a Origin,
}

impl Github<'_> {
    fn check(&self, title: &str, body: &str) -> Result<Value> {
        self.origin.validate()?;
        ensure!(
            !title.trim().is_empty()
                && title.chars().count() <= 128
                && !title
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')),
            "件名は改行を含まない1〜128文字で入力してください"
        );
        ensure!(
            body.len() <= 60_000 && !body.contains('\0'),
            "本文は60,000バイト以内で入力してください"
        );
        let repo = self.get("")?;
        ensure!(
            repo["full_name"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(&self.origin.slug)),
            "リポジトリ名が変わっています。取得元を確認してください"
        );
        Ok(repo)
    }

    fn issue(&self, title: &str, body: &str) -> Result<String> {
        self.check(title, body)?;
        let slug = &self.origin.slug;
        self.post("/issues", json!({"title": title, "body": body}))
            .and_then(|issue| self.url("issues", &issue))
            .with_context(|| {
                format!(
                    "Issue の作成を確認できません。再送前に {slug} の Issues を確認してください"
                )
            })
    }

    fn draft(&self, source: &str, title: &str, body: &str) -> Result<String> {
        let base = self.origin;
        ensure!(
            !source.trim().is_empty() && source.len() <= MAX_APP && !source.contains('\0'),
            "変更後のアプリは空でない256 KiB以内の原稿にしてください"
        );
        ensure!(
            stamp(source) != base.digest,
            "取得時の版から変更がありません"
        );
        let repo = self.check(title, body)?;
        ensure!(
            repo["default_branch"] == base.branch,
            "既定のブランチが変わっています。アプリを再取得してください"
        );
        let encoded: String =
            url::form_urlencoded::byte_serialize(base.branch.as_bytes()).collect();
        let head = self.get(&format!("/branches/{encoded}"))?;
        ensure!(
            head["name"] == base.branch && head["commit"]["sha"] == base.commit,
            "既定のブランチが更新されています。アプリを再取得してください"
        );
        let tree = oid(&head["commit"]["commit"]["tree"])?;
        let mode = self.check_file(tree)?;
        // Start from the exact reviewed tree. The only changed entry is a
        // regular blob at the original path, with its executable bit preserved.
        let updated = self
            .post(
                "/git/trees",
                json!({
                    "base_tree": tree,
                    "tree": [{"path": base.file, "mode": mode, "type": "blob", "content": source}]
                }),
            )
            .context("変更案の送信に失敗しました。リポジトリへの書き込み権限を確認してください")?;
        let commit = self
            .post(
                "/git/commits",
                json!({
                    "message": title, "tree": oid(&updated)?, "parents": [&base.commit]
                }),
            )
            .context("GitHub に変更案を送信しましたが、コミットの作成を確認できません")?;
        let sha = oid(&commit)?;
        let branch = format!("fuzukue/app-{:032x}", rand::random::<u128>());
        let reference = format!("refs/heads/{branch}");
        let slug = &base.slug;
        self.post("/git/refs", json!({"ref":reference, "sha":sha}))
            .and_then(|created| {
                ensure!(
                    created["ref"] == reference && created["object"]["sha"] == sha,
                    "新規ブランチの応答が一致しません"
                );
                Ok(())
            })
            .with_context(|| {
                format!("コミット {sha} を作成しました。{slug} の {branch} の作成結果は未確認です")
            })?;
        // Never force-update or delete a ref on failure. If the response was
        // lost, a pull request may already be open for this branch.
        self.post(
            "/pulls",
            json!({
                "head": branch, "base": base.branch, "draft": true, "title": title, "body": body
            }),
        )
        .and_then(|pr| self.url("pull", &pr))
        .with_context(|| {
            format!("{slug} に {branch} を作成しました。再送前に Draft PR の有無を確認してください")
        })
    }

    fn check_file(&self, tree: &str) -> Result<&'static str> {
        let listing = self.get(&format!("/git/trees/{tree}?recursive=1"))?;
        let entry = listing["tree"]
            .as_array()
            .and_then(|list| list.iter().find(|e| e["path"] == self.origin.file))
            .context("取得元のツリーから対象のファイルを確認できません")?;
        let mode = match (entry["type"].as_str(), entry["mode"].as_str()) {
            (Some("blob"), Some("100644")) => "100644",
            (Some("blob"), Some("100755")) => "100755",
            _ => bail!("通常のファイルだけを変更できます"),
        };
        ensure!(
            entry["size"].as_u64().is_some_and(|n| n <= MAX_APP as u64),
            "元ファイルのサイズが不正です"
        );
        let blob = self.get(&format!("/git/blobs/{}", oid(entry)?))?;
        ensure!(blob["encoding"] == "base64", "取得元の本文を照合できません");
        let text = blob["content"]
            .as_str()
            .context("取得元の本文がありません")?;
        let original = STANDARD.decode(text.replace(['\r', '\n'], ""))?;
        ensure!(
            stamp(original) == self.origin.digest,
            "取得時のアプリと一致しません。アプリを再取得してください"
        );
        Ok(mode)
    }

    fn url(&self, section: &str, result: &Value) -> Result<String> {
        let number = result["number"]
            .as_u64()
            .filter(|n| *n > 0)
            .context("投稿番号がありません")?;
        Ok(format!(
            "https://github.com/{}/{section}/{number}",
            self.origin.slug
        ))
    }

    fn get(&self, endpoint: &str) -> Result<Value> {
        self.request(endpoint, None)
    }

    fn post(&self, endpoint: &str, data: Value) -> Result<Value> {
        self.request(endpoint, Some(data))
    }

    fn request(&self, endpoint: &str, data: Option<Value>) -> Result<Value> {
        // No shell, interpolation of user input by gh, or title/body in the
        // process arguments. Anonymous files avoid blocking while waiting.
        let mut cmd = Command::new(self.cli);
        cmd.env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
            .env_remove("GH_DEBUG")
            .env_remove("GH_REPO")
            .args([
                "api",
                "--hostname",
                "github.com",
                "--method",
                if data.is_some() { "POST" } else { "GET" },
            ])
            .arg(format!("/repos/{}{endpoint}", self.origin.slug))
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        if let Some(payload) = data {
            let mut file = tempfile::tempfile()?;
            serde_json::to_writer(&mut file, &payload)?;
            file.rewind()?;
            cmd.args(["--header", "Content-Type: application/json", "--input", "-"])
                .stdin(file);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut output = tempfile::tempfile()?;
        let mut child = cmd
            .stdout(output.try_clone()?)
            .spawn()
            .context("GitHub CLI (gh) を起動できません")?;
        let start = Instant::now();
        const LIMIT: u64 = 8 * 1024 * 1024;
        loop {
            if let Some(status) = child.try_wait()? {
                ensure!(
                    status.success(),
                    "gh が失敗しました。接続・ログイン・リポジトリへの権限を確認してください"
                );
                break;
            }
            if start.elapsed() > Duration::from_secs(45) || output.metadata()?.len() > LIMIT {
                let _ = child.kill();
                let _ = child.wait();
                bail!("GitHub の応答が時間またはサイズの上限を超えました");
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        ensure!(
            output.metadata()?.len() <= LIMIT,
            "GitHub の応答が8 MiBを超えました"
        );
        output.rewind()?;
        let mut bytes = Vec::new();
        output.take(LIMIT + 1).read_to_end(&mut bytes)?;
        serde_json::from_slice(&bytes).context("GitHub の応答を読み取れません")
    }
}

fn oid(object: &Value) -> Result<&str> {
    object["sha"]
        .as_str()
        .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("GitHub のオブジェクトIDが不正です")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    const SOURCE: &str = "my 名 = \"二版\"\n";
    const TITLE: &str = "--repo elsewhere/book";
    const BODY: &str = "変更の理由\n{branch}\n--label abc";

    fn fixture(mode: &str) -> Result<(tempfile::TempDir, Origin)> {
        let temp = tempfile::tempdir()?;
        let exe = temp.path().join("mock-gh");
        fs::write(temp.path().join("mode"), mode)?;
        fs::write(
            &exe,
            r#"#!/usr/bin/env python3
import json, sys
from pathlib import Path
root = Path(__file__).parent
mode = (root/'mode').read_text()
assert sys.argv[1:5] == ['api', '--hostname', 'github.com', '--method']
method, route = sys.argv[5:7]
assert route.startswith('/repos/owner/book')
route = route[len('/repos/owner/book'):]
assert sys.argv[7:] == (['--header', 'Content-Type: application/json', '--input', '-'] if method == 'POST' else [])
payload = json.load(sys.stdin) if method == 'POST' else None
with (root/'calls').open('a') as log:
    print(json.dumps([method, route, payload]),file=log)
if route == '/pulls' and mode == 'reject':
    sys.exit(1)
print(json.dumps({
    '': {'full_name':'owner/book', 'default_branch':'release/v1'},
    '/branches/release%2Fv1': {'name':'release/v1', 'commit':{
        'sha': ('c' if mode == 'advanced' else 'a')*40, 'commit':{'tree':{'sha':'b'*40}}}},
    '/git/trees/'+'b'*40+'?recursive=1': {'tree':[
        {'path':'lib/本.yu','type':'blob','mode':'100755','sha':'c'*40,'size':4}]},
    '/git/blobs/'+'c'*40: {'encoding':'base64','content':'YmFz\nZQ==\n'},
    '/git/trees': {'sha':'d'*40},
    '/git/commits': {'sha':'e'*40},
    '/git/refs': {'ref':(payload or {}).get('ref'), 'object':{'sha':'e'*40}},
    '/pulls': {'number':23},
    '/issues': {'number':24}
}[route]))
"#,
        )?;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700))?;
        Ok((
            temp,
            Origin {
                slug: "owner/book".into(),
                branch: "release/v1".into(),
                commit: "a".repeat(40),
                file: "lib/本.yu".into(),
                digest: stamp("base"),
            },
        ))
    }

    fn calls(temp: &tempfile::TempDir) -> Result<Vec<Value>> {
        fs::read_to_string(temp.path().join("calls"))?
            .lines()
            .map(|line| Ok(serde_json::from_str(line)?))
            .collect()
    }

    #[test]
    fn draft_changes_one_regular_file_and_only_creates_a_new_ref() -> Result<()> {
        let (temp, origin) = fixture("ok")?;
        let gh = Github {
            cli: &temp.path().join("mock-gh"),
            origin: &origin,
        };
        assert_eq!(
            gh.draft(SOURCE, TITLE, BODY)?,
            "https://github.com/owner/book/pull/23"
        );
        let log = calls(&temp)?;
        assert_eq!(log.len(), 8);
        assert_eq!(
            log[4],
            json!(["POST","/git/trees",{
                "base_tree":"b".repeat(40),"tree":[{"path":origin.file,"type":"blob","content":SOURCE,"mode":"100755"}]
            }])
        );
        assert_eq!(
            log[5],
            json!(["POST","/git/commits",{
                "tree":"d".repeat(40),"message":TITLE,"parents":[origin.commit]
            }])
        );
        let head = log[7][2]["head"].as_str().unwrap();
        assert!(head.starts_with("fuzukue/app-"));
        assert_eq!(
            log[6],
            json!(["POST","/git/refs",{
                "sha":"e".repeat(40), "ref":format!("refs/heads/{head}")
            }])
        );
        assert_eq!(
            log[7],
            json!(["POST","/pulls",{
                "head":head,"base":origin.branch,"title":TITLE,"body":BODY,"draft":true
            }])
        );
        Ok(())
    }

    #[test]
    fn issue_only_submits_the_confirmed_title_and_body() -> Result<()> {
        let (temp, origin) = fixture("ok")?;
        let gh = Github {
            cli: &temp.path().join("mock-gh"),
            origin: &origin,
        };
        assert_eq!(
            gh.issue(TITLE, BODY)?,
            "https://github.com/owner/book/issues/24"
        );
        assert_eq!(
            calls(&temp)?,
            vec![
                json!(["GET", "", null]),
                json!(["POST","/issues",{
                    "title":TITLE, "body":BODY
                }])
            ]
        );
        Ok(())
    }

    #[test]
    fn invalid_input_never_contacts_gh_and_stale_bases_never_write() -> Result<()> {
        let (temp, mut origin) = fixture("advanced")?;
        let cli = temp.path().join("mock-gh");
        let gh = Github {
            cli: &cli,
            origin: &origin,
        };
        assert!(gh.issue("title\nmore", BODY).is_err());
        assert!(gh.draft("base", TITLE, BODY).is_err());
        let mut bad = origin.clone();
        bad.slug = "owner/repo/../../other/repo".into();
        assert!(Github {
            cli: &cli,
            origin: &bad
        }
        .issue(TITLE, BODY)
        .is_err());
        assert!(!temp.path().join("calls").exists());
        assert!(gh.draft(SOURCE, TITLE, BODY).is_err());
        assert_eq!(calls(&temp)?.len(), 2);
        fs::write(temp.path().join("mode"), "ok")?;
        origin.digest = stamp("modified");
        assert!(Github {
            cli: &cli,
            origin: &origin
        }
        .draft(SOURCE, TITLE, BODY)
        .is_err());
        assert!(calls(&temp)?.iter().all(|entry| entry[0] == "GET"));
        Ok(())
    }

    #[test]
    fn failed_pr_reports_the_created_branch_without_retry_or_cleanup() -> Result<()> {
        let (temp, origin) = fixture("reject")?;
        let gh = Github {
            cli: &temp.path().join("mock-gh"),
            origin: &origin,
        };
        let message = gh.draft(SOURCE, TITLE, BODY).unwrap_err().to_string();
        let log = calls(&temp)?;
        assert_eq!(log.len(), 8);
        assert!(message.contains(log[7][2]["head"].as_str().unwrap()));
        Ok(())
    }
}
