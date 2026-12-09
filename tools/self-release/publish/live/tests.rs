use super::super::tests::{commit, fixture, git};
use super::*;
use crate::update_channel::developer::{build, job};

struct Sandbox {
    _root: tempfile::TempDir,
    repo: PathBuf,
    state: PathBuf,
    feeds: [PathBuf; 2],
    private: PathBuf,
    public: Vec<u8>,
}

impl Sandbox {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        let origin = root.path().join("origin");
        let state = root.path().join("state");
        let feeds = ["linux-feed", "windows-feed"].map(|path| root.path().join(path));
        for path in [&repo, &origin, &state, &feeds[0], &feeds[1]] {
            fs::create_dir(path).unwrap();
        }
        git(&repo, &["init", "-qb", "main"]);
        git(&origin, &["init", "-q", "--bare", "-b", "main"]);
        git(
            &repo,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        let private = root.path().join("private");
        let public = root.path().join("public");
        keygen(&private, &public).unwrap();
        let public = fs::read(public).unwrap();
        Self {
            _root: root,
            repo,
            state,
            feeds,
            private,
            public,
        }
    }

    fn promote(&self, protocol: u32) -> String {
        let revision = commit(&self.repo, protocol);
        git(&self.repo, &["push", "-q", "origin", "main"]);
        revision
    }

    fn publication<'a>(&'a self, commit: &'a str) -> LivePublication<'a> {
        LivePublication {
            repository: &self.repo,
            feeds: [&self.feeds[0], &self.feeds[1]],
            state: &self.state,
            name: "dogfood",
            commit,
            private: &self.private,
            public: &self.public,
        }
    }

    fn stages(&self, commit: &str, challenge: Option<&str>) -> [tempfile::TempDir; 2] {
        let protocol = git_protocol(&self.repo, commit).unwrap();
        let tree = build::git_tree(&self.repo, commit).unwrap();
        [LINUX_X64, WINDOWS_X64].map(|platform| {
            let stage = tempfile::tempdir_in(&self.state).unwrap();
            let package = stage.path().join("package");
            fixture(&package, commit, protocol, platform);
            if let Some(challenge) = challenge {
                job::test_receipt(&package, commit, &tree, platform, challenge).unwrap();
            }
            stage
        })
    }

    fn verify(&self, stages: [tempfile::TempDir; 2], commit: &str) -> Result<job::Candidates> {
        job::Candidates::verify(
            stages,
            commit,
            &build::git_tree(&self.repo, commit)?,
            "current",
        )
    }

    fn authorize(&self, commit: &str) -> Result<()> {
        build::verify_remote_main(&self.repo, commit)
    }

    fn heads(&self) -> [Option<Vec<u8>>; 2] {
        self.feeds
            .each_ref()
            .map(|feed| fs::read(channel_path(feed, "dogfood").unwrap()).ok())
    }
}

#[test]
fn rejects_direct_and_stale_candidates_with_matching_sha_labels() -> Result<()> {
    let env = Sandbox::new();
    let a = env.promote(1);
    assert_eq!(
        env.publication(&a).run(
            || env.verify(env.stages(&a, Some("current")), &a),
            || env.authorize(&a),
        )?,
        1
    );
    let before = env.heads();
    let b = env.promote(2);
    for (receipt, expected) in [
        (None, "Toryo build evidence"),
        (Some("previous"), "lacks provenance"),
    ] {
        let error = env
            .publication(&b)
            .run(
                || env.verify(env.stages(&b, receipt), &b),
                || env.authorize(&b),
            )
            .unwrap_err();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
        assert_eq!(env.heads(), before);
    }
    let direct = [
        "publish", "repo", "feed", "linux", "windows", "dogfood", "2", "key",
    ]
    .map(std::ffi::OsString::from);
    assert!(crate::update_channel::developer::run(&direct).is_err());

    let stages = env.stages(&b, Some("current"));
    let path = stages[1].path().join("package/manifest.json");
    let mut release: Release = read_json(&path)?;
    let artifact = release
        .artifacts
        .iter_mut()
        .find(|file| file.role == Role::Client)
        .unwrap();
    let bytes = a.as_bytes();
    artifact.size = bytes.len() as u64;
    artifact.sha256 = hash(bytes);
    fs::write(
        artifact.path(stages[1].path().join("package").as_path()),
        bytes,
    )?;
    write_json(&path, &release)?;
    let error = env
        .verify(stages, &b)
        .err()
        .context("modified manifest was accepted")?;
    assert!(error.to_string().contains("manifest does not match"));

    let stages = env.stages(&b, Some("current"));
    let package = stages[1].path().join("package");
    let mut release: Release = read_json(&package.join("manifest.json"))?;
    let artifact = release
        .artifacts
        .iter_mut()
        .find(|file| file.role == Role::Client)
        .unwrap();
    artifact.size = bytes.len() as u64;
    artifact.sha256 = hash(bytes);
    fs::write(artifact.path(&package), bytes)?;
    write_json(&package.join("manifest.json"), &release)?;
    job::test_receipt(
        &package,
        &b,
        &build::git_tree(&env.repo, &b)?,
        WINDOWS_X64,
        "current",
    )?;
    let error = env
        .verify(stages, &b)
        .err()
        .context("stale embedded revision was accepted")?;
    assert!(error.to_string().contains("embedded revision mismatch"));
    assert_eq!(env.heads(), before);
    Ok(())
}

