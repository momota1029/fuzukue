//! Invoked only by the local confirmation actions. No credentials or Git
//! configuration are handled here. The user's gh authenticates to github.com.
use super::catalog::{self, Fork, Origin, Selection, MAX_APP};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_v3::stamp;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{Read, Seek},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub const CORE: &str = "momota1029/fuzukue";

pub fn core_issue(title: &str, body: &str) -> Result<String> {
    core_issue_with(cli_path(), title, body)
}

fn core_issue_with(cli: &Path, title: &str, body: &str) -> Result<String> {
    validate_message(title, body)?;
    let repo = api(cli, &format!("/repos/{CORE}"), None)?;
    ensure!(named(&repo, CORE) && public(&repo), tr!("v3-repo-changed"));
    let issue = api(
        cli,
        &format!("/repos/{CORE}/issues"),
        Some(json!({"title":title,"body":body})),
    )
    .with_context(|| tr!("v3-issue-unconfirmed", slug = CORE))?;
    let number = issue["number"]
        .as_u64()
        .filter(|n| *n > 0)
        .context(tr!("v3-missing-number"))?;
    Ok(format!("https://github.com/{CORE}/issues/{number}"))
}

pub fn draft(origin: &Origin, source: &str, title: &str, body: &str) -> Result<String> {
    Github {
        cli: cli_path(),
        origin,
    }
    .draft(source, title, body)
}

pub fn issue(origin: &Origin, title: &str, body: &str) -> Result<String> {
    Github {
        cli: cli_path(),
        origin,
    }
    .issue(title, body)
}

struct Github<'a> {
    cli: &'a Path,
    origin: &'a Origin,
}

fn validate_message(title: &str, body: &str) -> Result<()> {
    ensure!(
        !title.trim().is_empty()
            && title.chars().count() <= 128
            && !title
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')),
        tr!("v3-subject-limit")
    );
    ensure!(
        body.len() <= 60_000 && !body.contains('\0'),
        tr!("v3-description-limit")
    );
    Ok(())
}

