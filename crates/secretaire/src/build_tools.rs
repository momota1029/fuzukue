use std::io;
use std::path::{Path, PathBuf};
use std::process::Output;

use fuzukue_cards::tex_build::{self, DirectBuild, Tool};

use super::*;

pub(super) struct Request<'a> {
    pub cwd: &'a Path,
    pub source: &'a Path,
    pub out: &'a Path,
    pub base: &'a Path,
    pub mode: LatexMode<'a>,
    pub settings: Option<&'a HarnessBuild>,
    pub extra: &'a [String],
    pub standalone: bool,
    pub retry_synctex: bool,
    pub fallback_engine: Option<Engine>,
}

impl Request<'_> {
    fn local_rc(&self) -> Option<PathBuf> {
        for dir in self.cwd.ancestors().take_while(|dir| dir.starts_with(self.base)) {
            for name in [".latexmkrc", "latexmkrc"] {
                let path = dir.join(name);
                if let Ok(path) = path.canonicalize() {
                    if path.starts_with(self.base) && path.is_file() {
                        return Some(path);
                    }
                }
            }
        }
        None
    }

    fn latexmk(&self, rc: Option<&Path>) -> Result<Command> {
        let mut command = if matches!(self.mode, LatexMode::Source(..)) {
            source_command(&self.cwd.join(self.source), self.out, self.mode.engine(), self.extra)?
        } else {
            latexmk_command(self.cwd, self.source, &self.mode, self.extra)
        };
        if let Some(rc) = rc {
            if self.standalone || (!self.extra.iter().any(|arg| arg == "-norc")
                && rc.parent() != Some(self.cwd))
            {
                command.arg("-r").arg(rc);
            }
        }
        Ok(command)
    }

    pub(super) async fn run(self, log: &mut BuildLog, cancel: &Cancellation) -> Result<Output> {
        let tex = tokio::fs::read_to_string(self.cwd.join(self.source)).await.unwrap_or_default();
        let hint = tex_build::program_hint(&tex);
        let rc = self.local_rc();
        let settings = self.settings.cloned().unwrap_or_default();
        let engine = self.fallback_engine.unwrap_or_else(|| self.mode.engine());
        let name = self.source.file_name().context("missing TeX filename")?;
        let log_path = self.out.join(name).with_extension("log");
        let generic = (self.standalone || self.fallback_engine.is_some())
            && matches!(engine, Engine::PdfLaTeX)
            && hint.as_deref().and_then(tex_build::engine_hint).is_none();
        let mut order = match settings.tool {
            Tool::Auto if hint.as_deref() == Some("tectonic") => {
                if rc.is_some() {
                    vec![(Tool::Latexmk, engine), (Tool::Tectonic, engine), (Tool::Direct, engine)]
                } else {
                    vec![(Tool::Tectonic, engine), (Tool::Latexmk, engine), (Tool::Direct, engine)]
                }
            }
            Tool::Auto => vec![(Tool::Latexmk, engine), (Tool::Direct, engine)],
            explicit => vec![(explicit, engine)],
        };
        if settings.tool == Tool::Auto && generic {
            if hint.as_deref() != Some("tectonic") {
                order.push((Tool::Tectonic, engine));
            }
            order.extend([(Tool::Direct, Engine::LuaLaTeX), (Tool::Direct, Engine::XeLaTeX)]);
        }
        let mut last = None;
        for (tool, engine) in order {
            let program = match tool {
                Tool::Latexmk => "latexmk",
                Tool::Direct => tex_build::engine_program(engine),
                Tool::Tectonic => "tectonic",
                Tool::Custom => "custom",
                Tool::Auto => unreachable!(),
            };
            if last.is_some() {
                log.line(format_args!("{}", crate::l10n::cli_format("tex-build-fallback", &[("tool", program.into())])));
            }
            log.tool = (tool != Tool::Latexmk || last.is_some()).then_some(program);
            let result = match tool {
                Tool::Latexmk => {
                    let mut command = self.latexmk(rc.as_deref())?;
                    let mut output = log.run(&mut command, &log_path, cancel, true, true).await;
                    if self.retry_synctex && output.as_ref().is_ok_and(|run| run.status.success())
                        && !has_synctex(&log_path)
                    {
                        output = log.run(command.arg("-g"), &log_path, cancel, true, true).await;
                    }
                    output
                }
                Tool::Direct => {
                    log.engine = Some(engine.name());
                    let mut build = DirectBuild::new(engine, self.cwd, self.source, self.out)?;
                    let mut output = log.run(&mut build.engine_command().into(), &log_path, cancel, false, true).await;
                    while let Ok(run) = &output {
                        if !run.status.success() {
                            break;
                        }
                        let engine_log = tokio::fs::read_to_string(&log_path).await
                            .unwrap_or_else(|_| tex_build::output_text(run));
                        if let Some(bib) = build.bibliography_command(&engine_log)? {
                            let result = log.run(&mut bib.into(), &log_path, cancel, false, false).await;
                            if !result.as_ref().is_ok_and(|run| run.status.success()) {
                                return result;
                            }
                        }
                        if !build.should_rerun(&engine_log) {
                            if let Some(converter) = build.converter_command() {
                                output = Ok(log.run(&mut converter.into(), &log_path, cancel, false, false).await?);
                            }
                            break;
                        }
                        // A source run has already started. A later launch failure is final.
                        output = Ok(log.run(&mut build.engine_command().into(), &log_path, cancel, false, false).await?);
                    }
                    output
                }
                Tool::Tectonic => {
                    let mut command = tex_build::tectonic_command(self.cwd, self.source, self.out).into();
                    log.run(&mut command, &log_path, cancel, false, true).await
                }
                Tool::Custom => {
                    ensure!(!settings.command.is_empty(), crate::l10n::cli_text("tex-build-custom-missing"));
                    let mut command = tex_build::custom_command(&settings.command, self.cwd, self.source, self.out)?.into();
                    log.run(&mut command, &log_path, cancel, false, true).await
                }
                Tool::Auto => unreachable!(),
            };
            if tool != Tool::Latexmk && result.as_ref().is_ok_and(|output| output.status.success()) {
                ensure!(self.out.join(name).with_extension("pdf").is_file(),
                    crate::l10n::cli_text("tex-build-no-pdf"));
            }
            if settings.tool != Tool::Auto {
                return result;
            }
            match result {
                Err(error) if error.downcast_ref::<LaunchError>()
                    .is_some_and(|error| tex_build::launch_unavailable(&error.0)) =>
                {
                    log.line(format_args!("{error:#}"));
                    last = Some(error);
                }
                Ok(output) if tool == Tool::Latexmk && tex_build::latexmk_interpreter_failed(&output) => {
                    let reason = crate::l10n::cli_text("tex-build-latexmk-interpreter");
                    log.line(format_args!("{reason}"));
                    last = Some(anyhow::anyhow!(reason));
                }
                result => return result,
            }
        }
        Err(last.expect("automatic build tries at least one tool"))
            .context(crate::l10n::cli_text("tex-build-no-tool"))
    }
}

