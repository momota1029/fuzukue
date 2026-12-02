#!/usr/bin/env python3
"""Build icon17 from exact circular SVG paths, in 1024-unit coordinates."""

import argparse
from dataclasses import dataclass
from io import BytesIO
from math import hypot, sqrt
from pathlib import Path

CANVAS = 1024
AXIS = CANVAS / 2
BODY_HALF = 449
BODY_RADIUS = 9300
CORNER_RADIUS = 72

LINE_RADIUS = 5600
LIME_TOP_Y, LIME_TOP_HALF = 278, 283
LIME_BOTTOM_Y, LIME_BOTTOM_HALF = 748, 277
PINK_LEG_CENTRE = (-256.525, 1056.067)
PINK_LEG_RADIUS = 810.745
PINK_BAR_Y, PINK_BAR_RADIUS = 364.256, 2862.019
SHOULDER_TURN_RADIUS = 11
FOOT_Y, FOOT_TURN_RADIUS, TOE_HALF = 738, 22, 167

# Least-squares alignment of the hand-drawn lime strokes to the fixed SVG arcs.
SOURCE_SCALE = 3.80245666
SOURCE_ORIGIN = (149.59073461, 185.11636273)

TEAL, LIME, PINK = "#1398a6", "#c0ff00", "#ffd4e0"
# Full lime and pink stroke widths, followed by the halo thickness per side.
STANDARD = (40, 38, 17)
OPTICAL = {16: (61, 58, 20), 32: (47, 46, 19), 48: (43, 42, 18)}
SIZES = (16, 32, 48, 64, 128, 256, 512)


def coords(point):
    return " ".join(f"{value:.8f}" for value in point)


def move(point):
    return f"M {coords(point)}"


def arc_to(point, radius, sweep):
    r = f"{radius:.8f}"
    return f"A {r} {r} 0 0 {sweep} {coords(point)}"


@dataclass(frozen=True)
class Circle:
    x: float
    y: float
    radius: float

    def intersections(self, other):
        dx, dy = other.x - self.x, other.y - self.y
        distance = hypot(dx, dy)
        along = (self.radius**2 - other.radius**2 + distance**2) / (2 * distance)
        across = sqrt(self.radius**2 - along**2)
        return [
            (self.x + (along * dx - sign * across * dy) / distance,
             self.y + (along * dy + sign * across * dx) / distance)
            for sign in (-1, 1)
        ]

    def project(self, point):
        dx, dy = point[0] - self.x, point[1] - self.y
        scale = self.radius / hypot(dx, dy)
        return self.x + dx * scale, self.y + dy * scale


def stroke(start, end, radius, sweep=1):
    return f"{move(start)} {arc_to(end, radius, sweep)}"


def mirrored_strokes(start, end, radius, sweep=1):
    return " ".join((
        stroke(start, end, radius, sweep),
        stroke((2 * AXIS - start[0], start[1]),
               (2 * AXIS - end[0], end[1]), radius, 1 - sweep),
    ))


def body_geometry():
    # The corner centre (c, -c) sits inside both adjacent side circles.
    # Internal tangency fixes its distance from each side centre at B - R.
    side_centre_y = BODY_RADIUS - BODY_HALF
    centre_distance = BODY_RADIUS - CORNER_RADIUS
    c = (sqrt(2 * centre_distance**2 - side_centre_y**2) - side_centre_y) / 2
    x = c * BODY_RADIUS / centre_distance
    y = side_centre_y - (c + side_centre_y) * BODY_RADIUS / centre_distance

    def on_canvas(point):
        return (CANVAS / 2 + point[0], CANVAS / 2 + point[1])

    left, right = (-x, y), (x, y)
    commands = [move(on_canvas(left))]
    for _ in range(4):
        next_left = (-left[1], left[0])
        commands.append(arc_to(on_canvas(right), BODY_RADIUS, 1))
        commands.append(arc_to(on_canvas(next_left), CORNER_RADIUS, 1))
        left, right = next_left, (-right[1], right[0])
    return " ".join(commands + ["Z"]), BODY_HALF + y