impl Github<'_> {
    fn check(&self, title: &str, body: &str) -> Result<Value> {
        self.origin.validate()?;
        validate_message(title, body)?;
        let repo = self.get("")?;
        ensure!(named(&repo, &self.origin.slug), tr!("v3-repo-changed"));
        if let Some(fork) = &self.origin.fork {
            ensure!(
                id(&repo)? == fork.parent_id && public(&repo),
                tr!("v3-source-moved")
            );
        }
        Ok(repo)
    }

    fn issue(&self, title: &str, body: &str) -> Result<String> {
        self.check(title, body)?;
        let slug = &self.origin.slug;
        self.post("/issues", json!({"title": title, "body": body}))
            .and_then(|issue| self.url("issues", &issue))
            .with_context(|| tr!("v3-issue-unconfirmed", slug = slug))
    }

    fn draft(&self, source: &str, title: &str, body: &str) -> Result<String> {
        let base = self.origin;
        if let Some(key) = fuzukue_v3::skills::Skill::by_path(&base.file) {
            key.validate(source)?;
        }
        ensure!(
            !source.trim().is_empty() && source.len() <= MAX_APP && !source.contains('\0'),
            tr!("v3-proposal-size")
        );
        ensure!(stamp(source) != base.digest, tr!("v3-app-unchanged"));
        let repo = self.check(title, body)?;
        ensure!(
            repo["default_branch"] == base.branch,
            tr!("v3-branch-renamed")
        );
        let encoded = branch_path(&base.branch);
        let head = self.get(&format!("/branches/{encoded}"))?;
        ensure!(
            head["name"] == base.branch && head["commit"]["sha"] == base.commit,
            tr!("v3-branch-updated")
        );
        let tree = oid(&head["commit"]["commit"]["tree"])?;
        let mode = self.check_file(tree)?;
        let slug = if let Some(fork) = &base.fork {
            let (login, owner_id) = account(self.cli)?;
            verify_fork(self.cli, fork, &base.slug, &login, owner_id)?;
            &fork.slug
        } else {
            &base.slug
        };
        let upload = |path: &str, data| api(self.cli, &format!("/repos/{slug}{path}"), Some(data));
        // Start from the exact reviewed tree. The only changed entry is a
        // regular blob at the original path, with its executable bit preserved.
        let updated = upload(
            "/git/trees",
            json!({
                "base_tree": tree,
                "tree": [{"path": base.file, "mode": mode, "type": "blob", "content": source}]
            }),
        )
        .context(tr!("v3-proposal-error"))?;
        let commit = upload(
            "/git/commits",
            json!({
                "message": title, "tree": oid(&updated)?, "parents": [&base.commit]
            }),
        )
        .context(tr!("v3-commit-unconfirmed"))?;
        let sha = oid(&commit)?;
        let branch = format!("fuzukue/app-{:032x}", rand::random::<u128>());
        let reference = format!("refs/heads/{branch}");
        upload("/git/refs", json!({"ref":reference, "sha":sha}))
            .and_then(|created| {
                ensure!(
                    created["ref"] == reference && created["object"]["sha"] == sha,
                    tr!("v3-branch-response")
                );
                Ok(())
            })
            .with_context(|| {
                tr!(
                    "v3-branch-unconfirmed",
                    sha = sha,
                    slug = slug,
                    branch = branch
                )
            })?;
        // Never force-update or delete a ref on failure. If the response was
        // lost, a pull request may already be open for this branch.
        let mut pr = json!({
            "head": branch, "base": base.branch, "draft": true, "title": title, "body": body
        });
        if let Some(fork) = &base.fork {
            let (owner, repo) = fork.slug.split_once('/').context(tr!("v3-fork-invalid"))?;
            pr["head"] = json!(format!("{owner}:{branch}"));
            pr["head_repo"] = json!(repo);
        }
        self.post("/pulls", pr)
            .and_then(|pr| self.url("pull", &pr))
            .with_context(|| tr!("v3-pr-unconfirmed", slug = slug, branch = branch))
    }

    fn check_file(&self, tree: &str) -> Result<&'static str> {
        let listing = self.get(&format!("/git/trees/{tree}?recursive=1"))?;
        let entry = listing["tree"]
            .as_array()
            .and_then(|list| list.iter().find(|e| e["path"] == self.origin.file))
            .context(tr!("v3-tree-missing"))?;
        let mode = match (entry["type"].as_str(), entry["mode"].as_str()) {
            (Some("blob"), Some("100644")) => "100644",
            (Some("blob"), Some("100755")) => "100755",
            _ => bail!(tr!("v3-regular-only")),
        };
        ensure!(
            entry["size"].as_u64().is_some_and(|n| n <= MAX_APP as u64),
            tr!("v3-original-size")
        );
        let original = read_blob(self.cli, &self.origin.slug, oid(entry)?)?;
        ensure!(stamp(original) == self.origin.digest, tr!("v3-app-changed"));
        Ok(mode)
    }

    fn url(&self, section: &str, result: &Value) -> Result<String> {
        let number = result["number"]
            .as_u64()
            .filter(|n| *n > 0)
            .context(tr!("v3-missing-number"))?;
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
        api(
            self.cli,
            &format!("/repos/{}{endpoint}", self.origin.slug),
            data,
        )
    }
}

fn api(cli: &Path, path: &str, data: Option<Value>) -> Result<Value> {
    // No shell, interpolation of user input by gh, or title/body in the
    // process arguments. Anonymous files avoid blocking while waiting.
    let mut cmd = Command::new(cli);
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
        .arg(path)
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
        .context(tr!("v3-gh-start"))?;
    let start = Instant::now();
    const LIMIT: u64 = 8 * 1024 * 1024;
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), tr!("v3-gh-failed"));
            break;
        }
        if start.elapsed() > Duration::from_secs(45) || output.metadata()?.len() > LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            bail!(tr!("v3-gh-limit"));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    ensure!(output.metadata()?.len() <= LIMIT, tr!("v3-gh-size"));
    output.rewind()?;
    let mut bytes = Vec::new();
    output.take(LIMIT + 1).read_to_end(&mut bytes)?;
    serde_json::from_slice(&bytes).context(tr!("v3-gh-response"))
}

