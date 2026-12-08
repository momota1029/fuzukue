//! Development commands for building and signing a release from a repository checkout.

use super::*;

mod build;
mod job;
mod publish;
#[cfg(all(test, windows))]
pub(crate) use publish::bundle_windows_updater;
#[cfg(windows)]
mod windows_job;

pub fn run(args: &[std::ffi::OsString]) -> Result<()> {
    // Archived packagers can still pass their original subcommand prefix.
    let args = if args.first().is_some_and(|arg| arg == "update") { &args[1..] } else { args };
    let Some((op, args)) = args.split_first() else { bail!("{USAGE}") };
    let path = |index: usize| Path::new(&args[index]);
    let string = |index: usize| args[index].to_str().context("argument must be UTF-8");
    match (op.to_str(), args.len()) {
        (Some("feed-layout"), 0) => {
            println!("native-v1");
            Ok(())
        }
        (Some("resolve"), 1) => build::resolve(path(0), None),
        (Some("resolve"), 2) => build::resolve(path(0), Some(string(1)?)),
        (Some("build"), 1) => build::build(path(0), None),
        (Some("build"), 2) => build::build(path(0), Some(string(1)?)),
        #[cfg(windows)]
        (Some("windows-build"), 3) => windows_job::build(path(0), path(1), string(2)?, false),
        #[cfg(windows)]
        (Some("windows-build"), 4) if args[3] == "--coordinated" => {
            windows_job::build(path(0), path(1), string(2)?, true)
        }
        (Some("keygen"), 2) => publish::keygen(path(0), path(1)),
        (Some("package"), 4) => publish::package(path(0), string(1)?, path(2), path(3)),
        (Some("publish"), 7) => publish::publish(
            path(0), path(1), path(2), path(3), string(4)?, string(5)?.parse()?, path(6),
        ),
        _ => bail!("{USAGE}"),
    }
}

const USAGE: &str = "usage: fuzukue-release <command>
  resolve CONFIG [SHA]
  build CONFIG [SELECTED_COMMIT]
  windows-build ROOT REPOSITORY REVISION (Windows)
  keygen PRIVATE PUBLIC
  package SOURCE REVISION BIN OUTPUT
  publish REPOSITORY FEED LINUX_PACKAGE WINDOWS_PACKAGE CHANNEL SEQUENCE PRIVATE";
