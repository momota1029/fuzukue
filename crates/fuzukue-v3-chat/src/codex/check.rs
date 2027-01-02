//! Verifier subprocesses are fixed argv, launched only via the server's
//! trusted sandbox. Never run a script name or shell fragment from an agent.
use anyhow::{ensure, Context, Result};
use std::{
    env,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Suite {
    Cargo,
    Python,
    PythonTests,
    Replay,
    Node,
}

impl Suite {
    pub(crate) fn detect(paths: &[String]) -> Result<Vec<Self>> {
        let has = |name: &str| paths.iter().any(|p| p == name);
        let mut suites = Vec::new();
        if has("Cargo.toml") {
            ensure!(
                has("Cargo.lock"),
                "自動検査には追跡済みの Cargo.lock が必要です"
            );
            suites.push(Self::Cargo);
        }
        let unit =
            |path: &str| !path.contains('/') && path.starts_with("test") && path.ends_with(".py");
        let nested = paths
            .iter()
            .any(|path| path.strip_prefix("tests/").is_some_and(unit));
        if paths.iter().any(|path| unit(path)) || (nested && has("tests/__init__.py")) {
            suites.push(Self::Python);
        }
        if nested && !has("tests/__init__.py") {
            suites.push(Self::PythonTests);
        }
        if has("package.json") {
            suites.push(Self::Node);
        }
        ensure!(
            !suites.is_empty(),
            "検査対象がありません。Cargo、Python unittest または Node のテストが必要です"
        );
        Ok(suites)
    }

    pub(crate) fn command(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Cargo => ("cargo", &["test", "--workspace", "--locked", "--offline"]),
            Self::Python | Self::PythonTests | Self::Replay => {
                let program = if cfg!(windows) { "python" } else { "python3" };
                if self == Self::Replay {
                    (
                        program,
                        &[
                            "-E",
                            "-s",
                            "-B",
                            "-m",
                            "unittest",
                            "discover",
                            "-s",
                            "tests",
                            "-p",
                            "test_dogfood.py",
                        ],
                    )
                } else if self == Self::PythonTests {
                    (
                        program,
                        &[
                            "-E", "-s", "-B", "-m", "unittest", "discover", "-s", "tests",
                        ],
                    )
                } else {
                    (program, &["-I", "-B", "-m", "unittest", "discover"])
                }
            }
            Self::Node => ("node", &["--test", "--test-reporter=tap"]),
        }
    }

    // A zero exit with no executed tests is not evidence of a passing suite.
    fn passed(self, output: &str) -> usize {
        match self {
            Self::Cargo => output
                .lines()
                .filter_map(|line| {
                    line.strip_prefix("test result: ok. ")?
                        .split_once(" passed;")?
                        .0
                        .parse::<usize>()
                        .ok()
                })
                .fold(0, usize::saturating_add),
            Self::Node => output
                .lines()
                .rev()
                .find_map(|line| line.strip_prefix("# pass ")?.parse().ok())
                .unwrap_or(0),
            Self::Python | Self::PythonTests | Self::Replay => {
                let mut lines = output.lines().rev().filter(|s| !s.trim().is_empty());
                let skipped = match lines.next() {
                    Some("OK") => 0,
                    Some(summary) if summary.starts_with("OK (") && summary.ends_with(')') => {
                        summary[4..summary.len() - 1]
                            .split(',')
                            .filter_map(|item| {
                                item.trim().strip_prefix("skipped=")?.parse::<usize>().ok()
                            })
                            .next()
                            .unwrap_or(0)
                    }
                    _ => return 0,
                };
                let ran = lines
                    .next()
                    .and_then(|line| {
                        line.strip_prefix("Ran ")?
                            .split_once(" test")?
                            .0
                            .parse::<usize>()
                            .ok()
                    })
                    .unwrap_or(0);
                ran.saturating_sub(skipped)
            }
        }
    }

    pub(crate) async fn run(self, cli: &Path, root: &Path) -> Result<Result<usize, String>> {
        super::check_executable(cli)?;
        let (program, args) = self.command();
        let dirs: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .filter(|p| p.is_absolute() && !p.starts_with(root))
            .collect();
        let exe = format!("{program}{}", env::consts::EXE_SUFFIX);
        let exe = dirs
            .iter()
            .map(|dir| dir.join(&exe))
            .find(|p| p.is_file())
            .with_context(|| format!("{program} が見つかりません"))?;
        let temp = tempfile::Builder::new().prefix("fz-check-").tempdir()?;
        let scratch = temp.path().join("tmp");
        std::fs::create_dir(&scratch)?;
        let mut command = Command::new(cli);
        command
            .env_clear()
            .current_dir(root)
            .args([
                "sandbox",
                "-c",
                "sandbox_mode=\"workspace-write\"",
                "-c",
                "sandbox_workspace_write.network_access=false",
                "-c",
                "sandbox_workspace_write.exclude_slash_tmp=true",
                "-c",
                "sandbox_workspace_write.exclude_tmpdir_env_var=false",
                "-c",
                "features.codex_hooks=false",
                "--",
            ])
            .arg(exe)
            .args(args)
            .env("PATH", env::join_paths(&dirs)?)
            .env("HOME", temp.path())
            .env("CODEX_HOME", temp.path())
            .env("TMPDIR", &scratch)
            .env("TEMP", &scratch)
            .env("TMP", &scratch)
            .env("CARGO_TARGET_DIR", scratch.join("target"))
            .env("CARGO_NET_OFFLINE", "true")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if self == Self::Cargo {
            for (var, subdir) in [("CARGO_HOME", ".cargo"), ("RUSTUP_HOME", ".rustup")] {
                if let Some(dir) = env::var_os(var)
                    .map(PathBuf::from)
                    .or_else(|| env::home_dir().map(|h| h.join(subdir)))
                {
                    command.env(var, dir);
                }
            }
        }
        #[cfg(windows)]
        {
            command
                .creation_flags(0x08000000)
                .env("USERPROFILE", temp.path());
            for name in [
                "SystemRoot",
                "ProgramFiles",
                "ProgramFiles(x86)",
                "ProgramData",
                "ComSpec",
            ] {
                if let Some(value) = env::var_os(name) {
                    command.env(name, value);
                }
            }
        }
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command
            .spawn()
            .context("検査用の Codex sandbox を起動できません")?;
        #[cfg(unix)]
        let _group = super::Group(
            child
                .id()
                .and_then(|pid| rustix::process::Pid::from_raw(pid as i32)),
        );
        #[cfg(windows)]
        let _job = super::windows::attach(&child)?;
        let stdout = child.stdout.take().context("Missing stdout")?;
        let stderr = child.stderr.take().context("Missing stderr")?;
        let (status, out, err) = tokio::time::timeout(Duration::from_secs(900), async {
            tokio::try_join!(child.wait(), read(stdout), read(stderr))
        })
        .await
        .context("テストが15分以内に終了しませんでした")??;
        // unittest emits its own report on stderr. Never count test-case
        // stdout as part of that report.
        let results = match self {
            Self::Python | Self::PythonTests | Self::Replay => err,
            _ => out,
        };
        let count = self.passed(&String::from_utf8_lossy(&results));
        if status.success() && count > 0 {
            return Ok(Ok(count));
        }
        // Keep untrusted test stdout out of the conversation and other providers.
        // A repair can inspect files in its own fresh copy to reproduce the issue.
        let reason = if status.success() {
            "テスト実行件数を確認できません".into()
        } else {
            format!("テストに失敗しました（{status}）")
        };
        Ok(Err(format!("{program} {} · {reason}", args.join(" "))))
    }
}

