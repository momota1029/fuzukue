# Referencing a document selection

A `SourceReference` identifies one location in one saved revision. It carries no permission to read a file. The protocol module does not open files, send messages or change a document.

For example, select the second character in `A図B`. Its UTF-8 bytes start at offset 1 and end just before offset 4.

```rust
use fuzukue_server_protocol::source_reference::{
    SourceKind, SourceLocator, SourceReference, SourceRevision,
};

let saved = "A図B";
let selection = SourceReference::new(
    "harbor".into(),
    "note".into(),
    SourceKind::Text,
    SourceRevision::from_bytes(saved.as_bytes()),
    SourceLocator::Utf8Span { start: 1, end: 4 },
    None,
).unwrap();
assert_eq!(selection.locator().utf8_selection(saved), Some("図"));
```

## Reading a reference

1. Bound the input to `MAX_SOURCE_REFERENCE_JSON_BYTES` (16 KiB) before deserializing. The caller enforces this limit. The decoder checks the version, field names, source kind and locator shape.
2. Resolve the pair of opaque IDs `scope` and `source` against the caller's own bindings. Check current access to that exact source. Never treat a label or ID as a path. `project_scope` hashes the host ID and root ID and leaves file identity to `source`.
3. Compare the lowercase SHA-256 `revision` with the digest of the authorized bytes, including line endings. If it differs, ask for a fresh selection. Do not silently substitute the current page or a document with a similar name.
4. Resolve the location against those same bytes. A valid shape cannot guarantee that a page exists or that a byte offset falls at a character boundary. An optional excerpt may contain private text. Omit it by default, authorize any disclosure separately and verify against the source before use.

## Version 1 coordinates

The JSON object contains `version` (1), `scope`, `source`, `kind`, `revision`, `locator` and an optional `excerpt` (at most 1,024 UTF-8 bytes). Each locator has a `type`. Unknown fields and unsupported versions are rejected.

| Source kind | Locator types | Selection |
| --- | --- | --- |
| `pdf` | `pdf_page` | One-based page with an optional figure label or nonempty rectangle. Coordinates run from 0 to 1 from the upper left. |
| `text` | `utf8_span` | Half-open range of UTF-8 byte offsets. Use `utf8_selection` with the checked revision. |
| `study` | `section`, `evidence` | Section ID or a source field such as a quotation. |
| `slide` | `slide`, `question`, `evidence` | Slide ID and optional item, question ID or evidence ID. Evidence can identify a slide and item together. |
| `literature` | `card`, `evidence` | Card with optional section, or evidence with an optional text or finding field. |
| `method` | `card`, `question` | Card with optional section or a question ID. |
| `writing`, `book` | `card` | Card ID with optional section. |

Run `cargo test --locked -p fuzukue-server-protocol --test source_reference` to exercise the format.
