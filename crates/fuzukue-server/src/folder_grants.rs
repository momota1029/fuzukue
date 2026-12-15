use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Local, TimeDelta, Utc};
use fuzukue_proto::{FolderGrant, FolderGrantExpiry, FolderGrantRead};

use crate::{desk, service::Server, store::Turn};
use fuzukue_server_protocol::EventBody;
mod history;
mod paths;
const MAX_BYTES: usize = 64 * 1024;
const DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

const GRANTS: &str = "folder-grants.json";
const AUDIT_PAGE: usize = 50;
const AUDIT_BLOCK: usize = 8192;

/// These component sequences are blocked anywhere in a read path, including below a grant.
/// Keep this list in sync with docs/folder-grants.md.
pub(crate) const SENSITIVE_PATHS: &[&str] = &[
    ".fuzukue/memos",
    ".thunderbird",
    ".config/thunderbird",
    "mail-credentials.json",
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".docker",
    ".password-store",
    ".local/share/keyrings",
    ".config/gh",
    ".config/glab",
    ".config/gcloud",
    ".config/age",
    ".config/sops",
    ".config/hub",
    ".config/fish/fish_variables",
    ".config/1password",
    ".config/rclone",
    ".codex",
    ".claude",
    ".claude.json",
    ".netrc",
    ".git-credentials",
    ".gitconfig",
    ".npmrc",
    ".pypirc",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".bash_history",
    ".zsh_history",
    ".history",
    ".sh_history",
    ".python_history",
    ".psql_history",
    ".mysql_history",
    ".lesshst",
    ".sqlite_history",
    ".wakatime.cfg",
    ".ipython/profile_default/history.sqlite",
    ".local/share/fish/fish_history",
    ".mozilla",
    ".config/mozilla",
    ".cache/mozilla",
    ".config/google-chrome",
    ".config/chromium",
    ".config/bravesoftware",
    ".config/microsoft-edge",
    ".config/vivaldi",
    ".config/opera",
    ".config/bitwarden",
    ".config/keepassxc",
    ".local/share/kwalletd",
    ".var/app/org.mozilla.firefox",
    ".var/app/com.google.chrome",
    ".var/app/org.chromium.chromium",
    "etc/shadow",
    "etc/shadow-",
    "etc/shadow.old",
    "etc/gshadow",
    "etc/gshadow-",
    "etc/gshadow.old",
    "etc/master.passwd",
    "etc/security",
    "etc/sudoers",
    "etc/sudoers.d",
    "etc/ssl/private",
    "etc/letsencrypt",
];

pub(crate) fn sensitive(path: &Path) -> bool {
    let names: Vec<_> = path
        .iter()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .collect();
    ["/proc", "/sys", "/dev", "/run/credentials"]
        .iter()
        .any(|root| path.starts_with(root))
        || SENSITIVE_PATHS.iter().any(|pattern| {
            let width = pattern.split('/').count();
            names
                .windows(width)
                .any(|window| window.iter().map(String::as_str).eq(pattern.split('/')))
        })
        || names.iter().any(|name| name.ends_with("_history"))
}

pub(crate) fn protected_aliases() -> Vec<PathBuf> {
    let mut roots = vec![PathBuf::from("/")];
    roots.extend(std::env::var_os("HOME").map(PathBuf::from));

    let config = fuzukue_proto::compat::config_home();
    roots
        .into_iter()
        .flat_map(|root| {
            SENSITIVE_PATHS
                .iter()
                .filter_map(move |suffix| root.join(suffix).canonicalize().ok())
        })
        .chain(config.into_iter().flat_map(|root| {
            SENSITIVE_PATHS
                .iter()
                .filter_map(move |suffix| {
                    let relative = suffix.strip_prefix(".config/")?;
                    let path = root.join(relative);
                    Some(
                        [Some(path.clone()), path.canonicalize().ok()]
                            .into_iter()
                            .flatten(),
                    )
                })
                .flatten()
        }))
        .collect()
}

pub(crate) struct Store {
    dir: PathBuf,
    grants: Vec<FolderGrant>,
    // A process restart ends every running turn.
    turns: HashMap<String, i64>,
    load_error: Option<String>,
}

