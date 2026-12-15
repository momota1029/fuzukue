use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::time::{Duration, SystemTime};

use anyhow::{bail, ensure, Context, Result};

use super::{absolute_path, open_entry, open_path, profile, DIRECTORY, ENTRY};
use crate::mail::{config_path, Store};

pub(in crate::mail) fn cli(args: &[String]) -> Result<()> {
    match args {
        [command, rest @ ..] if command == "profiles" && rest.len() <= 1 => {
            let roots = if let Some(root) = rest.first() {
                vec![root.into()]
            } else {
                profile::discovery_roots()?
            };
            let mut profiles = BTreeSet::new();
            for root in roots {
                profiles.extend(profile::profiles(&root)?);
            }
            for path in profiles {
                println!("{}", path.display());
            }
        }
        [command, profile, executable, mode @ ..] if matches!(command.as_str(), "unit" | "agent") => {
            let path = Path::new(profile);
            ensure!(absolute_path(path), "Thunderbird の profile は絶対パスで指定する");
            let path = fs::canonicalize(path).context("Thunderbird の profile を開けない")?;
            ensure!(path.is_dir(), "Thunderbird の profile はディレクトリーを指定する");
            let path = path.to_str().context("Thunderbird の profile は UTF-8 のパスで指定する")?;
            if command == "unit" {
                print!("{}", unit(&launch_args(path, executable, mode, true)?));
            } else {
                let log = match mode {
                    [] => None,
                    [option, log] if option == "--log" => {
                        ensure!(absolute_path(Path::new(log)) && !log.chars().any(char::is_control),
                            "診断ログは絶対パスで指定する");
                        Some(log.as_str())
                    }
                    _ => bail!("agent の引数が不正"),
                };
                print!("{}", agent(&launch_args(path, executable, &[], false)?, log));
            }
        }
        [command, account, rest @ ..] if command == "status" && rest.len() <= 2 => {
            let minutes = rest.first().map(|s| s.parse::<u64>()).transpose()
                .context("未更新と判定する分数は整数で指定する")?.unwrap_or(60);
            ensure!((1..=525_600).contains(&minutes), "分数は 1〜525600 の範囲で指定する");
            let config = config_path().context("設定ディレクトリーが未設定")?;
            let store = Store::from_file(&config, Path::new("."))?.context("mail.toml にメールアカウントがない")?;
            let account = store.thunderbird_accounts.get(account).context("指定した Thunderbird アカウントがない")?;
            if account.folders.is_empty() {
                println!("Thunderbird の許可フォルダーがない");
            }
            for (folder, path) in &account.folders {
                let age = last_change(&account.path(path))?.and_then(|date| date.elapsed().ok());
                match age {
                    Some(age) if age < Duration::from_secs(minutes * 60) => {
                        println!("{folder:?}: 保存先の最終更新は {} 分前", age.as_secs() / 60);
                    }
                    Some(age) => println!("{folder:?}: {} 分間更新なし。新着が来るはずなら Thunderbird の同期・認証を確認", age.as_secs() / 60),
                    None => println!("{folder:?}: 保存済みデータの更新時刻を取得できない"),
                }
            }
            if let Some(log) = rest.get(1) {
                if password_prompt(Path::new(log))? {
                    println!("最近の定期確認ログに認証待ちの記録がある。GUI で再認証が必要か確認");
                } else {
                    println!("最近の定期確認ログで認証待ちは検出されなかった");
                }
            }
        }
        _ => bail!("fuzukue-server mail thunderbird profiles [root] | unit <profile> <executable> [--flatpak | --xvfb <xvfb-run>] | agent <profile> <executable> [--log <path>] | status <account> [minutes [log]]"),
    }
    Ok(())
}

