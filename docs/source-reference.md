# Source references, version 1

[`SourceReference`](../crates/fuzukue-server-protocol/src/source_reference.rs)
pins one explicit selection to one saved edition. Moving the viewer leaves the
selection unchanged. **A reference never grants access.** The
[research desk](research-desk.md) can store thread-scoped references as
question metadata. An explicit chat handoff does not transmit them.

## Wire format

The following example selects the first two bytes of a file containing exactly
`abc` with no final newline.

```json
{
  "version": 1,
  "scope": "project_A",
  "source": "doc-2",
  "sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
  "location": { "kind": "utf8_span", "bytes": [0, 2] }
}
```

Use `SourceReference::decode(&frame)` on untrusted JSON. It checks the **16 KiB**
limit (16,384 bytes including whitespace) before parsing a single value.
Bound the incoming frame while reading it, too. Direct Serde deserialization
checks structure and values but cannot enforce the original byte count.
Only version 1 and the fields defined here are accepted. The reference contains
no excerpt, image, path, URL, or grant.

- The owning resolver assigns the case-sensitive pair `(scope, source)`.
  A scope identifies a namespace, and a source identifies one artifact within
  it. All IDs, including section, slide and item IDs, are opaque tokens of
  1–128 ASCII letters, digits, underscores or hyphens. Use a mapping for local
  names outside this alphabet. Never derive a filesystem location from a token.
- `SourceReference::new` hashes the complete saved byte sequence. `sha256` is
  64 lowercase hexadecimal digits. Include the BOM, line endings and all other
  bytes unchanged. For a study file or slide deck, hash the saved study file or
  deck itself. A linked PDF's digest alone cannot identify that edition.

Each `location` has one `kind` and exactly the associated fields.

| `kind` | Fields | Meaning |
| --- | --- | --- |
| `pdf_page` | `page` | Whole page. Pages start at 1 and fit in a `u32`. |
| `pdf_region` | `page`, `bounds` | One-based page and four normalized edges as defined below. |
| `utf8_span` | `bytes` | Two `u32` offsets `[start, end]` with `start < end`. Count bytes from zero and exclude the end. |
| `study_section` | `section` | Stable section ID within this study edition. |
| `slide` | `slide` | Stable slide ID within the saved deck. |
| `slide_item` | `slide`, `item` | Stable item ID within the named slide. |

### PDF coordinates

Use the effective **CropBox after the page's intrinsic clockwise `/Rotate`**.
The upper left is `(0, 0)`. X increases to the right and Y downwards, each
divided by the corresponding rotated dimension. `bounds` stores
`[left, top, right, bottom]` as finite `PageFraction` values in `[0, 1]`.
Require `left < right` and `top < bottom`. Remove viewer zoom, pan, layout
offsets, display scaling and temporary rotation before capture. Apply the
current view transforms only when displaying the selection.

`PdfRegion::from_pdf_rect` takes the CropBox and selection in unrotated PDF
user space, both ordered `[x_min, y_min, x_max, y_max]` with Y increasing
upwards. For CropBox `[20, -10, 420, 190]`, selection `[70, 40, 220, 190]`
gives `[0.125, 0, 0.5, 0.75]` at 0° and `[0.25, 0.125, 1, 0.5]` at 90°.
If the renderer already supplies intrinsically rotated coordinates, use the
normalized edges directly. Convert page numbers explicitly when adapting to zero-based
[SyncTeX navigation](writing-navigation-citations.md). Local
[reading areas](files-reading.md) store width and height in the last two slots.

## Caller responsibilities

1. Freeze the location and edition when the user selects them. At each use,
   including a send or retry, resolve both IDs together against trusted bindings
   for the current caller. Obtain a fresh read grant for that exact artifact
   and operation before accessing it, including cached content. Separately
   authorize disclosure to the recipient or model. Even IDs and hashes can
   reveal associations.
2. Check that the artifact type matches the location. Call `matches_revision`
   on a fresh authorized snapshot, then resolve the location on those
   **same bytes**. Check that the page exists, each ID resolves uniquely and
   an item belongs to the selected slide. If resolution also needs a linked
   original, independently verify its grant and exact edition.
   Never substitute a title, current page, ordinal, or similarly named file.
   If stable IDs are unavailable, that selection is unsupported.
3. For text, `utf8_selection` verifies the whole digest, UTF-8, bounds and both
   character boundaries before returning a borrowed slice. Construction checks
   the span against the supplied bytes too. Deserialization alone cannot
   establish any facts about a separate file.
4. On a changed edition, revoked grant, missing or ambiguous location, or
   unsupported peer, stop and preserve the draft. Indicate what needs renewed
   access or reselection. Never silently drop, retarget or widen a selection.
   An unavailable comparison leaves freshness unknown. A future one-shot
   handoff should use only the authorized selection for that send and require
   a new explicit selection for another question.

## Design credit

Yoshihito Nakajima ([@yoshihito-nakajima](https://github.com/yoshihito-nakajima))
proposed pinning selections in [issue #37](https://github.com/momota1029/fuzukue/issues/37)
and [PR #38](https://github.com/momota1029/fuzukue/pull/38)
([1762431d](https://github.com/momota1029/fuzukue/commit/1762431d38306858fc750ac694e2bcc31859ee7e)).
This independent Rust adaptation uses one location tag, a bounded decoder
and a content-free v1 wire format. See the
[protocol tests](../crates/fuzukue-server-protocol/tests/source_reference.rs)
for complete examples.