impl Store {
    pub fn load(dir: &Path) -> Self {
        let mut store = Self {
            dir: dir.into(),
            grants: Vec::new(),
            turns: HashMap::new(),
            load_error: None,
        };
        match fs::read(dir.join(GRANTS)) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(grants) => store.grants = grants,
                Err(error) => store.load_error = Some(error.to_string()),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => store.load_error = Some(error.to_string()),
        }
        store
    }

    fn save(&mut self, grants: Vec<FolderGrant>) -> Result<()> {
        ensure!(
            self.load_error.is_none(),
            "Could not load saved folder grants"
        );
        let durable: Vec<_> = grants
            .iter()
            .filter(|grant| grant.expiry != FolderGrantExpiry::ThisTurn)
            .collect();
        fs::create_dir_all(&self.dir)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
        serde_json::to_writer(file.as_file_mut(), &durable)?;
        crate::durable::persist(file, self.dir.join(GRANTS))?;
        self.turns
            .retain(|id, _| grants.iter().any(|grant| &grant.id == id));
        self.grants = grants;
        Ok(())
    }

    pub fn active<'a>(
        &'a self,
        session: &'a str,
        now: i64,
        turn: Option<i64>,
    ) -> impl Iterator<Item = &'a FolderGrant> {
        self.grants.iter().filter(move |grant| {
            grant.session == session
                && grant.expires_at.is_none_or(|expiry| now < expiry)
                && (grant.expiry != FolderGrantExpiry::ThisTurn
                    || turn.is_some_and(|turn| self.turns.get(&grant.id) == Some(&turn)))
        })
    }

    pub fn add(
        &mut self,
        session: String,
        path: String,
        expiry: FolderGrantExpiry,
        turn: Option<i64>,
        granted_by: &str,
    ) -> Result<FolderGrant> {
        let now = Utc::now();
        ensure!(
            expiry != FolderGrantExpiry::ThisTurn || turn.is_some(),
            "There is no active turn"
        );
        let expires_at = match expiry {
            FolderGrantExpiry::OneHour => Some((now + TimeDelta::hours(1)).timestamp_millis()),
            FolderGrantExpiry::Today => Some(end_of_today(now)?),
            _ => None,
        };
        let grant = FolderGrant {
            id: format!("{:032x}", rand::random::<u128>()),
            session,
            path,
            expiry,
            expires_at,
            granted_by: granted_by.into(),
        };
        let mut grants = self.grants.clone();
        // Completed turns cannot be reused. Retire them before applying the
        // per-thread limit, including when a previous turn was cancelled.
        grants.retain(|item| {
            item.expires_at.is_none_or(|expiry| now.timestamp_millis() < expiry)
                && (item.session != grant.session
                    || item.expiry != FolderGrantExpiry::ThisTurn
                    || turn.is_none_or(|cursor| self.turns.get(&item.id) == Some(&cursor)))
        });
        ensure!(
            grants
                .iter()
                .filter(|item| item.session == grant.session)
                .count()
                < 100,
            "Too many folder grants for this thread"
        );
        grants.push(grant.clone());
        self.save(grants)?;
        if expiry == FolderGrantExpiry::ThisTurn {
            self.turns.insert(grant.id.clone(), turn.unwrap());
        }
        Ok(grant)
    }

    pub fn revoke(&mut self, session: &str, id: &str) -> Result<()> {
        ensure!(
            self.grants
                .iter()
                .any(|grant| grant.session == session && grant.id == id),
            "Folder grant not found"
        );
        self.save(
            self.grants
                .iter()
                .filter(|grant| grant.session != session || grant.id != id)
                .cloned()
                .collect(),
        )
    }

    pub fn end_turn(&mut self, session: &str) -> bool {
        let before = self.grants.len();
        self.grants.retain(|grant| {
            grant.session != session || grant.expiry != FolderGrantExpiry::ThisTurn
        });
        self.turns
            .retain(|id, _| self.grants.iter().any(|grant| &grant.id == id));
        before != self.grants.len()
    }

    pub fn end_thread(&mut self, session: &str, trash: bool) -> Result<()> {
        let keep = |grant: &FolderGrant| {
            grant.session != session || !trash && grant.expiry != FolderGrantExpiry::UntilThreadEnds
        };
        if self.grants.iter().any(|grant| !keep(grant)) {
            self.save(
                self.grants
                    .iter()
                    .filter(|grant| keep(grant))
                    .cloned()
                    .collect(),
            )?;
        }
        self.end_turn(session);
        Ok(())
    }

    fn audit_path(&self, session: &str) -> PathBuf {
        use sha2::{Digest, Sha256};
        let name = format!("{:x}", Sha256::digest(session.as_bytes()));
        // Session IDs are normally short; use a directory per workspace and one file per thread.
        self.dir.join("folder-grant-audit").join(name)
    }

    pub fn record(&self, session: &str, grant: &FolderGrant, path: &Path, now: i64) -> Result<()> {
        let path_text = path.to_str().context("Folder grant paths must be UTF-8")?;
        let entry = FolderGrantRead {
            session: session.into(),
            grant_id: grant.id.clone(),
            path: path_text.into(),
            time: now,
        };
        let audit = self.audit_path(session);
        let parent = audit.parent().unwrap();
        crate::durable::create_dir_all(parent)?;
        let mut file = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&audit)?;
        let empty = file.metadata()?.len() == 0;
        let mut bytes = serde_json::to_vec(&entry)?;
        bytes.push(b'\n');
        file.write_all(&bytes)?;
        file.sync_data()?;
        if empty {
            crate::durable::sync_dir(parent)?;
        }
        Ok(())
    }

    pub fn audit(
        &self,
        session: &str,
        before: Option<u64>,
    ) -> Result<(Vec<FolderGrantRead>, Option<u64>)> {
        use std::io::Read as _;

        let mut file = match File::open(self.audit_path(session)) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok((vec![], None))
            }
            Err(error) => return Err(error.into()),
        };
        let end = file.metadata()?.len();
        let before = before.unwrap_or(end).min(end);
        if before == 0 {
            return Ok((vec![], None));
        }
        // Find a whole-line starting point for at most one page of newest entries.
        let mut start = before - 1;
        let mut newlines = 0;
        let mut buffer = [0; AUDIT_BLOCK];
        'blocks: while start > 0 {
            let offset = start.saturating_sub(AUDIT_BLOCK as u64);
            let bytes = &mut buffer[..(start - offset) as usize];
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(bytes)?;
            for (index, byte) in bytes.iter().enumerate().rev() {
                newlines += usize::from(*byte == b'\n');
                if newlines == AUDIT_PAGE {
                    start = offset + index as u64 + 1;
                    break 'blocks;
                }
            }
            start = offset;
        }
        file.seek(SeekFrom::Start(start))?;
        let mut page = VecDeque::new();
        for line in BufReader::new(file.take(before - start))
            .split(b'\n')
            .take(AUDIT_PAGE)
        {
            match serde_json::from_slice::<FolderGrantRead>(&line?) {
                Ok(entry) => page.push_front(entry),
                Err(error) if before == end => return Err(error.into()),
                // A caller-supplied cursor can end inside a line.
                Err(_) => anyhow::bail!("Invalid folder audit cursor"),
            }
        }
        Ok((page.into(), (start > 0).then_some(start)))
    }
}