pub(super) fn has_synctex(log: &Path) -> bool {
    ["synctex.gz", "synctex"].into_iter().any(|ext| {
        log.with_extension(ext).metadata().is_ok_and(|meta| meta.len() > 0)
    })
}

#[derive(Debug)]
pub(super) struct LaunchError(pub io::Error);

impl fmt::Display for LaunchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::error::Error for LaunchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;

    #[cfg(unix)]
    #[tokio::test]
    async fn fake_tools_only_fall_back_on_startup_failure() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;

        const CHILD: &str = "FUZUKUE_TEST_TEX_TOOL_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let dir = TestDir::new();
            let path = std::env::join_paths([dir.path().join("bin"), PathBuf::from("/usr/bin"), PathBuf::from("/bin")])?;
            dir.write("bin/pdflatex", r#"#!/bin/sh
set -eu
printf '%s\n' 'This is pdfTeX, Version fake-1.0'
for arg do
    case "$arg" in -output-directory=*) out=$(printf '%s' "$arg" | cut -c19-) ;; esac
done
printf 'pdf\n' > "$out/main.pdf"
printf 'direct\n' >> direct-ran
"#);
            dir.write("bin/tectonic", r#"#!/bin/sh
set -eu
if [ "$1" = --version ]; then printf '%s\n' 'Tectonic fake-2.0'; exit 0; fi
test "$1" = -X && test "$2" = compile
while [ "$1" != --outdir ]; do shift; done
printf 'pdf\n' > "$2/main.pdf"
"#);
            for name in ["pdflatex", "tectonic"] {
                std::fs::set_permissions(dir.path().join("bin").join(name), std::fs::Permissions::from_mode(0o755))?;
            }
            let result = std::process::Command::new(std::env::current_exe()?)
                .args(["--exact", "build::tools::tests::fake_tools_only_fall_back_on_startup_failure"])
                .env(CHILD, dir.path()).env("PATH", path).output()?;
            assert!(result.status.success(), "{}", tex_build::output_text(&result));
            assert!(tex_build::output_text(&result).contains("1 passed"));
            return Ok(());
        }

        let project = PathBuf::from(std::env::var_os(CHILD).unwrap());
        let tex = project.join("main.tex");
        let latexmk = project.join("bin/latexmk");
        let pdf = Path::new("build/main.pdf");
        let cancel = Cancellation::default();
        std::fs::write(&tex, r"\documentclass{article}")?;
        std::fs::write(&latexmk,
            "#!/bin/sh\nprintf '%s\\n' '/usr/bin/env: perl: No such file or directory' >&2\nexit 127\n",
        )?;
        std::fs::set_permissions(&latexmk, std::fs::Permissions::from_mode(0o755))?;
        let built = build_tex_document(&project, Path::new("main.tex"), pdf, &cancel).await?;
        assert!(built.ok, "{}", built.log);
        assert_eq!(built.tool, Some("pdflatex"));
        assert!(built.log.contains("fake-1.0"));
        std::fs::remove_file(project.join("direct-ran"))?;
        std::fs::write(&latexmk, "#!/bin/sh\nprintf '%s\\n' 'This is Latexmk, Version 9.9' './main.tex:3: Undefined control sequence.'\nexit 12\n")?;
        let built = build_tex_document(&project, Path::new("main.tex"), pdf, &cancel).await?;
        assert!(!built.ok);
        assert_eq!(built.tex_diagnostics[0].line, 3);
        assert!(built.log.contains("Version 9.9"), "{}", built.log);
        assert!(!project.join("direct-ran").exists());
        let transcript = std::fs::read_to_string(project.join(built.log_path.unwrap()))?;
        assert!(transcript.contains("Undefined control sequence."));
        assert!(transcript.contains("\"latexmk\" \"-pdf\""));

        std::fs::write(&tex, "% !TEX program = tectonic\n")?;
        let built = build_tex_document(&project, Path::new("main.tex"), pdf, &cancel).await?;
        assert!(built.ok, "{}", built.log);
        assert_eq!(built.tool, Some("tectonic"));
        assert!(built.log.contains("fake-2.0"), "{}", built.log);

        std::fs::write(project.join(".latexmkrc"), "")?;
        let built = build_tex_document(&project, Path::new("main.tex"), pdf, &cancel).await?;
        assert!(!built.ok);
        assert!(built.log.contains("\"-r\""), "{}", built.log);

        std::fs::write(project.join("deck.toml"),
            "[build]\ntex_root = 'main.tex'\ntool = 'custom'\ncommand = ['./bin/custom', '{tex}', '{outdir}', '{pdf}']\n")?;
        std::fs::write(project.join("bin/custom"), r#"#!/bin/sh
set -eu
test "$1" = "$PWD/./main.tex" || test "$1" = "$PWD/main.tex"
test "$3" = "$2/main.pdf"
printf 'custom PDF\n' > "$3"
"#)?;
        std::fs::set_permissions(project.join("bin/custom"), std::fs::Permissions::from_mode(0o755))?;
        let built = super::super::build(&project, ".").await?;
        assert!(built.ok, "{}", built.log);
        assert_eq!(built.tool, Some("custom"));
        assert_eq!(std::fs::read_to_string(project.join(built.pdf))?, "custom PDF\n");
        Ok(())
    }

    #[tokio::test]
    async fn direct_engines_build_synthetic_documents() -> Result<()> {
        let project = TestDir::new();
        for (engine, name, extras) in [
            ("pdflatex", "pdflatex", &[][..]),
            ("lualatex", "lualatex", &[][..]),
            ("xelatex", "xelatex", &[][..]),
            ("uplatex-dvipdfmx", "uplatex", &["dvipdfmx"][..]),
            ("platex-dvipdfmx", "platex", &["dvipdfmx"][..]),
        ] {
            if !crate::test_support::tex::ready(name, extras)? {
                continue;
            }
            project.write(&format!("{name}/deck.toml"), &format!(
                "[build]\ntex_root = 'main.tex'\ntool = 'direct'\nengine = '{engine}'\n",
            ));
            project.write(&format!("{name}/main.tex"), r"\documentclass{article}
\begin{document}
\include{chapters/first}
\end{document}
");
            project.write(&format!("{name}/chapters/first.tex"), r"\label{a}Synthetic page \pageref{a}.");
            let built = super::super::build(project.path(), name).await?;
            assert!(built.ok, "{}", built.log);
            assert_eq!(built.tool, Some(name));
            assert!(std::fs::read(project.path().join(built.pdf))?.starts_with(b"%PDF-"));
            assert!(project.path().join(name).join("build/main.synctex.gz").is_file());
        }
        Ok(())
    }

    #[tokio::test]
    async fn direct_bibliography_uses_source_directory() -> Result<()> {
        let project = TestDir::new();
        for (name, setup, citation, print) in [
            ("bibtex", "", r"\cite{fixture}", r"\bibliographystyle{plain}\bibliography{refs}"),
            ("biber", r"\usepackage[backend=biber]{biblatex}\addbibresource{refs.bib}",
                r"\cite{fixture}", r"\printbibliography"),
        ] {
            if !crate::test_support::tex::ready("pdflatex", &[name])?
                || (name == "biber" && !std::process::Command::new("kpsewhich").arg("biblatex.sty")
                    .output().is_ok_and(|out| out.status.success()))
            {
                continue;
            }
            project.write(&format!("{name}/deck.toml"),
                "[build]\ntex_root = 'src/main.tex'\nengine = 'pdflatex'\ntool = 'direct'\n");
            project.write(&format!("{name}/src/main.tex"), &format!(
                "\\documentclass{{article}}\n{setup}\n\\begin{{document}}\n{citation}\n{print}\n\\end{{document}}\n",
            ));
            project.write(&format!("{name}/src/refs.bib"),
                "@book{fixture, author={Example, Test}, title={Synthetic Book}, year={2026}, publisher={Example}}\n");
            let built = super::super::build(project.path(), name).await?;
            assert!(built.ok, "{}", built.log);
            assert!(std::fs::read_to_string(project.path().join(name).join("build/main.bbl"))?.contains("Synthetic Book"));
        }
        Ok(())
    }
}
