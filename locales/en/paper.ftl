material-pdf-page-count =
    { $count ->
        [one] { $count } page
       *[other] { $count } pages
    }

pdf-diagnostics = PDF diagnostics
pdf-copy-diagnostics = Copy PDF diagnostics
pdf-load-failed = This PDF couldn’t be opened
pdf-password-protected = { $path } is password-protected. Open it in a PDF viewer that supports passwords.
pdf-open-external = Open in system viewer
pdf-loading = Loading PDF…
pdf-page-placeholder = Page { $page }
pdf-go-to-page = Go to page (⌘⌥G)
pdf-table-of-contents = Table of contents
pdf-previous-page = Previous page (PageUp)
pdf-next-page = Next page (PageDown)
pdf-zoom-out = Zoom out (⌘−)
pdf-reset-zoom = Reset zoom (⌘0)
pdf-zoom-in = Zoom in ({ $shortcut })
pdf-fit-width = Fit width
pdf-fit-page = Fit page
pdf-highlight = Highlight — pick a color (⌘⇧H)
pdf-area-highlight = Area highlight — drag a box over a region
pdf-find = Find (⌘F)
pdf-find-placeholder = Find…
pdf-searching = Searching…
pdf-no-results = No results
pdf-previous-match = Previous match (⇧⏎ / ⌘⇧G)
pdf-next-match = Next match (⏎ / ⌘G)
pdf-close-search = Close (Esc)
pdf-scroll-to-top = Scroll to top (Home)
pdf-highlight-label = Highlight
pdf-annotation-yellow = Yellow
pdf-annotation-green = Green
pdf-annotation-pink = Pink
pdf-annotation-note = Note (optional, save blank to remove it)
pdf-annotation-save = Save annotation
pdf-annotation-delete = Delete highlight
pdf-annotation-read-error = Saved PDF annotations could not be loaded.
pdf-annotation-save-error = The PDF annotation could not be saved. Your draft is still in the editor.
pdf-annotation-revision-changed = The PDF has been updated. This annotation will be saved for the version currently shown.

tex-build-version = Version: { $version }
tex-build-version-unknown = unavailable
tex-build-command = Command: { $command }
tex-build-fallback = Trying { $tool } because the previous tool could not start.
tex-build-start-error = Could not start { $tool }
tex-build-failed-detail = TeX build failed: { $detail }
tex-build-transcript = Full log: { $path }
