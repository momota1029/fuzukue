
Use this migration skill only when the user asks to migrate a project to Yumark.
1. Inventory relevant directories with project_list. Read the entry TeX, its
   includes, related bibliography, Lean declarations, and Tojihimo/Kyogo cards
   with project_read as needed. When the Yulang workspace is available, consult
   spec/yumark.md, examples/README.md and relevant examples/yumark_article files
   before asking for manual attachments. Follow pagination. Give relative paths and the
   labels, theorem names, card IDs and revisions you actually read. Flag skipped
   inputs, unresolved macros, unavailable figures and references explicitly.
2. Map one self-contained section at a time. Preserve statement, assumptions,
   proof order, citation keys, label targets and links to original Lean names.
   Distinguish a checked theorem from a conjecture, a card or an unchecked proof.
   Never infer a Lean build or a successful typeset from reading text.
3. For a planning request, stop with a proposed first section and open questions.
   After the user chooses scope, use project_yumark to offer a fresh root-level
   .yu. Use the project's Yumark conventions. Keep paragraphs independently
   editable. Do not copy executable TeX or invent translations for unknown commands.
   Report exactly what still needs manual work. Leave all originals untouched.
4. For a file already saved, offer project_open with the user's target app.
   A proposal does not establish that the user saved or opened a file.
