use std::io;

pub(super) fn wsl_arguments(
    distribution: Option<&str>,
    directory: &str,
) -> io::Result<Vec<String>> {
    if !directory.starts_with('/') || directory.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a WSL terminal requires an absolute Linux working directory",
        ));
    }
    let mut args = Vec::new();
    if let Some(distribution) = distribution {
        if distribution.trim().is_empty() || distribution.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the WSL distribution name is invalid",
            ));
        }
        args.extend(["--distribution".into(), distribution.into()]);
    }
    args.extend(["--cd".into(), directory.into()]);
    Ok(args)
}

// WSL parses flags from the raw command line, so leave simple arguments
// unquoted. For quoted arguments, escape quotes and their leading backslashes
// according to the Win32 argument rules.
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
        assert_eq!(
            wsl_arguments(Some("Distro One"), "/home/me/作業 & notes").unwrap(),
            [
                "--distribution",
                "Distro One",
                "--cd",
                "/home/me/作業 & notes"
            ]
        );
        assert_eq!(wsl_arguments(None, "/").unwrap(), ["--cd", "/"]);
        for invalid in ["", "relative", r"C:\project", "/bad\0path"] {
            assert_eq!(
                wsl_arguments(None, invalid).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
        assert!(wsl_arguments(Some(""), "/").is_err());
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