fn last_change(path: &Path) -> Result<Option<SystemTime>> {
    let file = match open_path(path, ENTRY) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let metadata = file.metadata()?;
    if metadata.is_file() {
        return Ok(Some(metadata.modified()?));
    }
    ensure!(metadata.is_dir(), "Thunderbird の保存先は通常ファイルまたはディレクトリーが必要");
    match open_entry(&file, "cur".as_ref(), DIRECTORY) {
        Ok(cur) => Ok(Some(cur.metadata()?.modified()?)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn password_prompt(path: &Path) -> Result<bool> {
    use std::io::{Seek, SeekFrom};
    const LOG_WINDOW: u64 = 256 * 1024;
    let mut log = open_path(path, ENTRY).context("診断ログは絶対パスで指定する")?;
    let metadata = log.metadata()?;
    ensure!(metadata.is_file(), "診断ログは通常ファイルが必要");
    let start = metadata.len().saturating_sub(LOG_WINDOW);
    log.seek(SeekFrom::Start(start))?;
    let mut log = BufReader::new(log.take(LOG_WINDOW));
    let mut line = Vec::new();
    let mut detected = false;
    if start != 0 {
        log.read_until(b'\n', &mut line)?;
    }
    loop {
        line.clear();
        if log.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let text = String::from_utf8_lossy(&line);
        if text.contains("not biffing server") && text.contains("requirespassword = 1")
            && text.contains("password prompt required = 1")
        {
            detected = true;
        }
    }
    Ok(detected)
}

fn launch_args<'a>(profile: &'a str, executable: &'a str, mode: &'a [String], linux: bool) -> Result<Vec<&'a str>> {
    let mut parts = Path::new(profile).components().skip(1);
    let windows_mount = parts.next().is_some_and(|part| part.as_os_str() == "mnt")
        && parts.next().is_some_and(|part| {
            let drive = part.as_os_str().as_encoded_bytes();
            drive.len() == 1 && drive[0].is_ascii_alphabetic()
        });
    ensure!(
        !linux || !windows_mount,
        "Windows 側の Thunderbird プロファイルは WSL から読み取り専用で使う"
    );
    ensure!(absolute_path(Path::new(executable)), "実行ファイルは絶対パスで指定する");
    let mut arguments = match mode {
        [] => vec![executable, "--headless"],
        [option] if linux && option == "--flatpak" => {
            vec![executable, "run", "org.mozilla.Thunderbird", "--headless"]
        }
        [option, xvfb] if linux && option == "--xvfb" => {
            ensure!(absolute_path(Path::new(xvfb)), "xvfb-run は絶対パスで指定する");
            vec![xvfb, "-a", executable]
        }
        _ => bail!("Thunderbird の起動方式が不正"),
    };
    arguments.extend(["--new-instance", "-profile", profile]);
    ensure!(
        arguments.iter().all(|arg| !arg.chars().any(char::is_control)),
        "起動引数に制御文字は使えない"
    );
    Ok(arguments)
}

fn unit(args: &[&str]) -> String {
    let args = args.iter().map(|arg| format!("\"{}\"", arg
        .replace('\\', "\\\\").replace('"', "\\\"")
        .replace('%', "%%").replace('$', "$$")))
        .collect::<Vec<_>>().join(" ");
    format!("[Unit]\nDescription=Thunderbird mail sync\n\n[Service]\nType=exec\nExecStart={args}\nEnvironment=MOZ_LOG=MsgBiffLog:4\n\n[Install]\nWantedBy=default.target\n")
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn agent(args: &[&str], log: Option<&str>) -> String {
    let args = args.iter().map(|arg| format!("      <string>{}</string>\n", xml(arg)))
        .collect::<String>();
    let diagnostics = log.map(|path| format!(
        "    <key>EnvironmentVariables</key>\n    <dict><key>MOZ_LOG</key><string>MsgBiffLog:4</string></dict>\n    <key>StandardErrorPath</key><string>{}</string>\n",
        xml(path),
    )).unwrap_or_default();
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n  <dict>\n    <key>Label</key><string>org.fuzukue.thunderbird</string>\n    <key>ProgramArguments</key>\n    <array>\n{args}    </array>\n    <key>RunAtLoad</key><true/>\n{diagnostics}  </dict>\n</plist>\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_arguments_preserve_paths_and_separate_displays() -> Result<()> {
        let profile = "/profile/a $b %n & c";
        let args = launch_args(profile, "/usr/bin/thunderbird", &[], true)?;
        assert_eq!(args, ["/usr/bin/thunderbird", "--headless", "--new-instance", "-profile", profile]);
        assert!(unit(&args).contains(r#""/profile/a $$b %%n & c""#));
        let plist = agent(&args, Some("/logs/a&b"));
        assert!(plist.contains("<string>/profile/a $b %n &amp; c</string>"));
        assert!(plist.contains("<string>/logs/a&amp;b</string>"));
        let fallback = ["--xvfb".to_string(), "/usr/bin/xvfb-run".to_string()];
        let args = launch_args(profile, "/usr/bin/thunderbird", &fallback, true)?;
        assert_eq!(&args[..3], ["/usr/bin/xvfb-run", "-a", "/usr/bin/thunderbird"]);
        assert!(!args.contains(&"--headless"));
        assert!(launch_args("/mnt/c/profile", "/usr/bin/thunderbird", &[], true).is_err());
        Ok(())
    }

    #[test]
    fn distinguishes_no_data_from_an_authentication_log() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = fs::canonicalize(temp.path())?;
        let mailbox = root.join("INBOX");
        assert!(last_change(&mailbox)?.is_none());
        fs::write(&mailbox, b"")?;
        assert!(last_change(&mailbox)?.is_some());
        let log = root.join("log");
        fs::write(&log, "not biffing server serverBusy = 1 requirespassword = 1 password prompt required = 0\n")?;
        assert!(!password_prompt(&log)?);
        fs::write(&log, "not biffing server serverBusy = 0 requirespassword = 1 password prompt required = 1\n")?;
        assert!(password_prompt(&log)?);
        Ok(())
    }
}
