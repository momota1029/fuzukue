//! Use gh's own authenticated artifact download. Never pass credentials to
//! the installer or take a repository, workflow, filename or URL from the UI.
use super::*;

const REPO: &str = "momota1029/fuzukue";
const RUNS: &str = "repos/momota1029/fuzukue/actions/workflows/v3-demo.yml/runs?branch=main&event=workflow_dispatch&status=success&per_page=20";

fn gh(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(forge::cli_path());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.current_dir(dir)
        .env("GH_HOST", "github.com")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .stdin(Stdio::null())
        .args(args);
    cmd
}

fn artifact(dir: &Path, id: u64, name: &str) -> Result<Command> {
    // Some gh builds reject downloads into the implicit "." even in a new
    // directory. Give both downloads the same absolute, private destination.
    let dest = std::path::absolute(dir)?;
    let mut cmd = gh(
        &dest,
        &[
            "run",
            "download",
            &id.to_string(),
            "--repo",
            REPO,
            "--name",
            name,
        ],
    );
    cmd.arg("--dir").arg(dest);
    Ok(cmd)
}

fn checked(mut cmd: Command) -> Result<Vec<u8>> {
    let out = cmd.output()?;
    ensure!(out.status.success(), "gh failed");
    Ok(out.stdout)
}

fn candidate(index: &Value, current: u64) -> Option<(u64, &str)> {
    index["workflow_runs"]
        .as_array()?
        .iter()
        .filter_map(|r| {
            let id = r["id"].as_u64()?;
            let sha = r["head_sha"].as_str()?;
            (id > current
                && sha.len() == 40
                && sha.bytes().all(|c| c.is_ascii_hexdigit())
                && r["repository"]["full_name"] == REPO
                && r["head_repository"]["full_name"] == REPO
                && r["path"] == ".github/workflows/v3-demo.yml"
                && r["event"] == "workflow_dispatch"
                && r["head_branch"] == "main"
                && r["status"] == "completed"
                && r["conclusion"] == "success")
                .then_some((id, sha))
        })
        .max_by_key(|(id, _)| *id)
}

fn digest(id: u64, sha: &str, build: &str, manifest: &str, name: &str) -> Result<String> {
    ensure!(
        build.trim() == format!("{id} {sha}"),
        "artifact/build mismatch"
    );
    let hash = manifest
        .lines()
        .filter_map(|s| s.split_once("  "))
        .find(|(_, file)| *file == name)
        .context("checksum")?
        .0;
    ensure!(
        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid checksum"
    );
    Ok(hash.to_string())
}

pub(super) fn download() -> Result<Option<Ready>> {
    let dir = tempfile::tempdir()?;
    let index: Value = serde_json::from_slice(&checked(gh(
        dir.path(),
        &["api", "--hostname", "github.com", RUNS],
    ))?)?;
    let current = build_id().context("missing workflow id")?;
    let Some((id, sha)) = candidate(&index, current) else {
        return Ok(None);
    };
    let get = |name: &str| checked(artifact(dir.path(), id, name)?);
    get("verified-desktop")?;
    let hash = digest(
        id,
        sha,
        &fs::read_to_string(dir.path().join("BUILD"))?,
        &fs::read_to_string(dir.path().join("SHA256SUMS"))?,
        asset(),
    )?;
    get(match env::consts::OS {
        "windows" => "preview-windows-wsl",
        "linux" => "preview-linux",
        "macos" if cfg!(target_arch = "aarch64") => "preview-macos-26",
        "macos" => "preview-macos-26-intel",
        _ => bail!("unsupported desktop"),
    })?;
    let file = dir.path().join(asset());
    let size = usize::try_from(fs::metadata(&file)?.len())?;
    ensure!((1..=LIMIT).contains(&size), "invalid archive length");
    prepare(
        Release {
            tag: format!("main-{id}"),
            size,
            digest: hash,
        },
        &fs::read(file)?,
    )
    .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gh_download_uses_one_explicit_absolute_directory() -> Result<()> {
        let dir = Path::new("更新用の 作業場所");
        let dest = std::path::absolute(dir)?;
        for name in [
            "verified-desktop",
            "preview-windows-wsl",
            "preview-linux",
            "preview-macos-26",
            "preview-macos-26-intel",
        ] {
            let cmd = artifact(dir, 27, name)?;
            assert_eq!(cmd.get_current_dir(), Some(dest.as_path()));
            let args: Vec<_> = cmd.get_args().collect();
            assert_eq!(
                args[..8],
                ["run", "download", "27", "--repo", REPO, "--name", name, "--dir"]
            );
            assert_eq!(args[8..], [dest.as_os_str()]);
        }
        Ok(())
    }

    #[test]
    fn only_completed_main_builds_from_our_workflow() {
        let sha = "a".repeat(40);
        let run = json!({"id":27,"head_sha":sha,"repository":{"full_name":REPO},"head_repository":{"full_name":REPO},
            "path":".github/workflows/v3-demo.yml","head_branch":"main","event":"workflow_dispatch",
            "status":"completed","conclusion":"success"});
        let mut index = json!({"workflow_runs":[run]});
        assert_eq!(candidate(&index, 26), Some((27, sha.as_str())));
        assert_eq!(candidate(&index, 27), None);
        for k in [
            "head_branch",
            "head_sha",
            "head_repository",
            "path",
            "status",
            "conclusion",
            "event",
            "repository",
        ] {
            index["workflow_runs"][0] = run.clone();
            index["workflow_runs"][0][k] = json!("other");
            assert_eq!(candidate(&index, 26), None);
        }
        let sums = format!("{}  a.zip\n", "0".repeat(64));
        assert!(digest(27, &sha, &format!("27 {sha}\n"), &sums, "a.zip").is_ok());
        assert!(digest(27, &sha, "28 abc", &sums, "a.zip").is_err());
        assert!(digest(27, &sha, &format!("27 {sha}"), &sums, "b.zip").is_err());
    }
}
