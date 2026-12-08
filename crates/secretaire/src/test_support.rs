use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

pub(crate) async fn wait_for_path(path: &Path) -> anyhow::Result<()> {
    tokio::time::timeout(Duration::from_secs(8), async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.map_err(|error| anyhow::anyhow!("{}: {error}", path.display()))
}

#[path = "../../../tests/support/tex.rs"]
pub(crate) mod tex;

pub(crate) struct TestDir(tempfile::TempDir);

#[test]
fn checkout_temp_does_not_spill_fixtures_into_the_checkout_parent() -> io::Result<()> {
    let outer = TestDir::try_new()?;
    let checkout = outer.path().join("checkout");
    fs::create_dir_all(checkout.join(".git"))?;
    let temp = checkout.join("tmp");
    fs::create_dir(&temp)?;

    let fixture = TestDir::try_new_in(&temp)?;
    assert!(!fixture.path().starts_with(outer.path().canonicalize()?));

    let external_temp = outer.path().join("other");
    fs::create_dir(&external_temp)?;
    let fixture = TestDir::try_new_in(&external_temp)?;
    assert_eq!(fixture.path().parent(), Some(external_temp.canonicalize()?.as_path()));
    Ok(())
}

impl TestDir {
    pub(crate) fn new() -> Self {
        Self::try_new().expect("create isolated test directory")
    }

    pub(crate) fn try_new() -> io::Result<Self> {
        Self::try_new_in(&std::env::temp_dir())
    }

    fn try_new_in(temp: &Path) -> io::Result<Self> {
        let mut root = temp.canonicalize()?;
        // A fixture must not inherit a checkout's Git or ignore rules.
        let in_checkout = |path: &Path| path.ancestors().any(|p| p.join(".git").exists());
        if in_checkout(&root) {
            #[cfg(windows)]
            let fallback = std::env::var_os("LOCALAPPDATA")
                .map(|path| std::path::PathBuf::from(path).join("Temp"))
                .ok_or_else(|| io::Error::other("cannot locate the Windows temporary directory"))?;
            #[cfg(not(windows))]
            let fallback = Path::new("/tmp");
            root = fallback.canonicalize()?;
            if in_checkout(&root) {
                return Err(io::Error::other("set TMPDIR to a directory outside any Git checkout"));
            }
        }
        tempfile::Builder::new()
            .prefix("secretaire-test-")
            .tempdir_in(root)
            .map(Self)
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!(
                        "{error}; set TMPDIR to a writable directory outside any Git repository"
                    ),
                )
            })
    }

    pub(crate) fn pilot() -> Self {
        let dir = Self::new();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/code-pilot");
        for entry in walkdir::WalkDir::new(&fixture)
            .into_iter()
            .filter_entry(|entry| {
                !matches!(
                    entry.file_name().to_str(),
                    Some(".lake" | "lake-manifest.json")
                )
            })
        {
            let entry = entry.unwrap();
            let target = dir
                .path()
                .join(entry.path().strip_prefix(&fixture).unwrap());
            if entry.file_type().is_dir() {
                fs::create_dir_all(target).unwrap();
            } else {
                fs::copy(entry.path(), target).unwrap();
            }
        }
        dir
    }

    pub(crate) fn path(&self) -> &Path {
        self.0.path()
    }

    pub(crate) fn write(&self, path: &str, text: &str) {
        let path = self.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}