fn oid(object: &Value) -> Result<&str> {
    object["sha"]
        .as_str()
        .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .context(tr!("v3-gh-object"))
}

fn id(object: &Value) -> Result<u64> {
    object["id"]
        .as_u64()
        .filter(|id| *id > 0)
        .context(tr!("v3-gh-id"))
}

fn account(cli: &Path) -> Result<(String, u64)> {
    let user = api(cli, "/user", None).context(tr!("v3-gh-login"))?;
    let login = user["login"].as_str().context(tr!("v3-gh-username"))?;
    catalog::validate_slug(&format!("{login}/app"))?;
    Ok((login.to_owned(), id(&user)?))
}

fn read_blob(cli: &Path, slug: &str, sha: &str) -> Result<Vec<u8>> {
    let blob = api(cli, &format!("/repos/{slug}/git/blobs/{sha}"), None)?;
    ensure!(blob["encoding"] == "base64", tr!("v3-source-verify"));
    let text = blob["content"].as_str().context(tr!("v3-source-empty"))?;
    let bytes = STANDARD.decode(text.replace(['\r', '\n'], ""))?;
    ensure!(bytes.len() <= MAX_APP, tr!("v3-source-limit"));
    Ok(bytes)
}

fn branch_path(branch: &str) -> String {
    url::form_urlencoded::byte_serialize(branch.as_bytes()).collect()
}

fn public(repo: &Value) -> bool {
    repo["private"] == false && repo.get("visibility").is_none_or(|scope| scope == "public")
}

fn named(repo: &Value, slug: &str) -> bool {
    repo["full_name"]
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case(slug))
}

// Names can be reassigned and a same-named repository might be unrelated.
// Check both IDs and names before accepting a fork or posting any code.
fn verify_fork(cli: &Path, fork: &Fork, parent: &str, login: &str, owner: u64) -> Result<()> {
    ensure!(
        owner == fork.owner_id
            && fork
                .slug
                .split_once('/')
                .is_some_and(|(who, _)| who.eq_ignore_ascii_case(login)),
        tr!("v3-fork-account")
    );
    catalog::validate_slug(&fork.slug)?;
    let info = api(cli, &format!("/repos/{}", fork.slug), None)?;
    ensure!(
        named(&info, &fork.slug)
            && info["fork"] == true
            && id(&info)? == fork.id
            && id(&info["owner"])? == owner
            && public(&info)
            && id(&info["parent"])? == fork.parent_id
            && named(&info["parent"], parent),
        tr!("v3-fork-changed")
    );
    Ok(())
}

/// GET only. The confirmed destination includes the personal account and
/// any already-existing, possibly renamed fork of this public repository.
#[derive(Debug, PartialEq, Eq)]
struct Destination {
    slug: String,
    login: String,
    upstream_owner: u64,
    owner: u64,
    parent: u64,
    existing: Option<u64>,
}
impl Destination {
    fn inspect(cli: &Path, slug: &str, allow_owner: bool) -> Result<(Self, Value)> {
        let (login, owner) = account(cli)?;
        let repo = api(cli, &format!("/repos/{slug}"), None)?;
        ensure!(named(&repo, slug) && public(&repo), tr!("v3-source-repo"));
        let (upstream, name) = slug.split_once('/').context(tr!("v3-repo-invalid"))?;
        let mut target = Self {
            slug: format!("{login}/{name}"),
            login,
            upstream_owner: id(&repo["owner"])?,
            owner,
            parent: id(&repo)?,
            existing: None,
        };
        ensure!(
            upstream.eq_ignore_ascii_case(&target.login) == (target.upstream_owner == owner),
            tr!("v3-source-owner")
        );
        if target.upstream_owner == owner {
            ensure!(allow_owner, tr!("v3-own-repo"));
            return Ok((target, repo));
        }
        // Do not mistake a truncated list or a network failure for "no fork".
        for page in 1..=10 {
            let result = api(
                cli,
                &format!("/repos/{slug}/forks?per_page=100&page={page}"),
                None,
            )?;
            let list = result.as_array().context(tr!("v3-fork-list"))?;
            if let Some(found) = list
                .iter()
                .find(|item| item["owner"]["id"].as_u64() == Some(owner))
            {
                target.slug = found["full_name"]
                    .as_str()
                    .context(tr!("v3-fork-unknown"))?
                    .to_owned();
                let fork_id = id(found)?;
                target.existing = Some(fork_id);
                verify_fork(cli, &target.fork(fork_id), slug, &target.login, owner)?;
                return Ok((target, repo));
            }
            if list.len() < 100 {
                return Ok((target, repo));
            }
        }
        bail!(tr!("v3-many-forks"))
    }
    fn fork(&self, id: u64) -> Fork {
        Fork {
            slug: self.slug.clone(),
            id,
            owner_id: self.owner,
            parent_id: self.parent,
        }
    }
}

