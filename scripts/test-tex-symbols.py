"""Check editable names and the glyphs that reach PDF, without running TeX."""

import argparse
from pathlib import Path
import re
import subprocess
import tempfile
import unicodedata

import pymupdf


# Keep these expected characters independent of the importer and font tables.
SYMBOLS = """
doteq=≐ beth=ℶ gimel=ℷ daleth=ℸ circledast=⊛ amalg=⨿ leadsto=⇝ restriction=↾
upharpoonright=↾ upharpoonleft=↿ downharpoonright=⇂ downharpoonleft=⇃
sharp=♯ flat=♭ natural=♮ boxtimes=⊠ boxplus=⊞ boxminus=⊟ boxdot=⊡ nequiv=≢ Vert=‖
varkappa=ϰ Subset=⋐ Supset=⋑ subsetneq=⊊ supsetneq=⊋ nsubseteq=⊈ nsupseteq=⊉
leqslant=⩽ geqslant=⩾ lesssim=≲ gtrsim=≳ nleq=≰ ncong=≇ nsim=≁ nsimeq=≄ napprox=≉
nless=≮ ngtr=≯ npreceq=⋠ nsucceq=⋡ nprec=⊀ nsucc=⊁ longleftrightarrow=⟷ ngeq=≱ star=⋆
ll=≪ gg=≫ gtrless=≷ lessgtr=≶ asymp=≍ fallingdotseq=≒ ni=∋ owns=∋ sqcup=⊔ sqcap=⊓
bigsqcup=⨆ sqsubseteq=⊑ sqsupseteq=⊒ rightsquigarrow=⇝ leftsquigarrow=⇜ Downarrow=⇓
Uparrow=⇑ Updownarrow=⇕ updownarrow=↕ nrightarrow=↛ S=§ llcorner=⌞ lrcorner=⌟
ulcorner=⌜ urcorner=⌝ rhd=⊳ vartriangleright=⊳ lhd=⊲ vartriangleleft=⊲ unrhd=⊵
trianglerighteq=⊵ unlhd=⊴ trianglelefteq=⊴ rightharpoonup=⇀ rightharpoondown=⇁
leftharpoonup=↼ leftharpoondown=↽ rightleftharpoons=⇌ leftrightarrows=⇆
rightleftarrows=⇄ hookrightarrow=↪ hookleftarrow=↩ twoheadrightarrow=↠
twoheadleftarrow=↞ nearrow=↗ searrow=↘ nwarrow=↖ swarrow=↙ bigoplus=⨁ bigotimes=⨂
coprod=∐ bigodot=⨀ bigvee=⋁ bigwedge=⋀ biguplus=⨄ uplus=⊎ ominus=⊖ oslash=⊘ bullet=• wr=≀
ltimes=⋉ triangleleft=◁ triangleright=▷ nmid=∤ nparallel=∦ models=⊨ vdash=⊢ Vdash=⊩
nvdash=⊬ nexists=∄ aleph=ℵ hbar=ℏ imath=ı jmath=ȷ Re=ℜ Im=ℑ wp=℘ angle=∠
measuredangle=∡ because=∵ therefore=∴ checkmark=✓ blacktriangle=▲ blacktriangleleft=◀
blacktriangleright=▶ blacktriangledown=▼ blacksquare=▪ Diamond=◇ lozenge=◊ iiiint=⨌
iiint=∭ oint=∮ surd=√ alpha=α beta=β gamma=γ delta=δ epsilon=ϵ varepsilon=ε zeta=ζ
eta=η theta=θ vartheta=ϑ iota=ι kappa=κ lambda=λ mu=μ nu=ν xi=ξ pi=π varpi=ϖ rho=ρ
varrho=ϱ sigma=σ varsigma=ς tau=τ upsilon=υ phi=ϕ varphi=φ chi=χ psi=ψ omega=ω
Gamma=Γ Delta=Δ Theta=Θ Lambda=Λ Xi=Ξ Pi=Π Sigma=Σ Upsilon=Υ Phi=Φ Psi=Ψ Omega=Ω le=≤
leq=≤ ge=≥ geq=≥ ne=≠ neq=≠ preceq=⪯ succeq=⪰ in=∈ notin=∉ subset=⊂ supset=⊃
subseteq=⊆ supseteq=⊇ emptyset=∅ varnothing=∅ cup=∪ cap=∩ to=→ rightarrow=→
leftarrow=← downarrow=↓ uparrow=↑ triangle=△ longmapsto=⟼ Longrightarrow=⟹
Longleftarrow=⟸ rtimes=⋊ odot=⊙ diamond=⋄ dashv=⊣ Rightarrow=⇒ times=× cdot=⋅ circ=∘
infty=∞ Box=□ square=□ iint=∬ partial=∂ nabla=∇ bigcup=⋃ bigcap=⋂ ell=ℓ ldots=…
dotsc=… dotso=… cdots=⋯ dotsb=⋯ dotsm=⋯ dotsi=⋯ vdots=⋮ ddots=⋱ longrightarrow=⟶
longleftarrow=⟵ Longleftrightarrow=⟺ leftrightarrow=↔ Leftarrow=⇐ Leftrightarrow=⇔
otimes=⊗ oplus=⊕ setminus=∖ smallsetminus=∖ complement=∁ pm=± mp=∓ div=÷ ast=∗ forall=∀ exists=∃ neg=¬ lnot=¬
vee=∨ lor=∨ wedge=∧ land=∧ prec=≺ succ=≻ preccurlyeq=≼ succcurlyeq=≽ sim=∼ simeq=≃
cong=≅ approx=≈ equiv=≡ parallel=∥ propto=∝ perp=⊥ bot=⊥ top=⊤ dagger=† ddagger=‡
prime=′
"""


