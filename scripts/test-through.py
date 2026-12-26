#!/usr/bin/env python3
"""Measure the actual Yulang path against analytic shapes and centripetal Catmull–Rom.

Pass --bundled for a yulang binary built from scripts/build-tex-layout.py.
Otherwise include the standalone definition in the input. No Python packages
or fonts are required.
"""

import argparse
import cmath
from fractions import Fraction
import json
import math
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
ORIGIN = 12000 + 12000j
SCALE = 1000
SAMPLES = 300
# Bounds on the complete serialized path, after normalizing the ellipse.
# Each pair is the vertical stretch and the reciprocal of the error bound.
RADII = {"circle-4": (1, 20_000), "circle-6": (1, 200_000),
         "uneven-circle-6": (1, 100_000), "ellipse-4x-8": (4, 1_000_000)}


def examples():
    for n, aspect in [(4, 1), (6, 1), (8, 4)]:
        angles = [math.tau * (i + (0.25 if aspect > 1 else 0)) / n for i in range(n)]
        name = f"circle-{n}" if aspect == 1 else f"ellipse-{aspect}x-{n}"
        yield (name, [complex(math.cos(a), aspect * math.sin(a)) for a in angles], True,
               lambda p, a=aspect: abs(math.hypot(p.real, p.imag / a) - 1))
    angles = [(math.tau * i + 0.8 * math.sin(2 * math.tau * i / 6)) / 6 for i in range(6)]
    yield "uneven-circle-6", [cmath.exp(1j * a) for a in angles], True, lambda p: abs(abs(p) - 1)
    for n in [3, 4]:
        ps = [cmath.exp(1j * i * math.pi / (n - 1)) for i in range(n)]
        yield f"semicircle-{n}", ps, False, lambda p: abs(abs(p) - 1)
    for n in [4, 8, 16]:
        xs = [math.tau * i / n for i in range(n + 1)]
        yield (f"sine-{n+1}", [complex(x, 1.1 * math.sin(x)) for x in xs], False,
               lambda p: abs(p.imag - 1.1 * math.sin(p.real)))
    # Keep the sparse examples, including the cases where the comparison wins.
    for n, a in [(3, 1), (4, 1), (6, 1), (4, 2)]:
        xs = [4 * i / (n - 1) - 2 for i in range(n)]
        name = f"parabola-{n}" if a == 1 else f"steep-parabola-{n}"
        yield (name, [complex(x, a*x*x) for x in xs], False,
               lambda p, a=a: abs(p.imag - a * p.real**2))


def read_cubics(record, closed):
    words = iter(record.split())

    def point():
        # Keep the emitted decimal coordinates exact until after the proof.
        return ((Fraction(next(words)) - int(ORIGIN.real)) / SCALE,
                (Fraction(next(words)) - int(ORIGIN.imag)) / SCALE)

    assert next(words) == "P"
    for _ in range(9):
        next(words)
    assert next(words) == "M"
    last = point()
    cubics = []
    for op in words:
        if op == "Z":
            assert closed and not list(words)
            closed = False
            break
        assert op == "C", op
        cubics.append((last, point(), point(), point()))
        last = cubics[-1][-1]
    assert not closed, "missing close_path"
    return cubics


def check_radius(cubic, aspect, denominator):
    # A cubic's squared radius is a degree-six Bernstein polynomial.
    # After subdivision its coefficient range encloses all values on
    # the corresponding parameter interval, including between samples.
    epsilon = Fraction(1, denominator)
    low, high = (1 - epsilon)**2, (1 + epsilon)**2
    coeff = [0] * 7
    for i, (x, y) in enumerate(cubic):
        for j, (u, v) in enumerate(cubic):
            weight = Fraction(math.comb(3, i) * math.comb(3, j), math.comb(6, i+j))
            coeff[i+j] += weight * (x*u + y*v / (aspect*aspect))

    def verify(row, depth):
        if low < min(row) and max(row) < high:
            return
        if depth == 0:
            raise AssertionError(f"could not certify radius error < {epsilon}")
        left, right = [row[0]], [row[-1]]
        while len(row) > 1:
            row = [(a+b)/2 for a, b in zip(row, row[1:])]
            left.append(row[0])
            right.append(row[-1])
        verify(left, depth-1)
        verify(right[::-1], depth-1)

    verify(coeff, 8)


