
Use this migration skill only when the user asks to migrate a project to Yumark.
1. Inventory relevant directories with project_list. Read the entry TeX, its
   includes, related bibliography, Lean declarations, and Tojihimo/Kyogo cards
   with project_read as needed. When the Yulang workspace is available, consult
   spec/yumark.md, examples/README.md and relevant examples/yumark_article files
   before asking for manual attachments. Follow pagination. Give relative paths and the
   labels, theorem names, card IDs and revisions you actually read. Flag skipped
   inputs, unresolved macros, unavailable figures and references explicitly.
2. Respect the requested scope, including whole documents and slide decks. Preserve statement, assumptions,
   proof order, citation keys, label targets and links to original Lean names.
   Distinguish a checked theorem from a conjecture, a card or an unchecked proof.
   Never infer a Lean build or a successful typeset from reading text.
3. For a planning request, stop with a proposed first section and open questions.
   For a whole manuscript or Beamer presentation, use project_tex_document
   with the entry path and project_read revision. The reviewed .yu and .yu.map.json
   go beside the TeX entry (papers/talk.tex becomes papers/talk.yu). Use the
   returned draft.path. This conversion checks for a matching PDF locally,
   including output/. Only draft.reference_pdf.status "applied" means the
   layout was adjusted. Tell the user when the PDF is missing or could not be
   used. Never promise identical pages. Never overwrite existing work. Report pending blocks, literal
   formulas, and unresolved references. For a large proposal use the desktop
   TeX import panel. For a section request, list sections with project_tex_sections. After the user
   chooses a section, use project_tex_draft with the listed revision, its exact
   UTF-8 byte start, and a new folder name. This proposes main.yu and
   main.yu.map.json together. Existing Tojihimo units and Kyogo groups in the
   map are provenance only. No new correspondence is confirmed. If the source
   changed, list again. For a standalone manuscript without a source map use
   project_yumark. Use the project's Yumark conventions. Keep paragraphs independently
   editable. Do not copy executable TeX or invent translations for unknown commands.
   When draft.math is present, report converted and literal formula counts,
   generated definitions and uses, and the reasons for literal formulas.
   These counts are per occurrence. Avoid equating them with flagged items.
   For older maps omit those counts. Leave all originals untouched.
4. For corrections to saved files read the current .yu and relevant TeX
   and map records. Use project_edit to propose exact corrections to the .yu,
   preserving the original TeX and historical map. Use the actual review
   markers to locate unresolved blocks. Keep unverified claims unverified.
   For a file already saved, offer project_open with the user's target app.
   A proposal does not establish that the user saved or opened a file.