pub(super) struct ForkPlan {
    starters: bool,
    pub upstream: String,
    branch: String,
    commit: String,
    target: Destination,
    entries: BTreeMap<String, (String, u64)>,
}

impl ForkPlan {
    pub fn inspect(slug: &str) -> Result<Self> {
        Self::inspect_with(cli_path(), slug)
    }

    fn inspect_with(cli: &Path, slug: &str) -> Result<Self> {
        Self::inspect_target(cli, slug, false)
    }

    fn inspect_target(cli: &Path, slug: &str, allow_owner: bool) -> Result<Self> {
        catalog::validate_slug(slug)?;
        let (target, repo) = Destination::inspect(cli, slug, allow_owner)?;
        let get = |route: &str| api(cli, &format!("/repos/{slug}{route}"), None);
        let branch = repo["default_branch"]
            .as_str()
            .context(tr!("v3-branch-missing"))?;
        let latest = get(&format!("/branches/{}", branch_path(branch)))?;
        let commit = oid(&latest["commit"])?;
        catalog::validate_revision(branch, commit)?;
        ensure!(latest["name"] == branch, tr!("v3-branch-changed"));
        let tree = oid(&latest["commit"]["commit"]["tree"])?;
        let list = get(&format!("/git/trees/{tree}?recursive=1"))?;
        ensure!(list["truncated"] == false, tr!("v3-tree-limit"));
        let mut entries = BTreeMap::new();
        let mut total = 0;
        for item in list["tree"].as_array().context(tr!("v3-no-files"))? {
            let Some(file) = item["path"].as_str() else {
                continue;
            };
            let skill = allow_owner
                && slug == super::starter::UPSTREAM
                && fuzukue_v3::skills::Skill::by_path(file).is_some();
            if (!catalog::app_path(file) && !skill)
                || item["type"] != "blob"
                || !matches!(item["mode"].as_str(), Some("100644" | "100755"))
            {
                continue;
            }
            let len = item["size"]
                .as_u64()
                .filter(|n| *n <= MAX_APP as u64)
                .context(tr!("v3-app-large"))?;
            total += len;
            ensure!(
                entries.len() < catalog::MAX_APPS && total <= catalog::MAX_CATALOG as u64,
                tr!("v3-app-list")
            );
            entries.insert(file.to_owned(), (oid(item)?.to_owned(), len));
        }
        Ok(Self {
            starters: allow_owner,
            upstream: slug.to_owned(),
            branch: branch.to_owned(),
            commit: commit.to_owned(),
            target,
            entries,
        })
    }

    pub fn files(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }
    pub fn existing(&self) -> bool {
        self.target.existing.is_some()
    }
    pub fn destination(&self) -> &str {
        &self.target.slug
    }

