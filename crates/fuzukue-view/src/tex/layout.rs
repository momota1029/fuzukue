use super::Input;

/// Consume presentation and definition commands whose arguments are invisible.
pub(super) fn skip(command: &str, input: &mut Input<'_>) -> bool {
    let required = match command {
        "label" | "vspace" | "hspace" | "enlargethispage" | "pagestyle" | "thispagestyle"
        | "bibliographystyle" | "graphicspath" | "lstset" | "title" | "author" | "date"
        | "thanks" | "index" | "hypersetup" | "urlstyle" | "color" | "selectlanguage"
        | "theoremstyle" | "linespread" | "usetikzlibrary" | "tikzset" | "input"
        | "include" | "subfile" | "subfileinclude" | "usefonttheme" | "captionsetup"
        | "AtBeginDocument" | "AtEndDocument" | "setbeamersize" | "nocite" | "Needspace"
        | "needspace" => 1,
        "setlength" | "addtolength" | "setcounter" | "addtocounter" | "setboolean"
        | "DeclareRobustCommand" | "newcommand" | "renewcommand" | "providecommand"
        | "newcolumntype" | "DeclareMathOperator" | "let" | "fontsize" | "crefname"
        | "Crefname" | "creflabelformat" => if matches!(command, "crefname" | "Crefname") { 3 } else { 2 },
        "NewDocumentCommand" | "RenewDocumentCommand" | "ProvideDocumentCommand"
        | "DeclareDocumentCommand" | "DeclarePairedDelimiter" | "definecolor"
        | "newenvironment" | "renewenvironment" | "provideenvironment" | "addcontentsline" => 3,
        "newtheorem" => {
            input.take("*");
            input.arg('{');
            input.arg('[');
            input.arg('{');
            input.arg('[');
            return true;
        }
        "def" | "gdef" | "edef" | "xdef" => {
            input.skip_ignored();
            input.control();
            while input.take("#") {
                input.char();
            }
            input.arg('{');
            return true;
        }
        "centering" | "raggedright" | "raggedleft" | "arraybackslash" | "normalfont"
        | "rmfamily" | "sffamily" | "ttfamily" | "mdseries" | "bfseries" | "itshape"
        | "rm" | "sf" | "tt" | "bf" | "it" | "nobreak" | "hrule" | "vrule"
        | "upshape" | "slshape" | "scshape" | "tiny" | "scriptsize" | "footnotesize"
        | "small" | "normalsize" | "large" | "Large" | "LARGE" | "huge" | "Huge"
        | "smallskip" | "medskip" | "bigskip" | "vfill" | "hfill" | "null"
        | "noindent" | "indent" | "ignorespaces" | "leavevmode" | "unskip"
        | "maketitle" | "tableofcontents" | "listoffigures" | "listoftables"
        | "frontmatter" | "mainmatter" | "backmatter" | "appendix" | "newpage"
        | "clearpage" | "cleardoublepage" | "begingroup" | "endgroup" | "selectfont" | "em"
        | "protect" | "relax" | "raggedbottom" | "flushbottom" | "makeatletter" | "makeatother"
        | "pause" | "fill" | "stop" | "endinput"
        | "hline" | "toprule" | "midrule" | "bottomrule" | "addlinespace" => {
            if matches!(command, "hline" | "toprule" | "midrule" | "bottomrule" | "addlinespace") {
                input.arg('[');
            }
            return true;
        }
        "rule" | "setbeamertemplate" => {
            input.arg('[');
            input.arg('{');
            if command == "rule" { input.arg('{'); } else { input.arg('['); input.arg('{'); }
            return true;
        }
        "documentclass" | "usepackage" | "RequirePackage" | "newcounter" | "addbibresource" | "column"
        | "setlist" | "setmainfont" | "setsansfont" | "setmonofont" | "setCJKmainfont"
        | "setCJKsansfont" | "setCJKmonofont" | "setbeamercolor" | "setbeamerfont"
        | "allowdisplaybreaks" => {
            input.arg('[');
            input.arg('{');
            if command == "newcounter" {
                input.arg('[');
            }
            return true;
        }
        _ => return false,
    };
    input.take("*");
    for index in 0..required {
        if index == 1 && matches!(command,
            "DeclareRobustCommand" | "newcommand" | "renewcommand" | "providecommand"
            | "newcolumntype" | "newenvironment" | "renewenvironment" | "provideenvironment"
        ) {
            input.arg('[');
            input.arg('[');
        }
        if input.arg('{').is_none() && matches!(command,
            "DeclareRobustCommand" | "newcommand" | "renewcommand" | "providecommand"
            | "DeclareMathOperator" | "let" | "setlength" | "addtolength"
        ) {
            input.skip_ignored();
            if command == "let" && index == 1 {
                input.take("=");
                input.skip_ignored();
            }
            if input.control().is_none() {
                input.char();
            }
        }
    }
    true
}
