use std::path::Path;

pub(crate) fn writable_target(target: &Path) -> std::io::Result<String> {
    let target = target.to_str().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Cargo target path is not Unicode",
        )
    })?;
    // Codex splits CLI override keys on dots without parsing TOML key quoting.
    // Put the path in the TOML value so its quotes and escapes are decoded.
    let key = toml::Value::String(target.to_owned());
    Ok(format!(
        "permissions.toryo-build.filesystem={{ {key} = \"write\" }}"
    ))
}

#[cfg(test)]
#[test]
fn codex_override_preserves_the_windows_cache_path() {
    let target = r"C:\Users\Jane Doe\AppData\Local\Fuzukue.SelfUpdate\windows\toryo\build-cache\repo-hash\target";
    let arg = writable_target(Path::new(target)).unwrap();
    let (key, value) = arg.split_once('=').unwrap();
    assert_eq!(
        key.split('.').collect::<Vec<_>>(),
        ["permissions", "toryo-build", "filesystem"]
    );
    let parsed: toml::Table = format!("filesystem = {value}").parse().unwrap();
    let filesystem = parsed["filesystem"].as_table().unwrap();
    assert_eq!(filesystem.len(), 1);
    assert_eq!(filesystem[target].as_str(), Some("write"));
}