    pub fn preview(&self, path: &str) -> Result<Selection> {
        self.preview_with(cli_path(), path)
    }
    fn preview_with(&self, cli: &Path, path: &str) -> Result<Selection> {
        let (sha, size) = self.entries.get(path).context(tr!("v3-no-selection"))?;
        let bytes = read_blob(cli, &self.upstream, sha)?;
        ensure!(bytes.len() as u64 == *size, tr!("v3-size-mismatch"));
        let source = String::from_utf8(bytes)?;
        ensure!(
            !source.trim().is_empty() && !source.contains('\0'),
            tr!("v3-source-invalid")
        );
        let origin = Origin {
            slug: self.upstream.clone(),
            branch: self.branch.clone(),
            commit: self.commit.clone(),
            file: path.to_owned(),
            digest: stamp(&source),
            fork: None,
        };
        origin.validate()?;
        Ok(Selection { origin, source })
    }

    /// Only called by the explicit confirmation button. Recheck the identity
    /// and revision because the gh login or repository could have changed.
    pub fn enable(&self, profile: &Path, selected: &Selection) -> Result<std::path::PathBuf> {
        let app = self.confirm(cli_path(), selected)?;
        app.enable(profile)
            .with_context(|| tr!("v3-fork-unsaved", repo = self.destination()))
    }
    fn confirm(&self, cli: &Path, selected: &Selection) -> Result<Selection> {
        let mut app = self.preview_with(cli, &selected.origin.file)?;
        ensure!(
            app.origin == selected.origin && app.source == selected.source,
            tr!("v3-changed-since-review")
        );
        app.origin.fork = self.confirm_target(cli)?;
        Ok(app)
    }

    // Revalidate after reading all pinned blobs, before any possible POST.
    fn confirm_target(&self, cli: &Path) -> Result<Option<Fork>> {
        let direct = self.target.upstream_owner == self.target.owner;
        let fresh = Self::inspect_target(cli, &self.upstream, self.starters)?;
        ensure!(
            self.target == fresh.target
                && self.commit == fresh.commit
                && self.branch == fresh.branch
                && self.entries == fresh.entries,
            tr!("v3-account-changed")
        );
        if direct {
            return Ok(None);
        }
        if let Some(id) = self.target.existing {
            return Ok(Some(self.target.fork(id)));
        }
        let (login, repo) = self
            .target
            .slug
            .split_once('/')
            .context(tr!("v3-fork-invalid"))?;
        let verify = || -> Result<_> {
            let created = api(
                cli,
                &format!("/repos/{}/forks", self.upstream),
                Some(json!({"name":repo,"default_branch_only":true})),
            )?;
            ensure!(
                named(&created, &self.target.slug),
                tr!("v3-fork-destination")
            );
            let fork = self.target.fork(id(&created)?);
            verify_fork(cli, &fork, &self.upstream, login, self.target.owner)?;
            Ok(Some(fork))
        };
        verify().with_context(|| tr!("v3-fork-pending", repo = self.destination()))
    }
}

/// One confirmation covers the complete set shipped with this client. It
/// never downloads replacements or opens a separate fork per application.
pub(super) struct StarterPlan(ForkPlan);

impl StarterPlan {
    pub fn inspect() -> Result<Self> {
        Self::inspect_with(cli_path())
    }

    fn inspect_with(cli: &Path) -> Result<Self> {
        ForkPlan::inspect_target(cli, super::starter::UPSTREAM, true).map(Self)
    }

    pub fn login(&self) -> &str {
        &self.0.target.login
    }

    pub fn destination(&self) -> &str {
        self.0.destination()
    }

    pub fn existing(&self) -> bool {
        self.0.existing()
    }

    pub fn owner(&self) -> bool {
        self.0.target.upstream_owner == self.0.target.owner
    }

    pub fn skills(&self) -> Result<fuzukue_v3::skills::Skills> {
        self.skills_with(cli_path())
    }