def upright(char):
    # Remove mathematical italic styling without folding distinct math
    # glyphs such as epsilon and lunate epsilon, or ℜ and R, together.
    entry = unicodedata.decomposition(char)
    if 0x1D400 <= ord(char) < 0x1D800 and entry.startswith("<font> "):
        return chr(int(entry.split()[1], 16))
    return char


# jsclasses uses the original pair of pieces and -3mu overlap. In
# standard Yumark each long arrow should remain a single PDF glyph.
JOINED = {"⟶": "−→", "⟵": "←−", "⟷": "←→",
          "⟹": "=⇒", "⟸": "⇐=", "⟺": "⇐⇒"}


def check(tool, folder, cases, cls):
    src = folder / "symbols.tex"
    chunks = [r"\documentclass{%s}" % cls, r"\usepackage{amssymb,amsmath}",
              r"\begin{document}"]
    chunks.extend(r"$A\%s B$" % cmd for cmd, _ in cases)
    chunks.append(r"\end{document}")
    src.write_text("\n\n".join(chunks), encoding="utf-8")
    out = folder / "converted"
    subprocess.run([tool, src, "--root", folder, "--out", out, "--pdf", "--no-reference"],
                   check=True, timeout=90)
    article = (out / "main.yu").read_text(encoding="utf-8").split("\n...\n")[-1]
    spellings = re.findall(r"\$\s*A\s*([^$]+?)\s*B\s*\$", article)
    if len(spellings) != len(cases) or r"\literal(" in article:
        raise ValueError(f"unconverted formula in {article}")
    with pymupdf.open(out / "main.pdf") as pdf:
        text = "".join(page.get_text() for page in pdf)
    glyphs = re.findall("[A𝐴](.*?)[B𝐵]", "".join(text.split()))
    if len(glyphs) != len(cases):
        raise ValueError(f"could not isolate glyphs in {text!r}")
    for (cmd, expected), found, name in zip(cases, glyphs, spellings):
        if cls == "jsarticle":
            expected = JOINED.get(expected, expected)
        if "".join(map(upright, found)) != expected:
            raise ValueError(f"\\{cmd} gave {found} instead of {expected}")
        if not re.fullmatch(r"[A-Za-z]+(?:\.[A-Za-z]+)*|\*|<?[-=]>|[<>!]=", name.strip()):
            raise ValueError(f"\\{cmd} has no typable symbol name in {name!r}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("converter", type=Path)
    tool = parser.parse_args().converter.resolve()
    cases = [token.split("=") for token in SYMBOLS.split()]
    for cls in ("article", "jsarticle"):
        for i in range(0, len(cases), 16):
            with tempfile.TemporaryDirectory() as d:
                check(tool, Path(d), cases[i:i + 16], cls)
    print(f"{len(cases)} commands, {len({c for _, c in cases})} distinct glyphs passed")


if __name__ == "__main__":
    main()
