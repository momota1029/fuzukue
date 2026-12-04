use std::io;

pub(super) fn push_wsl_arguments(
    command_line: &mut Vec<u16>,
    distribution: Option<&str>,
    directory: &str,
) -> io::Result<()> {
    if !directory.starts_with('/') || directory.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a WSL terminal requires an absolute Linux working directory",
        ));
    }
    if directory.contains('"') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "wsl.exe --cd cannot forward double quotes in a working directory",
        ));
    }
    if let Some(distribution) = distribution {
        if distribution.is_empty()
            || distribution
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '"')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the WSL distribution name is invalid",
            ));
        }
        command_line.extend(" --distribution ".encode_utf16());
        command_line.extend(distribution.encode_utf16());
    }

    // wsl.exe parses --cd from the raw command line. It removes the outer
    // quotes without interpreting backslashes as escapes.
    command_line.extend(" --cd \"".encode_utf16());
    command_line.extend(directory.encode_utf16());
    command_line.push(b'"' as u16);
    Ok(())
}

// Encode an argument according to the usual Win32 parsing rules.
pub(super) fn push_windows_argument(
    command_line: &mut Vec<u16>,
    arg: impl Iterator<Item = u16> + Clone,
) {
    const QUOTE: u16 = b'"' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    if !command_line.is_empty() {
        command_line.push(b' ' as u16);
    }
    let needs_quotes = arg.clone().next().is_none()
        || arg
            .clone()
            .any(|unit| unit == QUOTE || u8::try_from(unit).is_ok_and(|c| c.is_ascii_whitespace()));
    if !needs_quotes {
        command_line.extend(arg);
        return;
    }
    command_line.push(QUOTE);

    let mut backslashes = 0;
    for unit in arg {
        if unit == BACKSLASH {
            backslashes += 1;
        } else {
            let count = if unit == QUOTE {
                backslashes * 2 + 1
            } else {
                backslashes
            };
            command_line.extend(std::iter::repeat_n(BACKSLASH, count));
            command_line.push(unit);
            backslashes = 0;
        }
    }
    command_line.extend(std::iter::repeat_n(BACKSLASH, backslashes * 2));
    command_line.push(QUOTE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_wsl_passes_the_distribution_and_directory_as_arguments() {
        let mut line = "wsl.exe".encode_utf16().collect();
        push_wsl_arguments(&mut line, Some("Ubuntu-26.04"), r"/home/me/作業 & notes\").unwrap();
        assert_eq!(
            String::from_utf16(&line).unwrap(),
            r#"wsl.exe --distribution Ubuntu-26.04 --cd "/home/me/作業 & notes\""#
        );

        let mut line = "wsl.exe".encode_utf16().collect();
        push_wsl_arguments(&mut line, None, "/").unwrap();
        assert_eq!(String::from_utf16(&line).unwrap(), r#"wsl.exe --cd "/""#);

        for invalid in ["", "relative", r"C:\project", "/bad\0path", "/bad\"path"] {
            assert_eq!(
                push_wsl_arguments(&mut line, None, invalid)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
        }
        for invalid in [
            "",
            "Distro One",
            "Distro\tOne",
            "Distro\"One",
            "Distro\0One",
        ] {
            assert_eq!(
                push_wsl_arguments(&mut line, Some(invalid), "/")
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    #[test]
    fn terminal_win32_arguments_keep_quotes_and_trailing_backslashes() {
        let mut line = Vec::new();
        for arg in [
            r"C:\Program Files\wsl.exe",
            "--cd",
            r#"/home/me/a \"quoted\" \ "#,
            r"ends with \",
        ] {
            push_windows_argument(&mut line, arg.encode_utf16());
        }
        assert_eq!(
            String::from_utf16(&line).unwrap(),
            r#""C:\Program Files\wsl.exe" --cd "/home/me/a \\\"quoted\\\" \ " "ends with \\""#,
        );
    }
}