    fn skills_with(&self, cli: &Path) -> Result<fuzukue_v3::skills::Skills> {
        let mut result = fuzukue_v3::skills::Skills::new();
        for key in fuzukue_v3::skills::ALL {
            if self.0.entries.contains_key(key.path()) {
                let selection = self.0.preview_with(cli, key.path())?;
                key.validate(&selection.source)?;
                result.insert(key, selection.source);
            }
        }
        ensure!(
            result.is_empty() || result.len() == fuzukue_v3::skills::ALL.len(),
            "Incomplete app skills"
        );
        Ok(result)
    }

    pub fn confirm(&self) -> Result<Vec<Origin>> {
        self.confirm_with(cli_path())
    }

    fn confirm_with(&self, cli: &Path) -> Result<Vec<Origin>> {
        let mut origins = Vec::with_capacity(super::STARTERS.len());
        for (key, _, source) in super::STARTERS {
            let file = format!("{key}.yu");
            let app = self
                .0
                .preview_with(cli, &file)
                .with_context(|| tr!("v3-published-error", file = file))?;
            // Digest, future diffs and PR base checks all use the exact bytes.
            ensure!(
                app.source == source,
                tr!("v3-published-mismatch", file = file)
            );
            origins.push(app.origin);
        }
        let fork = self.0.confirm_target(cli)?;
        for origin in &mut origins {
            origin.fork = fork.clone();
        }
        Ok(origins)
    }
}