async fn read(stream: impl tokio::io::AsyncRead + Unpin) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    stream
        .take(2 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err(std::io::Error::other("検査結果が 2 MiB を超えました"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_recognizable_nonzero_test_results() {
        assert_eq!(Suite::Python.passed("Ran 0 tests in 0.000s\nOK"), 0);
        assert_eq!(Suite::Python.passed("Ran 2 tests in 0.023s\nOK"), 2);
        assert_eq!(
            Suite::Python.passed("Ran 2 tests in 0.001s\nOK (skipped=2)"),
            0
        );
        assert_eq!(Suite::Python.passed("Ran 2 tests in 0.001s\nFAILED"), 0);
        assert_eq!(
            Suite::Python.passed("Ran 9 tests in 0.1s\nOK\nRan 0 tests in 0s\nOK"),
            0
        );
        assert_eq!(
            Suite::detect(&["test_core.py".into(), "tests/test_cli.py".into()]).unwrap(),
            [Suite::Python, Suite::PythonTests]
        );
        assert_eq!(Suite::Node.passed("PASS"), 0);
        assert_eq!(Suite::Node.passed("# pass 3"), 3);
        assert_eq!(
            Suite::Cargo
                .passed("test result: ok. 2 passed; 0 failed\ntest result: ok. 1 passed; 0 failed"),
            3
        );
        assert!(Suite::detect(&["Cargo.toml".into()]).is_err());
        assert!(Suite::detect(&["run-tests.sh".into()]).is_err());
    }
}