#[test]
fn resumes_between_fixed_pointer_updates_with_sealed_release() -> Result<()> {
    let env = Sandbox::new();
    let a = env.promote(1);
    env.publication(&a).run(
        || env.verify(env.stages(&a, Some("current")), &a),
        || env.authorize(&a),
    )?;
    let a_heads = env.heads();
    let b = env.promote(2);
    let publication = env.publication(&b);
    let mut writes = 0;
    let error = publication
        .run_with(
            || env.verify(env.stages(&b, Some("current")), &b),
            || env.authorize(&b),
            |staged, path| {
                writes += 1;
                if writes == 2 {
                    bail!("interrupt between pointer replacements");
                }
                commit_write(staged, path)
            },
        )
        .unwrap_err();
    assert_eq!(error.to_string(), "interrupt between pointer replacements");
    assert_eq!(writes, 2);
    let partial = env.heads();
    assert_ne!(partial[0], a_heads[0]);
    assert_eq!(partial[1], a_heads[1]);

    let record = env.state.join("verified-publications").join(&b);
    let channel = read_channel(&env.feeds[0], "dogfood", &env.public)?;
    let (release, relative, _) = verify_at(&record, &channel)?;
    let bad_feed = env.feeds[1].join(&relative);
    let manifest = bad_feed.join("manifest.json");
    let artifact = release.artifacts[0].path(&bad_feed);
    for path in [manifest, artifact] {
        let original = fs::read(&path)?;
        let mut corrupted = original.clone();
        corrupted[0] ^= 1;
        fs::write(&path, corrupted)?;
        assert!(publication
            .run(
                || panic!("sealed candidate must be reused"),
                || env.authorize(&b)
            )
            .is_err());
        assert_eq!(env.heads(), partial);
        fs::write(path, original)?;
    }

    let seal_path = record.join("seal.json");
    let original = fs::read(&seal_path)?;
    let seal: Seal = serde_json::from_slice(&original)?;
    let mut envelope: SignedChannel = serde_json::from_str(&seal.channel)?;
    envelope.signature = STANDARD.encode([0; 64]);
    let key = parse_private(&fs::read(&env.private)?)?;
    write_json(
        &seal_path,
        &Seal::create(serde_json::to_vec(&envelope)?, &key)?,
    )?;
    assert!(publication
        .run(
            || panic!("sealed candidate must be reused"),
            || env.authorize(&b)
        )
        .is_err());
    assert_eq!(env.heads(), partial);
    fs::write(seal_path, original)?;

    let sequence = publication.run(
        || panic!("sealed candidate must be reused"),
        || env.authorize(&b),
    )?;
    assert_eq!(sequence, 2);
    assert_eq!(env.heads(), [partial[0].clone(), partial[0].clone()]);
    for root in &env.feeds {
        let head = read_channel(root, "dogfood", &env.public)?;
        assert_eq!(head.revision, b);
        assert_eq!(head.sequence, sequence);
        verify_at(root, &head)?;
    }
    assert_eq!(
        publication.run(|| panic!("already published"), || env.authorize(&b))?,
        2
    );
    Ok(())
}

#[test]
fn remote_main_moving_during_candidate_build_blocks_both_pointers() -> Result<()> {
    let env = Sandbox::new();
    let a = env.promote(1);
    env.authorize(&a)?;
    let err = env
        .publication(&a)
        .run(
            || {
                let stages = env.stages(&a, Some("current"));
                env.promote(2);
                env.verify(stages, &a)
            },
            || env.authorize(&a),
        )
        .unwrap_err();
    assert!(err.to_string().contains("does not match origin main"));
    assert_eq!(env.heads(), [None, None]);
    Ok(())
}

#[test]
fn interrupted_retry_rejects_stale_tracking_ref_and_new_main_can_reconcile() -> Result<()> {
    let env = Sandbox::new();
    let a = env.promote(1);
    env.publication(&a).run(
        || env.verify(env.stages(&a, Some("current")), &a),
        || env.authorize(&a),
    )?;
    let b = env.promote(2);
    let mut writes = 0;
    env.publication(&b).run_with(
        || env.verify(env.stages(&b, Some("current")), &b),
        || env.authorize(&b),
        |staged, path| {
            writes += 1;
            if writes == 2 { bail!("interrupted"); }
            commit_write(staged, path)
        },
    ).unwrap_err();
    let partial = env.heads();
    assert_ne!(partial[0], partial[1]);

    let c = env.promote(3);
    git(&env.repo, &["update-ref", "refs/remotes/origin/main", &b]);
    let error = env.authorize(&b).unwrap_err();
    assert!(error.to_string().contains("does not match origin main"));
    let error = env.publication(&b).run(
        || panic!("sealed candidate must be reused"),
        || env.authorize(&b),
    ).unwrap_err();
    assert!(error.to_string().contains("does not match origin main"));
    assert_eq!(env.heads(), partial);

    let sequence = env.publication(&c).run(
        || env.verify(env.stages(&c, Some("current")), &c),
        || env.authorize(&c),
    )?;
    assert_eq!(sequence, 3);
    for root in &env.feeds {
        let head = read_channel(root, "dogfood", &env.public)?;
        assert_eq!(head.revision, c);
        assert_eq!(head.sequence, sequence);
        verify_at(root, &head)?;
    }
    Ok(())
}