#[cfg(test)]
#[cfg(unix)]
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
        fs::write(&exe, include_str!("tests/mock-gh.py"))?;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700))?;
        Ok((
            temp,
            Origin {
                slug: "owner/book".into(),
                fork: None,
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

    fn writes(temp: &tempfile::TempDir) -> Result<Vec<Value>> {
        Ok(calls(temp)?
            .into_iter()
            .filter(|row| row[0] == "POST")
            .collect())
    }

    #[test]
    fn fork_confirmation_adds_a_distinct_local_copy_without_publishing_code() -> Result<()> {
        let (temp, base) = fixture("ok")?;
        let cli = temp.path().join("mock-gh");
        let plan = ForkPlan::inspect_with(&cli, &base.slug)?;
        assert_eq!(plan.files(), [base.file.clone()]);
        assert!(!plan.existing());
        assert_eq!(plan.destination(), "me/book");
        let selection = plan.preview_with(&cli, &base.file)?;
        assert_eq!(selection.origin, base);
        assert!(writes(&temp)?.is_empty());
        let forked = plan.confirm(&cli, &selection)?;
        assert_eq!(
            writes(&temp)?,
            [json!(["POST","/forks",{"name":"book","default_branch_only":true}])]
        );
        let plain = selection.enable(temp.path())?;
        let fork = forked.enable(temp.path())?;
        assert_ne!(plain, fork);
        assert_eq!(catalog::origin(temp.path(), &plain)?, Some(base));
        let origin = catalog::origin(temp.path(), &fork)?.unwrap();
        assert_eq!(origin, forked.origin);
        assert_eq!(origin.fork.as_ref().unwrap().slug, "me/book");
        let gh = Github {
            cli: &cli,
            origin: &origin,
        };
        gh.issue(TITLE, BODY)?;
        assert_eq!(writes(&temp)?[1][1], "/issues");
        fs::write(temp.path().join("mode"), "replaced")?;
        assert!(gh.issue(TITLE, BODY).is_err());
        assert_eq!(writes(&temp)?.len(), 2);
        Ok(())
    }

    #[test]
    fn renamed_fork_receives_only_the_new_branch_and_upstream_receives_draft() -> Result<()> {
        let (temp, base) = fixture("existing")?;
        let cli = temp.path().join("mock-gh");
        let plan = ForkPlan::inspect_with(&cli, &base.slug)?;
        assert!(plan.existing());
        assert_eq!(plan.destination(), "me/notes");
        let app = plan.confirm(&cli, &plan.preview_with(&cli, &base.file)?)?;
        assert!(writes(&temp)?.is_empty());
        let gh = Github {
            cli: &cli,
            origin: &app.origin,
        };
        assert_eq!(
            gh.draft(SOURCE, TITLE, BODY)?,
            "https://github.com/owner/book/pull/23"
        );
        let sent = writes(&temp)?;
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[0][1], "/repos/me/notes/git/trees");
        assert_eq!(sent[0][2]["base_tree"], "b".repeat(40));
        assert_eq!(sent[0][2]["tree"][0]["content"], SOURCE);
        assert_eq!(sent[1][1], "/repos/me/notes/git/commits");
        assert_eq!(sent[1][2]["parents"], json!([base.commit]));
        assert_eq!(sent[2][1], "/repos/me/notes/git/refs");
        let branch = sent[2][2]["ref"]
            .as_str()
            .unwrap()
            .strip_prefix("refs/heads/")
            .unwrap();
        assert!(branch.starts_with("fuzukue/app-"));
        assert_eq!(
            sent[3],
            json!(["POST","/pulls",{
                "head":format!("me:{branch}"),"head_repo":"notes","draft":true,
                "base":base.branch,"title":TITLE,"body":BODY
            }])
        );
        fs::write(temp.path().join("mode"), "other-user")?;
        assert!(gh.draft(SOURCE, TITLE, BODY).is_err());
        assert_eq!(writes(&temp)?, sent);
        Ok(())
    }

    #[test]
    fn no_fork_on_changed_login_or_parent_and_no_retry_after_uncertain_creation() -> Result<()> {
        let (temp, base) = fixture("ok")?;
        let cli = temp.path().join("mock-gh");
        let plan = ForkPlan::inspect_with(&cli, &base.slug)?;
        let app = plan.preview_with(&cli, &base.file)?;
        for mode in ["unrelated", "other-user", "advanced", "existing"] {
            fs::write(temp.path().join("mode"), mode)?;
            assert!(plan.confirm(&cli, &app).is_err(), "{mode}");
            assert!(writes(&temp)?.is_empty());
        }
        fs::write(temp.path().join("mode"), "provisioning")?;
        let Err(err) = plan.confirm(&cli, &app) else {
            panic!()
        };
        assert!(err.to_string().contains("me/book"));
        assert_eq!(writes(&temp)?.len(), 1);
        assert!(catalog::list(temp.path())?.is_empty());
        Ok(())
    }

    fn starters(mode: &str) -> Result<tempfile::TempDir> {
        let (temp, _) = fixture(mode)?;
        let files = super::super::STARTERS.map(|(key, _, source)| (format!("{key}.yu"), source));
        fs::write(temp.path().join("starters"), serde_json::to_vec(&files)?)?;
        Ok(temp)
    }

    #[test]
    fn skills_go_to_the_personal_fork_and_core_issues_go_to_fuzukue() -> Result<()> {
        use fuzukue_v3::skills::{Skill, ALL};
        let temp = starters("existing")?;
        let path = temp.path().join("starters");
        let mut files: Vec<(String, String)> = serde_json::from_slice(&fs::read(&path)?)?;
        for key in ALL {
            let name = key.path().split('/').nth(1).unwrap();
            files.push((
                key.path().into(),
                format!("---\nname: {name}\ndescription: Fixture\n---\nGuide\n"),
            ));
        }
        fs::write(&path, serde_json::to_vec(&files)?)?;
        let cli = temp.path().join("mock-gh");
        let plan = StarterPlan::inspect_with(&cli)?;
        let set = plan.skills_with(&cli)?;
        let mut origin = plan.confirm_with(&cli)?.remove(0);
        assert!(writes(&temp)?.is_empty());
        let key = Skill::Writing;
        origin.file = key.path().into();
        origin.digest = stamp(&set[&key]);
        let gh = Github {
            cli: &cli,
            origin: &origin,
        };
        let replacement = format!("{}\nAdd an example.\n", set[&key]);
        assert!(gh.draft("Invalid guide", TITLE, BODY).is_err());
        assert_eq!(
            gh.draft(&replacement, TITLE, BODY)?,
            "https://github.com/momota1029/fuzukue-apps/pull/23"
        );
        assert_eq!(
            core_issue_with(&cli, TITLE, BODY)?,
            "https://github.com/momota1029/fuzukue/issues/24"
        );
        let sent = writes(&temp)?;
        assert_eq!(sent.len(), 5);
        assert_eq!(sent[0][1], "/repos/me/notes/git/trees");
        assert_eq!(
            sent[0][2]["tree"],
            json!([{"path":key.path(),"type":"blob","mode":"100644","content":replacement}])
        );
        assert_eq!(sent[3][2]["draft"], true);
        assert_eq!(
            sent[4],
            json!(["POST","/issues",{"title":TITLE,"body":BODY}])
        );
        Ok(())
    }

    #[test]
    fn one_confirmation_links_all_bundled_apps_to_a_single_fork_or_directly() -> Result<()> {
        for (mode, login, destination) in [
            ("ok", "me", "me/fuzukue-apps"),
            ("existing", "me", "me/notes"),
            ("owner", "momota1029", "momota1029/fuzukue-apps"),
        ] {
            let temp = starters(mode)?;
            let cli = temp.path().join("mock-gh");
            let plan = StarterPlan::inspect_with(&cli)?;
            assert_eq!(plan.login(), login);
            assert_eq!(plan.destination(), destination);
            assert_eq!(plan.existing(), mode == "existing");
            assert_eq!(plan.owner(), mode == "owner");
            assert!(writes(&temp)?.is_empty());
            let origins = plan.confirm_with(&cli)?;
            assert_eq!(
                origins.iter().map(|o| o.file.as_str()).collect::<Vec<_>>(),
                ["studio.yu", "reading.yu", "book.yu", "research.yu"]
            );
            for (origin, (_, _, source)) in origins.iter().zip(super::super::STARTERS) {
                origin.validate()?;
                assert_eq!(origin.slug, "momota1029/fuzukue-apps");
                assert_eq!(origin.commit, "a".repeat(40));
                assert_eq!(origin.digest, stamp(source));
                assert_eq!(
                    origin.fork.as_ref().map(|f| f.slug.as_str()),
                    (!plan.owner()).then_some(destination)
                );
                assert_eq!(origin.fork, origins[0].fork);
            }
            if mode == "ok" {
                assert_eq!(
                    writes(&temp)?,
                    [json!(["POST","/forks",{"name":"fuzukue-apps","default_branch_only":true}])]
                );
            } else {
                assert!(writes(&temp)?.is_empty());
            }
            if plan.owner() {
                assert!(calls(&temp)?
                    .iter()
                    .all(|row| !row[1].as_str().unwrap().starts_with("/forks")));
                assert!(ForkPlan::inspect_with(&cli, destination).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn stale_starter_plan_or_one_mismatched_source_never_creates_a_fork() -> Result<()> {
        let temp = starters("ok")?;
        let cli = temp.path().join("mock-gh");
        let plan = StarterPlan::inspect_with(&cli)?;
        for mode in [
            "renamed",
            "other-user",
            "advanced",
            "replaced",
            "existing",
            "different",
        ] {
            fs::write(temp.path().join("mode"), mode)?;
            let error = plan.confirm_with(&cli).unwrap_err().to_string();
            if mode == "different" {
                assert!(error.contains("research.yu"), "{error}");
            }
            assert!(writes(&temp)?.is_empty(), "{mode}");
        }
        let temp = starters("missing")?;
        let cli = temp.path().join("mock-gh");
        assert!(StarterPlan::inspect_with(&cli)?
            .confirm_with(&cli)
            .unwrap_err()
            .to_string()
            .contains("reading.yu"));
        assert!(writes(&temp)?.is_empty());
        Ok(())
    }
}

// Finder does not normally inherit Homebrew's PATH.
pub fn cli_path() -> &'static Path {
    #[cfg(target_os = "macos")]
    for path in ["/opt/homebrew/bin/gh", "/usr/local/bin/gh"] {
        if Path::new(path).is_file() {
            return Path::new(path);
        }
    }
    Path::new("gh")
}
