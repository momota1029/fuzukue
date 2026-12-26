use super::super::{native, tests::repo};
use super::*;
use std::fs;

const ID: &str = "0123456789abcdef0123456789abcdef";

fn edit(root: &Path, value: &str) -> Result<Workspace> {
    let mut job = Workspace::new_topic(root, ID)?;
    let copy = job.fork(0)?;
    fs::write(copy.join("code"), value)?;
    job.collect(0)?;
    Ok(job)
}

fn head(root: &Path) -> Result<String> {
    topic_head(root, ID)?.context("topic was not persisted")
}

#[test]
fn topic_persists_across_jobs_and_ignores_the_parent_checkout() -> Result<()> {
    let dir = repo()?;
    let root = &dir.path().canonicalize()?;
    let source = identify(root)?;
    let code = root.join("code");
    let original = fs::read(&code)?;
    fs::write(&code, "private staged content")?;
    run(git(root).args(["add", "code"]))?;
    fs::write(&code, "local work")?;
    fs::write(root.join("mine"), "private")?;
    let index = fs::read(root.join(".git/index"))?;
    assert_eq!(topic_head(root, ID)?, None);
    let mut first = Workspace::new_topic(root, ID)?;
    let work = first.fork(0)?;
    assert_eq!(fs::read(work.join("code"))?, original);
    assert!(!work.join("mine").exists());
    fs::write(work.join("code"), "first")?;
    first.collect(0)?;
    first.apply()?;
    let saved = head(root)?;
    drop(first);
    let mut second = Workspace::new_topic(root, ID)?;
    let work = second.fork(0)?;
    assert_eq!(fs::read_to_string(work.join("code"))?, "first");
    fs::write(work.join("other"), "second")?;
    second.collect(0)?;
    second.apply()?;
    let tip = head(root)?;
    assert_eq!(
        run(git(root).args(["rev-parse", &format!("{tip}^")]))?,
        saved
    );
    assert_eq!(
        run(git(root).args(["show", &format!("{tip}:code")]))?,
        "first"
    );
    assert_eq!(
        run(git(root).args(["show", &format!("{tip}:other")]))?,
        "second"
    );
    assert!(integrate_topic(root, ID, &saved).is_err());
    assert!(integrate_topic(root, ID, &tip).is_err());
    assert_eq!(identify(root)?, source);
    assert_eq!(fs::read_to_string(code)?, "local work");
    assert_eq!(fs::read_to_string(root.join("other"))?, "stay\n");
    assert_eq!(fs::read(root.join(".git/index"))?, index);
    assert!(!root.join(".git/FETCH_HEAD").exists());
    assert!(!root.join(".git/shallow").exists());
    Ok(())
}

#[test]
fn import_merges_advanced_parent_once_without_staging_or_committing() -> Result<()> {
    let dir = repo()?;
    let root = &dir.path().canonicalize()?;
    let code = root.join("code");
    let original = fs::read_to_string(&code)?;
    let job = edit(root, &original.replace("zero", "topic"))?;
    fs::write(&code, original.replace("four", "parent"))?;
    run(git(root).args(["commit", "-qam", "advance parent"]))?;
    job.apply()?;
    let expected = head(root)?;
    let source = identify(root)?;
    fs::write(root.join("other"), "unrelated")?;
    run(git(root).args(["add", "other"]))?;
    let index = fs::read(root.join(".git/index"))?;
    assert!(integrate_topic(root, ID, &expected)?.contains("code"));
    assert_eq!(
        fs::read_to_string(&code)?,
        "topic\none\ntwo\nthree\nparent\n"
    );
    assert!(integrate_topic(root, ID, &expected)?.is_empty());
    assert_eq!(fs::read(root.join(".git/index"))?, index);
    assert_eq!(identify(root)?, source);
    assert_eq!(fs::read_to_string(root.join("other"))?, "unrelated");
    Ok(())
}

#[test]
fn import_after_a_squash_uses_only_the_new_changes() -> Result<()> {
    let dir = repo()?;
    let root = dir.path();
    let mut first = Workspace::new_topic(root, ID)?;
    let copy = first.fork(0)?;
    fs::write(copy.join("code"), "one")?;
    fs::write(copy.join("added"), [0, 255, 3])?;
    fs::remove_file(copy.join("other"))?;
    first.collect(0)?;
    first.apply()?;
    let saved = head(root)?;
    integrate_topic(root, ID, &saved)?;
    assert!(integrate_topic(root, ID, &saved)?.is_empty());
    run(git(root).args(["add", "--all"]))?;
    run(git(root).args(["commit", "-qm", "squashed import"]))?;
    assert!(integrate_topic(root, ID, &saved)?.is_empty());
    edit(root, "two")?.apply()?;
    assert!(integrate_topic(root, ID, &head(root)?)?.contains("code"));
    assert_eq!(fs::read_to_string(root.join("code"))?, "two");
    assert_eq!(fs::read(root.join("added"))?, [0, 255, 3]);
    assert!(!root.join("other").exists());
    Ok(())
}

#[test]
fn protect_external_refs_checked_out_topics_and_racing_publishers() -> Result<()> {
    let dir = repo()?;
    let root = dir.path();
    for bad in ["", "ab", "0123456789abcdef0123456789abcde/"] {
        assert!(Workspace::new_topic(root, bad).is_err());
    }
    let a = edit(root, "A")?;
    let b = edit(root, "B")?;
    a.apply()?;
    let saved = head(root)?;
    assert!(b.apply().is_err());
    assert_eq!(head(root)?, saved);
    let job = edit(root, "C")?;
    let branch = format!("fuzukue/team-{ID}");
    let other = tempfile::tempdir()?;
    let work = other.path().join("checkout");
    run(git(root).args(["worktree", "add", "-q", native(&work)?, &branch]))?;
    assert!(job.apply().is_err());
    assert!(Workspace::new_topic(root, ID).is_err());
    assert!(integrate_topic(root, ID, &saved).is_err());
    assert_eq!(fs::read_to_string(work.join("code"))?, "A");
    run(git(root).args(["worktree", "remove", native(&work)?]))?;
    run(git(root).args(["update-ref", &format!("refs/heads/{branch}"), "HEAD"]))?;
    assert!(job.apply().is_err());
    assert!(topic_head(root, ID).is_err());
    assert!(integrate_topic(root, ID, &saved).is_err());
    assert!(Workspace::new_topic(root, ID).is_err());
    Ok(())
}

#[test]
fn conflicting_parent_and_unmanaged_branches_are_never_overwritten() -> Result<()> {
    let dir = repo()?;
    let root = dir.path();
    let foreign = "abcdef0123456789abcdef0123456789";
    run(git(root).args(["branch", &format!("fuzukue/team-{foreign}")]))?;
    assert!(Workspace::new_topic(root, foreign).is_err());
    let mut job = Workspace::new_topic(root, ID)?;
    let work = job.fork(0)?;
    fs::write(work.join("code"), "topic\n")?;
    fs::write(work.join("extra"), "should not appear")?;
    job.collect(0)?;
    job.apply()?;
    let saved = head(root)?;
    fs::write(root.join("code"), "parent\n")?;
    run(git(root).args(["commit", "-qam", "overlap"]))?;
    assert!(integrate_topic(root, ID, &saved).is_err());
    assert_eq!(fs::read_to_string(root.join("code"))?, "parent\n");
    assert!(!root.join("extra").exists());
    run(git(root).args(["checkout", "-qb", "different-parent"]))?;
    assert!(Workspace::new_topic(root, ID).is_err());
    assert!(integrate_topic(root, ID, &saved).is_err());
    Ok(())
}