fn end_of_today(now: DateTime<Utc>) -> Result<i64> {
    let date = now.with_timezone(&Local).date_naive();
    let tomorrow = date
        .succ_opt()
        .context("Could not calculate the end of today")?;
    // Some time zones skip or repeat midnight. Use the first local minute of tomorrow.
    let midnight = tomorrow.and_hms_opt(0, 0, 0).unwrap();
    (0..(48 * 60))
        .find_map(|minute| {
            (midnight + TimeDelta::minutes(minute))
                .and_local_timezone(Local)
                .earliest()
        })
        .map(|at| at.timestamp_millis())
        .context("Could not calculate the end of today")
}

pub(crate) fn absolute(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute() && !path.components().any(|part| part == Component::ParentDir),
        "Supply an absolute folder path without parent-directory components"
    );
    Ok(())
}

pub(crate) fn canonical_folder(path: &Path, protected: &[PathBuf]) -> Result<String> {
    absolute(path)?;
    check_folder_policy(path, protected)?;
    ensure!(
        paths::open(path)?.metadata()?.is_dir(),
        "Expected a directory without symlinks"
    );
    let folder = path.canonicalize().context("Could not resolve folder")?;
    check_folder_policy(&folder, protected)?;
    ensure!(folder.is_dir(), "Supply a directory");
    let folder = folder
        .into_os_string()
        .into_string()
        .map_err(|_| anyhow::anyhow!("Folder grant paths must be UTF-8"))?;
    ensure!(
        !folder.chars().any(char::is_control),
        "Folder grant paths cannot contain control characters"
    );
    Ok(folder)
}