def corner_calls():
    """A filled outline should have the same geometry as its two open runs."""
    ps = ["pt(2200,8400)", "pt(4450,4620)", "pt(9400,2470)", "pt(17600,1600)",
          "pt(14500,6260)", "pt(9150,8200)", "pt(5200,8810)"]
    for points, options in [
        (ps[:4], ""),
        (ps[3:] + ps[:1], ""),
        (ps, "closed=true,corners=[0,3],"),
        (ps[:2] + ps[1:] + ps[:1], "closed=true,corners=[3,0,3],"),
        (ps + ps[:1], "corners=[3],"),
    ]:
        yield f"    draw(through({options}tension=0.17,[{','.join(points)}]))\n"


def evaluate(yulang, bundled, cases):
    source = ("use std::mark::drawing::*\n" if bundled else
              (ROOT / "tools/tex-layout/through.yu").read_text(encoding="utf-8"))
    source += "\ndrawing(24000,24000,{\n"
    for _, points, closed, _ in cases:
        ps = [ORIGIN + SCALE * p for p in points]
        args = "closed=true," if closed else ""
        args += "[" + ",".join(f"pt({p.real:.12f},{p.imag:.12f})" for p in ps) + "]"
        source += f"    draw(through({args}))\n"
    extra = list(corner_calls())
    source += "".join(extra) + "}).contents\n"
    with tempfile.TemporaryDirectory() as d:
        path = Path(d) / "shapes.yu"
        path.write_text(source, encoding="utf-8")
        output = subprocess.check_output([yulang, "--print-roots", path], encoding="utf-8")
    records = json.loads(output.removeprefix("run roots "))[0].split("\t")
    assert len(records) == len(cases) + len(extra)
    left, right, loop, duplicate, opened = records[len(cases):]
    runs = read_cubics(left, False) + read_cubics(right, False)
    assert len(runs) == 7 * 3
    assert runs == read_cubics(loop, True)
    assert runs == read_cubics(duplicate, True)
    assert runs == read_cubics(opened, False)
    for (name, points, closed, _), record in zip(cases, records[:len(cases)]):
        exact = read_cubics(record, closed)
        if name in RADII:
            for cubic in exact:
                check_radius(cubic, *RADII[name])
        cubics = [tuple(complex(x, y) for x, y in c) for c in exact]
        assert len(cubics) == 3 * (len(points) if closed else len(points) - 1)
        for i, cubic in enumerate(cubics[::3]):
            assert abs(cubic[0] - points[i]) < 1e-10
        assert abs(cubics[-1][-1] - points[0 if closed else -1]) < 1e-10
        yield cubics


def centripetal(points, closed):
    # Tangents in the parameter whose increments are sqrt(chord length).
    # At an open end use the corresponding one-sided secant.
    def tangent(i):
        x, y = points[i] - points[i-1], points[(i+1) % len(points)] - points[i]
        a, b = math.sqrt(abs(x)), math.sqrt(abs(y))
        if not closed and i == 0:
            return y / b
        if not closed and i == len(points) - 1:
            return x / a
        return (x * (b/a) + y * (a/b)) / (a+b)

    for i in range(len(points) if closed else len(points) - 1):
        j = (i+1) % len(points)
        p, q = points[i], points[j]
        h = math.sqrt(abs(q - p)) / 3
        yield p, p + h * tangent(i), q - h * tangent(j), q


def sample(cubic, t):
    a, b, c, d = cubic
    s = 1 - t
    return s**3*a + 3*s*s*t*b + 3*s*t*t*c + t**3*d


def error(path, metric, steps):
    return max(metric(sample(piece, i / steps)) for piece in path for i in range(steps + 1))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("yulang", nargs="?", default="yulang")
    parser.add_argument("--bundled", action="store_true")
    args = parser.parse_args()
    cases = list(examples())
    print("shape,through,centripetal,quadratic_kappa_at_join,through_radius_bound")
    for (name, points, closed, metric), path in zip(cases, evaluate(args.yulang, args.bundled, cases)):
        measured = error(path, metric, SAMPLES)
        baseline = error(centripetal(points, closed), metric, SAMPLES * 3)
        reference = ""
        if name.startswith("circle-"):
            c = math.cos(math.pi / len(points))
            # Only the rotationally symmetric quadratic construction in
            # Yan et al. (2017). This is an analytic value at a join.
            reference = f"{(1-c)**2 / (1+c*c):.12g}"
        bound = f"{1/RADII[name][1]:.12g}" if name in RADII else ""
        print(f"{name},{measured:.12g},{baseline:.12g},{reference},{bound}")
        assert math.isfinite(measured)
        if name.startswith("parabola-"):
            assert measured < 1e-11


if __name__ == "__main__":
    main()
