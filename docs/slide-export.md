# Offline PowerPoint and PDF export

Pass the UTF-8 contents of a version 1 `*.slides.json` file to either writer. Each function returns `anyhow::Result<Vec<u8>>`. The caller controls storage. The writers run entirely in memory and never open paths, fetch URLs, start programs or evaluate slide content.

```rust
use fuzukue_reading::deck_export;

fn export(json: &str) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
    let presentation = deck_export::pptx(json)?;
    let handout = deck_export::pdf(json)?;
    Ok((presentation, handout))
}
```

A small synthetic deck for trying both outputs follows.

```json
{
  "version": 1,
  "title": "Sample",
  "slides": [{
    "id": "s1",
    "title": "Introduction",
    "notes": "Private presenter cue",
    "items": [
      {"id":"label","kind":"text","x":60,"y":60,"w":840,"h":55,
       "text":"日本語のスライド","font_size":32,"bold":true},
      {"id":"marker","kind":"highlight","x":60,"y":60,"w":260,"h":42,
       "fill":"#FFDD33"},
      {"id":"ref","kind":"note","x":60,"y":400,"w":400,"h":48,
       "text":"Example, p. 2","source":"Example, p. 2",
       "link":"https://example.org/paper#page=2","fill":"#F2F6FF"}
    ]
  }]
}
```

## What travels with the file

**PowerPoint contains private speaker notes.** Slide `notes` go into separate notes slides with a notes master. The PDF omits them entirely. A `note` item is visible on the slide in both formats. Inspect visible items, attributions, links and embedded image content before sharing. Cropping keeps pixels outside the visible rectangle in both files. It cannot redact information.

The deck title is document metadata. Slide titles name PowerPoint slides and become PDF bookmarks, using slide IDs as a bookmark fallback. Add an explicit text item for a visible title. Extra JSON metadata is ignored during rendering. Keep the original JSON as the editable source of record.

| Input | Rendering |
| --- | --- |
| Coordinates | 960 × 540 points, origin at top left. Items paint in array order. Positive `rotate` turns clockwise around the box center. |
| Style | Default background `#FFFFFF`, color `#000000`, fill `none`, size 20 pt, left aligned, regular. Colors use `#RRGGBB`. |
| `text`, `raw` | Editable PowerPoint text and selectable PDF text. Raw source appears literally. |
| `math` | Editable PowerPoint runs and selectable PDF text with smaller, raised or lowered scripts. Unsupported notation displays the whole item literally. PowerPoint keeps the exact input in the shape's alt text under `Math source`. |
| `rect`, `arrow`, `highlight`, `note` | Native shapes with optional text. Unfilled shapes have a one-point color outline. Filled highlights use 40% opacity. Arrows point right before rotation. |
| `group` | Each contiguous run with the same nonempty group becomes a PowerPoint group. Intervening items split a group to preserve stacking order. PDF paints the same sequence. |
| `image` | Embedded PNG or JPEG, stretched to the box. `crop` removes fractions of the original on the left, top, right and bottom, rounded to 0.00001. An omitted or empty `src` produces an editable `[image unavailable]` label. Invalid supplied media or crop fails export. |
| `source`, `link` | Source is descriptive text in PowerPoint object descriptions and PDF marked content. Image text is also a description. Use `link` for the clickable HTTP(S) destination. PDF links cover the rotated item's bounding rectangle. |

## Text and image fidelity

PowerPoint requests Arial and Yu Gothic. The PDF uses standard Helvetica for printable ASCII, standard Symbol for supported math symbols and a Japanese Type 0 font (HeiseiKakuGo-W5, Adobe-Japan1, UniJIS-UTF16-H) for other characters. Symbol and the Japanese font have explicit ToUnicode maps. Neither output embeds font files. The viewer needs Japanese font and CMap support. Font substitution can change appearance. Rare characters and emoji may be missing even when their Unicode text is recoverable. PDF bold uses a thin matching stroke.