def motif_geometry():
    upper_left = (AXIS - LIME_TOP_HALF, LIME_TOP_Y)
    lower_right = (AXIS + LIME_BOTTOM_HALF, LIME_BOTTOM_Y)
    lime = " ".join((
        stroke(upper_left, (AXIS + LIME_TOP_HALF, LIME_TOP_Y), LINE_RADIUS),
        mirrored_strokes(upper_left, lower_right, LINE_RADIUS, 0),
    ))

    pink_bar = Circle(AXIS, PINK_BAR_Y + PINK_BAR_RADIUS, PINK_BAR_RADIUS)
    leg = Circle(*PINK_LEG_CENTRE, PINK_LEG_RADIUS)
    # The shoulder turns from the bar onto the fitted leg without a miter.
    bar_fillet_locus = Circle(pink_bar.x, pink_bar.y, pink_bar.radius - SHOULDER_TURN_RADIUS)
    leg_fillet_locus = Circle(leg.x, leg.y, leg.radius + SHOULDER_TURN_RADIUS)
    shoulder_centre = min(bar_fillet_locus.intersections(leg_fillet_locus),
                          key=lambda point: point[1])
    bar_end = pink_bar.project(shoulder_centre)
    leg_start = leg.project(shoulder_centre)
    # The fillet is internally tangent to the fitted leg circle.
    fillet_y = FOOT_Y - FOOT_TURN_RADIUS
    fillet_x = leg.x + sqrt((leg.radius - FOOT_TURN_RADIUS)**2 - (fillet_y - leg.y)**2)
    leg_end = leg.project((fillet_x, fillet_y))
    foot_start = (fillet_x, FOOT_Y)
    toe_x = AXIS - TOE_HALF
    toe = (toe_x, FOOT_Y - LINE_RADIUS + sqrt(LINE_RADIUS**2 - (toe_x - fillet_x)**2))
    pink = " ".join((
        move(toe),
        arc_to(foot_start, LINE_RADIUS, 0),
        arc_to(leg_end, FOOT_TURN_RADIUS, 0),
        arc_to(leg_start, leg.radius, 0),
        arc_to(bar_end, SHOULDER_TURN_RADIUS, 1),
        arc_to(mirror(bar_end), pink_bar.radius, 1),
        arc_to(mirror(leg_start), SHOULDER_TURN_RADIUS, 1),
        arc_to(mirror(leg_end), leg.radius, 0),
        arc_to(mirror(foot_start), FOOT_TURN_RADIUS, 0),
        arc_to(mirror(toe), LINE_RADIUS, 0),
    ))
    return lime, pink


def mirror(point):
    return (2 * AXIS - point[0], point[1])


def svg_document(size, markup):
    return f'''<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"
     width="{size}" height="{size}" viewBox="0 0 {CANVAS} {CANVAS}">
  <title>Fuzukue icon</title>
{markup}
</svg>
'''


def stroked_path(path_id, color, width, path):
    return (f'<path id="{path_id}" fill="none" stroke="{color}" stroke-width="{width}" '
            f'stroke-linecap="round" d="{path}"/>')


def svg(size=CANVAS, widths=STANDARD):
    lime_width, pink_width, gap = widths
    body, _ = body_geometry()
    lime, pink = motif_geometry()
    pink_path = stroked_path("pink-desk", PINK, pink_width, pink)
    return svg_document(size, f'''  <defs>
    <path id="lime-arcs" d="{lime}"/>
  </defs>
  <path id="body" fill="{TEAL}" d="{body}"/>
  <g fill="none" stroke-linecap="round">
    {pink_path}
    <use id="halo" xlink:href="#lime-arcs" stroke="{TEAL}" stroke-width="{lime_width + 2 * gap}"/>
    <use id="lime" xlink:href="#lime-arcs" stroke="{LIME}" stroke-width="{lime_width}"/>
  </g>''')


def raster(markup, size):
    import cairosvg
    from PIL import Image

    scale = 8 if size <= 96 else 2
    png = cairosvg.svg2png(bytestring=markup.encode(), output_width=size * scale,
                           output_height=size * scale)
    with Image.open(BytesIO(png)) as image:
        return image.convert("RGBA").resize((size, size), Image.Resampling.BOX)


def registered_source(source):
    from PIL import Image, ImageChops

    source_x, source_y = SOURCE_ORIGIN
    half = AXIS / SOURCE_SCALE
    with Image.open(source) as image:
        drawing = image.convert("RGB").transform(
            (CANVAS, CANVAS), Image.Transform.EXTENT,
            (source_x - half, source_y - half, source_x + half, source_y + half),
            Image.Resampling.NEAREST,
        )
    red, green, blue = drawing.split()
    alpha = ImageChops.darker(red, ImageChops.darker(green, blue))
    drawing.putalpha(alpha.point(lambda value: 0 if value >= 245 else 255))
    return drawing


