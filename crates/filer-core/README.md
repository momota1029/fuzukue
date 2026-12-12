# Filer core

The directory entry fields, sorting rules, column projection, and row-height
geometry were adapted from expos at `a73276287c79` with permission from
their author, Conashimi Momota, for reuse under this workspace's MIT or
Apache-2.0 terms. The source files were `src/directory.rs`, `src/sorting.rs`,
`src/rows_layout.rs`, `src/folder_view_preferences.rs`, and
`crates/virtual-list/src/virtual_list.rs`.

The entry key is supplied by the host application. Filesystem enumeration,
route and source identity, and rendering live in the host.
