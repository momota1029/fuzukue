fn main() -> anyhow::Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--build-id")) {
        if cfg!(all(windows, target_arch = "x86_64", feature = "dev-relay"))
            && std::env::args_os().nth(2).as_deref() == Some(std::ffi::OsStr::new("--dev-update"))
        {
            println!("{} dev-client-v1", env!("FUZUKUE_CLIENT_BUILD_ID"));
        } else if cfg!(all(windows, target_arch = "x86_64", feature = "dev-relay"))
            && std::env::args_os().nth(2).as_deref() == Some(std::ffi::OsStr::new("--dev-head"))
        {
            println!("{} dev-head-v1", env!("FUZUKUE_CLIENT_BUILD_ID"));
        } else {
            println!("{}", env!("FUZUKUE_CLIENT_BUILD_ID"));
        }
        return Ok(());
    }
    #[cfg(windows)]
    return fuzukue_server::remote_enrollment::dev::command(std::env::args_os().skip(1).collect());
    #[cfg(not(windows))]
    anyhow::bail!("The Dev relay requires Windows x64")
}