fn check_folder_policy(path: &Path, protected: &[PathBuf]) -> Result<()> {
    ensure!(
        !sensitive(path)
            && !path
                .iter()
                .any(|name| paths::secret(name.as_encoded_bytes()))
            && !protected.iter().any(|root| path.starts_with(root))
            && !path.iter().any(|name| name.eq_ignore_ascii_case(".git")),
        "Access denied to a protected folder"
    );
    Ok(())
}

impl Store {
    pub fn protected(&self) -> Vec<PathBuf> {
        let mut paths = vec![self.dir.clone()];
        for base in fuzukue_proto::compat::config_home()
            .into_iter()
            .chain([fuzukue_proto::compat::state_home()])
        {
            paths.extend(
                ["fuzukue", "fuzukue-v2", fuzukue_proto::compat::LEGACY_APP_DIR].map(|name| base.join(name)),
            );
        }
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            paths.extend(
                [
                    ".config/fuzukue",
                    ".local/state/fuzukue",
                    ".local/state/fuzukue-v2",
                    ".fuzukue",
                    ".fuzukue-dev",
                    ".thunderbird",
                    "Library/Thunderbird",
                ]
                .map(|name| home.join(name)),
            );
        }
        if let Some(config) = crate::mail::config_path() {
            paths.push(config.with_file_name("mail-credentials.json"));
            paths.push(config);
        }
        let aliases: Vec<_> = paths
            .iter()
            .filter_map(|path| path.canonicalize().ok())
            .collect();
        paths.extend(aliases);
        paths.extend(protected_aliases());
        paths
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::os::unix::fs::symlink;