Both writers preserve explicit breaks and expand tabs to four spaces. PDF wrapping and alignment use the Helvetica and Symbol font advances. PowerPoint estimates ASCII at half an em. Both estimate half-width katakana at half an em and most other characters at one em. Lines are 1.2 times the font size. This is character wrapping without word breaking rules, script shaping or Japanese punctuation adjustment. Text can overflow the box and content beyond the page edge may be invisible. Leave space for substituted fonts.

Use `data:image/png;base64,...` or `data:image/jpeg;base64,...` with standard base64. PNG supports indexed, grayscale, RGB, transparency and Adam7. The writer checks chunk CRCs and limits inflation to the exact expected scanline length. It discards ancillary PNG metadata except transparency and rejects animation. PowerPoint retains the JPEG bytes, including any metadata. PDF uses decoded 8-bit RGB samples and a soft mask for transparency. Normalize orientation and color profiles before embedding for consistent appearance. Uncompressed streams and store-only ZIP can make the outputs large.

## Math notation

Set `kind` to `math` and put the formula in `text`, for example `"text":"x^2 + y^2 = r^2"`, `"text":"\\Delta h=h_1-h_2"` or `"text":"\\alpha_{i}"`. A base character or named symbol can take one `^` or `_` script containing a single character, a named symbol or a flat braced group such as `^{12}`. The base and script wrap together inside the same item. Spaces immediately after a named command delimit its name and are consumed.

Supported commands are lowercase Greek names from `\alpha` through `\omega` that have TeX commands, plus `\varphi`, and the uppercase forms `\Gamma`, `\Delta`, `\Theta`, `\Lambda`, `\Xi`, `\Pi`, `\Sigma`, `\Upsilon`, `\Phi`, `\Psi` and `\Omega`. Operators include `\times`, `\div`, `\cdot`, `\pm`, `\le`/`\leq`, `\ge`/`\geq`, `\ne`/`\neq`, `\approx`, `\infty`, `\sum`, `\prod`, `\int`, `\partial`, `\in`, `\to`/`\rightarrow` and `\leftarrow`. Literal operators and Unicode symbols can also be entered directly. Copying from PDF gives the displayed characters in formula order, such as `x2 + y2 = r2`.

The math parser reads at most 1,024 UTF-8 bytes per item. An unknown command, a malformed or nested group, combined scripts on one base, delimiters such as `$`, or an item over this limit triggers literal display for the entire item using normal text wrapping. Fractions, macro expansion, environments and equation layout are outside the subset. The exporter never runs TeX. Keep the JSON for editing the original notation and regenerating either output.

## Validation and limits

Errors return no partial file. Use `format!("{error:#}")` to include the cause and available slide and item positions.

- The input limit is 32 MiB of JSON, 1–512 slides and 10,000 items overall. Slide IDs must be nonempty and unique within the deck. Item IDs must be nonempty and unique within their slide.
- The deck has a 1 MiB budget for titles, notes, IDs, text, groups, source descriptions and encoded links, plus a limit of 32,768 lines including notes. Individual rendered lines, titles, slide IDs and descriptions may use up to 16,382 UTF-16 code units each.
- Positions have magnitude at most 100,000 pt. Width and height must be 0.001–100,000 pt. Font sizes are 1–1,320 pt, rounded to hundredths. A crop must leave positive area.
- Base64 payloads may use up to 12 MiB each. Images are limited to 8,192 pixels per side, 8 million pixels per image and 24 million pixels total. Each PNG allows up to 65,536 chunks and 65,536 DEFLATE blocks.
- Unknown kinds, invalid XML characters, invalid styles and unsafe URLs fail validation. Use absolute HTTP(S) links up to 8,192 bytes with ASCII or punycode hosts, no credentials, whitespace or backslashes. Non-ASCII path and query bytes are percent-encoded.

The synthetic Rust tests use the `deck_export` filter. They inspect ZIP headers, XML nesting and relationships, PDF byte offsets, extraction mappings, notes isolation, image pixels and rejected input. Opening a synthetic copy in PowerPoint is a separate compatibility check for editing, links, notes and installed fonts.
