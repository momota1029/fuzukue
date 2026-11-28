package dev.labgui.remote

import org.junit.Assert.*
import org.junit.Test

class SharedContentTest {
    @Test fun plainTextPrefillsTheComposer() {
        val share = parseSharedContent(SHARE_SEND, "Read this", emptySequence(), emptySequence())
        assertEquals(SharedContent(text = "Read this"), share)
    }

    @Test fun sharedFilesCanAlsoCarryACaption() {
        val share = parseSharedContent(SHARE_SEND, "Dataset", sequenceOf("content://files/data.bin"), emptySequence())
        assertEquals(SharedContent("Dataset", listOf("content://files/data.bin")), share)
    }

    @Test fun multipleFilesKeepStreamThenClipOrderWithoutDuplicates() {
        val share = parseSharedContent(
            SHARE_SEND_MULTIPLE, "  ",
            sequenceOf("content://files/a", "file:///private", "content://files/b"),
            sequenceOf("content://files/b", "content://files/c"),
        )
        assertEquals(SharedContent(files = listOf("content://files/a", "content://files/b", "content://files/c")), share)
        assertNull(parseSharedContent("VIEW", "Other intent", emptySequence(), emptySequence()))
    }

    @Test fun sharePreservesOneOverflowItemSoTheComposerCanShowTheLimit() {
        val files = (1..20).asSequence().map { "content://files/$it" }
        val share = parseSharedContent(SHARE_SEND_MULTIPLE, null, files, emptySequence())!!
        assertEquals(MAX_ATTACHMENTS + 1, share.files.size)
        assertEquals(MAX_ATTACHMENTS + 1, share.merge(SharedContent(files = listOf("content://files/21"))).files.size)
    }
}