    #[test]
    fn grant_expiry_revocation_and_audit_survive_the_expected_boundaries() -> Result<()> {
        use FolderGrantExpiry::*;
        let tmp = tempfile::tempdir()?;
        let mut store = Store::load(tmp.path());
        let turn = 123;
        assert!(store
            .add("a".into(), "/example".into(), ThisTurn, None, "fixture")
            .is_err());
        let once = store.add(
            "a".into(),
            "/example".into(),
            ThisTurn,
            Some(turn),
            "fixture",
        )?;
        let hour = store.add("a".into(), "/example".into(), OneHour, None, "fixture")?;
        let day = store.add("a".into(), "/example".into(), Today, None, "fixture")?;
        let until = store.add(
            "a".into(),
            "/example".into(),
            UntilThreadEnds,
            None,
            "fixture",
        )?;
        let forever = store.add("a".into(), "/example".into(), NoExpiry, None, "fixture")?;
        let now = Utc::now().timestamp_millis();
        let visible = |store: &Store, now, turn| {
            store
                .active("a", now, turn)
                .map(|grant| grant.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(visible(&store, now, Some(turn)).len(), 5);
        assert!(!visible(&store, now, Some(turn + 1)).contains(&once.id));
        for grant in [&hour, &day] {
            let at = grant.expires_at.unwrap();
            assert!(visible(&store, at - 1, None).contains(&grant.id));
            assert!(!visible(&store, at, None).contains(&grant.id));
        }
        for time in 0..(AUDIT_PAGE * 2 + 5) as i64 {
            store.record("a", &forever, Path::new("/example/notes"), time)?;
        }
        assert!(store.audit("b", None)?.0.is_empty());
        let (latest, cursor) = store.audit("a", None)?;
        assert_eq!(latest.len(), AUDIT_PAGE);
        assert_eq!(latest[0].time, (AUDIT_PAGE * 2 + 4) as i64);
        let (older, cursor) = store.audit("a", cursor)?;
        let (oldest, cursor) = store.audit("a", cursor)?;
        assert_eq!(older.len(), AUDIT_PAGE);
        assert_eq!(oldest.len(), 5);
        assert_eq!(oldest.last().unwrap().time, 0);
        assert_eq!(cursor, None);

        assert!(store.end_turn("a"));
        assert!(!visible(&store, now, Some(turn)).contains(&once.id));
        store.end_thread("a", false)?;
        assert!(!visible(&store, now, None).contains(&until.id));
        assert!(store.revoke("b", &forever.id).is_err());
        let mut store = Store::load(tmp.path());
        assert!(visible(&store, now, None).contains(&forever.id));
        assert_eq!(store.audit("a", None)?.0, latest);
        store.revoke("a", &forever.id)?;
        assert!(!visible(&Store::load(tmp.path()), now, None).contains(&forever.id));
        Ok(())
    }

    #[tokio::test]
    async fn folder_grant_path_policy_and_thread_isolation() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let workspace = root.join("work");
        let outside = root.join("outside");
        let second = root.join("outside-other");
        let state = root.join("server");
        for path in [&workspace, &outside, &second, &state] {
            fs::create_dir(path)?;
        }
        fs::write(outside.join("notes"), "permitted")?;
        fs::write(second.join("notes"), "outside")?;
        fs::write(state.join("tokens"), "private")?;
        symlink(second.join("notes"), outside.join("escape"))?;
        symlink(state.join("tokens"), outside.join("state-alias"))?;
        symlink(outside.join("notes"), outside.join("internal-alias"))?;
        fs::hard_link(state.join("tokens"), outside.join("hardlink"))?;
        for protected in SENSITIVE_PATHS {
            assert!(
                sensitive(&outside.join(protected).join("token")),
                "{protected}"
            );
        }
        for protected in [
            ".ssh",
            ".gnupg",
            ".aws",
            ".config/gh",
            ".mozilla",
            ".local/share/fish/fish_history",
            "etc/shadow",
        ] {
            let file = outside.join(protected).join("token");
            fs::create_dir_all(file.parent().unwrap())?;
            fs::write(file, "credential")?;
        }

        let mut store = Store::load(&state);
        let protected = store.protected();
        assert!(canonical_folder(&state, &protected).is_err());
        assert!(canonical_folder(&outside.join(".ssh"), &protected).is_err());
        let grant = store.add(
            "a".into(),
            canonical_folder(&outside, &protected)?,
            FolderGrantExpiry::UntilThreadEnds,
            None,
            "fixture",
        )?;
        let read = |store: &Store, path: &Path, thread: &str| {
            store.inspect(thread, 1, &grant.id, path, None, false)
        };
        let notes = outside.join("notes");
        assert_eq!(read(&store, &notes, "a")?["text"], "permitted");
        assert!(read(&store, &notes, "b").is_err());
        for path in [
            "../outside-other/notes",
            "escape",
            "state-alias",
            "internal-alias",
            "hardlink",
            ".ssh/token",
            ".gnupg/token",
            ".aws/token",
            ".config/gh/token",
            ".mozilla/token",
            "etc/shadow/token",
        ] {
            assert!(read(&store, &outside.join(path), "a").is_err(), "{path}");
        }
        assert_eq!(store.audit("a", None)?.0.len(), 1);
        assert_eq!(
            store.inspect("a", 1, &grant.id, &outside, Some("permitted"), true)?["entries"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        store.end_thread("a", false)?;
        assert!(read(&store, &notes, "a").is_err());
        Ok(())
    }
}

pub(crate) fn definitions() -> Vec<Value> {
    vec![json!({
        "name":"folder_grants",
        "description":"Read server-local folders outside the desk using explicit user approval. Request an absolute directory and expiry, then supply grant_id and absolute path for read, list or search (literal query). git_show takes an absolute repository, rev, and optional repository-relative path. List grants and audit history with status. Revoke by grant_id. Never use a grant for writes.",
        "inputSchema":{"type":"object","additionalProperties":false,"required":["action"],"properties":{
            "action":{"type":"string","enum":["request","status","list","read","search","git_show","revoke"]},
            "expiry":{"type":"string","enum":["this_turn","one_hour","today","until_thread_ends","no_expiry"]},
            "grant_id":{"type":"string"},"path":{"type":"string"},"audit_before":{"type":"integer","minimum":0},
            "query":{"type":"string"},"repository":{"type":"string"},"rev":{"type":"string"}
        }},
        "annotations":{"readOnlyHint":false,"openWorldHint":false}
    })]
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    action: String,
    path: Option<String>,
    grant_id: Option<String>,
    expiry: Option<FolderGrantExpiry>,
    audit_before: Option<u64>,
    query: Option<String>,
    repository: Option<PathBuf>,
    rev: Option<String>,
}

pub(crate) async fn call(server: &Server, turn: Option<&Turn>, args: Value) -> Result<Value> {
    let turn = turn
        .filter(|turn| turn.source() == "user")
        .context("Expected a user turn")?;
    let args: Args = serde_json::from_value(args)?;
    let session = &turn.thread_id;
    let lock = || {
        let store = server
            .grants
            .lock()
            .map_err(|_| anyhow::anyhow!("Folder grants unavailable"))?;
        ensure!(
            server.store.desk_turn_active(turn)?,
            "Thread is archived or turn has ended"
        );
        Ok::<_, anyhow::Error>(store)
    };
    let id = || args.grant_id.as_deref().context("Supply grant_id");
    let path = || args.path.as_deref().map(Path::new).context("Supply path");
    match args.action.as_str() {
        "request" => {
            let folder = canonical_folder(path()?, &lock()?.protected())?;
            let expiry = args.expiry.unwrap_or(FolderGrantExpiry::ThisTurn);
            let prompt_id = format!("folder-access-{:032x}", rand::random::<u128>());
            let text = format!(
                "Allow read-only access to {folder} in this conversation? Duration: {}",
                serde_json::to_value(expiry)?
            );
            // Every grant requires an explicit decision, even in AllowAll.
            let event = EventBody::Approval {
                prompt_id: prompt_id.clone(),
                text,
            };
            ensure!(
                matches!(
                    desk::ask(server, turn, &prompt_id, event).await?,
                    Some(EventBody::ApprovalDecided { approved: true, .. })
                ),
                "Folder access declined"
            );
            let mut store = lock()?;
            ensure!(
                canonical_folder(path()?, &store.protected())? == folder,
                "Folder changed during approval"
            );
            Ok(serde_json::to_value(store.add(
                session.clone(),
                folder,
                expiry,
                Some(turn.cursor),
                "desk user",
            )?)?)
        }
        "status" | "list" if args.grant_id.is_none() => {
            let store = lock()?;
            let active = store
                .active(session, Utc::now().timestamp_millis(), Some(turn.cursor))
                .collect::<Vec<_>>();
            let (audit, before) = store.audit(session, args.audit_before)?;
            Ok(json!({"grants":active,"audit":audit,"audit_before":before}))
        }
        "revoke" => {
            lock()?.revoke(session, id()?)?;
            Ok(json!({"revoked":true}))
        }
        "read" | "list" | "search" => {
            let query = if args.action == "search" {
                Some(
                    args.query
                        .as_deref()
                        .filter(|q| !q.is_empty())
                        .context("Supply query")?,
                )
            } else {
                None
            };
            lock()?.inspect(
                session,
                turn.cursor,
                id()?,
                path()?,
                query,
                args.action != "read",
            )
        }
        "git_show" => {
            let repo = args.repository.context("Supply repository")?;
            let grant_id = id()?;
            let rev = args.rev.context("Supply rev")?;
            {
                let store = lock()?;
                let grant = store.authorize(session, turn.cursor, grant_id, &repo)?;
                store.record(session, grant, &repo, Utc::now().timestamp_millis())?;
                if let Some(name) = &args.path {
                    let relative = Path::new(name);
                    ensure!(
                        !name.is_empty()
                            && relative
                                .components()
                                .all(|p| matches!(p, Component::Normal(_))),
                        "Supply a repository-relative path"
                    );
                    let file = repo.join(relative);
                    store.authorize(session, turn.cursor, grant_id, &file)?;
                    paths::media(&file)?;
                    store.record(session, grant, &file, Utc::now().timestamp_millis())?;
                }
            }
            let source = repo.clone();
            let snapshot =
                tokio::task::spawn_blocking(move || history::snapshot_metadata(&source)).await??;
            let result = history::show(
                snapshot,
                history::Args {
                    rev,
                    path: args.path,
                },
            )
            .await?;
            lock()?.authorize(session, turn.cursor, grant_id, &repo)?;
            Ok(result)
        }
        _ => anyhow::bail!("Invalid folder action"),
    }
}

impl Store {
    fn authorize<'a>(&'a self, session: &'a str, cursor: i64, id: &str, path: &Path) -> Result<&'a FolderGrant> {
        absolute(path)?;
        let grant = self
            .active(session, Utc::now().timestamp_millis(), Some(cursor))
            .find(|g| g.id == id && path.starts_with(&g.path))
            .context("No active grant for this path")?;
        check_folder_policy(path, &self.protected())?;
        Ok(grant)
    }

    fn inspect(
        &self,
        session: &str,
        cursor: i64,
        id: &str,
        path: &Path,
        query: Option<&str>,
        directory: bool,
    ) -> Result<Value> {
        use std::io::Read;
        let grant = self.authorize(session, cursor, id, path)?;
        let protected = self.protected();
        let deadline = std::time::Instant::now() + DEADLINE;
        let mut todo = vec![path.to_owned()];
        let mut entries = Vec::new();
        let mut budget = 4096;
        while let Some(current) = todo.pop() {
            ensure!(
                std::time::Instant::now() < deadline,
                "Folder inspection timed out"
            );
            let now = Utc::now().timestamp_millis();
            ensure!(grant.expires_at.is_none_or(|t| now < t), "Grant expired");
            let file = paths::open(&current)?;
            if !directory || !file.metadata()?.is_dir() {
                paths::regular(&file)?;
                paths::media(&current)?;
                self.record(session, grant, &current, now)?;
                let mut bytes = Vec::new();
                file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)?;
                if let Some(query) = query {
                    if paths::text(&bytes).is_ok_and(|text| text.contains(query)) {
                        entries.push(current);
                    }
                } else {
                    ensure!(!directory, "Expected a directory");
                    ensure!(bytes.len() <= MAX_BYTES, "File exceeds 64 KiB");
                    return Ok(json!({"text":paths::text(&bytes)?}));
                }
            } else {
                self.record(session, grant, &current, now)?;
                for entry in rustix::fs::Dir::read_from(&file)? {
                    let entry = entry?;
                    let Ok(name) = entry.file_name().to_str() else {
                        continue;
                    };
                    if matches!(name, "." | "..") {
                        continue;
                    }
                    if budget == 0 {
                        return Ok(json!({"entries":entries,"truncated":true}));
                    }
                    budget -= 1;
                    let child = current.join(name);
                    if check_folder_policy(&child, &protected).is_err() {
                        continue;
                    }
                    let Ok(fd) = paths::open(&child) else {
                        continue;
                    };
                    if !fd.metadata()?.is_dir()
                        && (paths::regular(&fd).is_err() || paths::media(&child).is_err())
                    {
                        continue;
                    }
                    if query.is_some() {
                        todo.push(child)
                    } else {
                        entries.push(child)
                    }
                }
            }
            if entries.len() >= 200 {
                entries.truncate(200);
                return Ok(json!({"entries":entries,"truncated":true}));
            }
        }
        Ok(json!({"entries":entries,"truncated":false}))
    }
}
