fn main() -> anyhow::Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--build-id")) {
        println!("{}", env!("FUZUKUE_CLIENT_BUILD_ID"));
        return Ok(());
    }
    #[cfg(windows)]
    return fuzukue_server::remote_enrollment::dev::command(std::env::args_os().skip(1).collect());
    #[cfg(not(windows))]
    anyhow::bail!("The Dev relay requires Windows x64")
}
