package dev.labgui.remote

import org.junit.Assert.*
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream

class AttachmentRulesTest {
    @Test fun chunkOffsetsWorkPastFourGiB() {
        val size = 5L * 1024 * 1024 * 1024 + 3
        val cursor = UploadCursor(size, size - ATTACHMENT_CHUNK_BYTES - 3)
        assertEquals(ATTACHMENT_CHUNK_BYTES, cursor.chunkSize)
        assertFalse(cursor.finalChunk)
        assertNull(cursor.acknowledge(cursor.offset))
        assertNull(cursor.acknowledge(cursor.end + 1))
        val last = cursor.acknowledge(cursor.end)!!
        assertTrue(last.finalChunk)
        assertEquals(3, last.chunkSize)
        assertEquals(size, last.end)
        assertNull(last.acknowledge(size))
        assertTrue(UploadCursor(0).finalChunk)
        assertEquals(0, UploadCursor(0).chunkSize)
        assertThrows(IllegalArgumentException::class.java) { UploadCursor(size, size + 1) }
    }

    @Test fun copyChecksSpaceOrCancellationBeforeEachBoundedWrite() {
        val source = ByteArrayInputStream(ByteArray(128 * 1024 + 1))
        val output = ByteArrayOutputStream()
        val seen = mutableListOf<Int>()
        copyAttachment(source, output) { seen.add(it) }
        assertEquals(listOf(64 * 1024, 64 * 1024, 1), seen)
        assertEquals(128 * 1024 + 1, output.size())
        val stopped = ByteArrayOutputStream()
        assertThrows(IllegalStateException::class.java) {
            copyAttachment(ByteArrayInputStream(byteArrayOf(1)), stopped) { error("cancel") }
        }
        assertEquals(0, stopped.size())
    }

    @Test fun attachmentNamesFitTheServersUtf8ComponentRule() {
        for (name in listOf("../secret", "a/b", "a\\b", "C:secret", ".hidden", "a\u0000", "画".repeat(81))) {
            assertFalse(name, validAttachmentName(name))
            assertTrue(name, validAttachmentName(safeAttachmentName(name)))
        }
        val name = safeAttachmentName("画像📷".repeat(30) + ".jpeg", "jpg")
        assertTrue(validAttachmentName(name))
        assertTrue(name.endsWith(".jpg"))
        assertFalse(name.contains('\uFFFD'))
        assertTrue(validInboxPath("inbox/2026-11-23/$name"))
        assertFalse(validInboxPath("inbox/2026-11-23/../$name"))
    }

    @Test fun imageScalingKeepsTheAspectRatioAndAtLeastOnePixel() {
        assertEquals(3500 to 1750, fitAttachmentImage(8000, 4000, 3500))
        assertEquals(1 to 120, fitAttachmentImage(1, 30_000, 120))
        assertEquals(50 to 80, fitAttachmentImage(50, 80, 120))
    }

    @Test fun imageMagicMustAgreeWithTheProviderMimeType() {
        val png = attachmentImage(byteArrayOf(-119, 80, 78, 71, 13, 10, 26, 10))
        assertEquals(AttachmentImage.Png, png)
        assertTrue(png!!.matchesMime("image/*"))
        assertTrue(png.matchesMime("application/octet-stream"))
        assertFalse(png.matchesMime("image/jpeg"))
        assertFalse(png.matchesMime("application/pdf"))
        assertNull(attachmentImage("%PDF-1.7".toByteArray()))
        assertNull(attachmentImage("<svg>".toByteArray()))
    }

    @Test fun uploadTransitionsRequireValidProgressAndCompletionAndAllowRetryAndRemoval() {
        val pending = AttachmentStatus.Pending
        val size = ATTACHMENT_CHUNK_BYTES + 45L
        val start = pending.advance(AttachmentEvent.Start(size))!!
        assertEquals(AttachmentStatus.Uploading(UploadCursor(size)), start)
        val failed = AttachmentStatus.Failed(AttachmentProblem.Upload)
        assertEquals(failed, start.advance(AttachmentEvent.Progress(size)))
        assertEquals(failed, start.advance(AttachmentEvent.Uploaded("inbox/2026-11-23/a.png")))
        assertEquals(AttachmentStatus.Done("inbox/2026-11-23/a.png"),
            start.advance(AttachmentEvent.Uploaded("inbox/2026-11-23/a.png", recovered = true)))
        assertEquals(pending, failed.advance(AttachmentEvent.Retry))
        val disconnected = start.advance(AttachmentEvent.Fail(AttachmentProblem.Disconnected))!!
        assertEquals(pending, disconnected.advance(AttachmentEvent.Retry))
        val last = start.advance(AttachmentEvent.Progress(ATTACHMENT_CHUNK_BYTES.toLong()))!!
        assertEquals(failed, last.advance(AttachmentEvent.Uploaded(null)))
        assertEquals(failed, last.advance(AttachmentEvent.Uploaded("../a.png")))
        val done = last.advance(AttachmentEvent.Uploaded("inbox/2026-11-23/a.png"))!!
        assertEquals(AttachmentStatus.Done("inbox/2026-11-23/a.png"), done)
        assertEquals(done, done.advance(AttachmentEvent.Fail(AttachmentProblem.Disconnected)))
        val invalid = pending.advance(AttachmentEvent.Fail(AttachmentProblem.InvalidImage))!!
        assertEquals(invalid, invalid.advance(AttachmentEvent.Retry))
        listOf(pending, start, done, failed).forEach { assertNull(it.advance(AttachmentEvent.Remove)) }
    }

    @Test fun composerPromotesStopOnlyDuringAnEmptyRunningTurn() {
        assertEquals(ComposerActions(false, false, false), composerActions(false, true, false, false, true))
        assertEquals(ComposerActions(true, false, false), composerActions(true, true, false, false, true))
        assertEquals(ComposerActions(false, true, true), composerActions(true, true, true, false, true))
        assertEquals(ComposerActions(false, true, false), composerActions(true, true, true, true, false))
        assertEquals(ComposerActions(false, true, false), composerActions(true, false, true, false, true))
        assertEquals(ComposerActions(false, false, true), composerActions(false, true, false, true, true))
        assertEquals(ComposerActions(false, false, false), composerActions(false, true, false, true, false))
    }
}