def on_background(image, color):
    from PIL import Image

    base = Image.new("RGBA", image.size, color)
    base.alpha_composite(image.convert("RGBA"))
    return base.convert("RGB")


def comparison(drawing, previous_dir, current, small):
    from PIL import Image, ImageDraw, ImageFont

    margin, tile = 16, 320
    width = 3 * tile + 4 * margin
    board = Image.new("RGB", (width, 880), "#edf1f2")
    draw = ImageDraw.Draw(board)
    heading = ImageFont.load_default(size=16)
    label = ImageFont.load_default(size=13)
    ink = "#213b43"

    def previous(size):
        with Image.open(previous_dir / f"icon-{size}.png") as image:
            return image.convert("RGBA")

    columns = (
        ("Source drawing", drawing, {s: drawing.resize((s, s), Image.Resampling.BOX) for s in OPTICAL}),
        ("icon16", previous(512), {s: previous(s) for s in OPTICAL}),
        ("icon17", current, small),
    )
    for i, (title, large, previews) in enumerate(columns):
        x = margin + i * (tile + margin)
        draw.text((x, 12), title, fill=ink, font=heading)
        large = large.resize((tile, tile), Image.Resampling.LANCZOS)
        board.paste(on_background(large, "#ffffff"), (x, 40))
        for row, (name, bg, fg) in enumerate((
            ("Light background", "#ffffff", ink),
            ("Dark background", "#18212a", "#e3eaed"),
        )):
            y = 376 + row * 244
            draw.rectangle((x, y, x + tile - 1, y + 237), fill=bg)
            draw.text((x + 10, y + 8), name, fill=fg, font=label)
            for (size, image), offset in zip(previews.items(), (39, 123, 242)):
                cx = x + offset
                preview = on_background(image, bg)
                board.paste(preview, (cx - size // 2, y + 48 - size // 2))
                zoom = preview.resize((size * 3, size * 3), Image.Resampling.NEAREST)
                board.paste(zoom, (cx - zoom.width // 2, y + 144 - zoom.height // 2))
                draw.text((cx, y + 233), f"{size} px", fill=fg, font=label, anchor="ms")
    return board


def overlay(drawing):
    from PIL import Image, ImageChops

    def layer(path_id, color, width, path):
        markup = stroked_path(path_id, color, width, path)
        return raster(svg_document(CANVAS, markup), CANVAS)

    lime, pink = motif_geometry()
    lime_width, pink_width, gap = STANDARD
    ink = layer("pink", PINK, pink_width, pink)
    halo = layer("halo", TEAL, lime_width + 2 * gap, lime).getchannel("A")
    ink.putalpha(ImageChops.multiply(ink.getchannel("A"), ImageChops.invert(halo)))
    ink.alpha_composite(layer("lime", LIME, lime_width, lime))
    ink.putalpha(ink.getchannel("A").point(lambda value: round(value * 0.55)))
    faded = Image.blend(on_background(drawing, "#ffffff"), Image.new("RGB", drawing.size, "#ffffff"), 0.42)
    result = faded.convert("RGBA")
    result.alpha_composite(ink)
    return result.convert("RGB")


def main():
    here = Path(__file__).resolve().parent
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=here)
    parser.add_argument("--source", type=Path, help="source drawing for compare.png and overlay.png")
    parser.add_argument("--icon16", type=Path, default=here.parent / "icon16",
                        help="directory containing the icon16 PNGs")
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / "icon.svg").write_text(svg(), encoding="utf-8")

    small = {}
    for size in SIZES:
        markup = svg(size, OPTICAL.get(size, STANDARD))
        if size in OPTICAL:
            (args.out / f"icon-{size}.svg").write_text(markup, encoding="utf-8")
        for factor, suffix in ((1, ""), (2, "@2x")):
            png = raster(markup, size * factor)
            png.save(args.out / f"icon-{size}{suffix}.png", optimize=True)
            if factor == 1 and size in OPTICAL:
                small[size] = png

    if args.source:
        drawing = registered_source(args.source)
        comparison(drawing, args.icon16, raster(svg(), 512), small).save(
            args.out / "compare.png", optimize=True,
        )
        overlay(drawing).save(args.out / "overlay.png", optimize=True)

    _, bulge = body_geometry()
    print(f"body bulge: {bulge:.4f}, pink leg radius: {PINK_LEG_RADIUS:.3f}")


if __name__ == "__main__":
    main()
