package dev.labgui.remote

import android.content.ContentResolver
import android.content.Context
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.media.ExifInterface
import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import androidx.core.content.FileProvider
import java.io.ByteArrayInputStream
import java.io.File
import java.io.IOException
import java.io.SequenceInputStream

class CameraAttachmentProvider : FileProvider()

internal data class AttachmentSource(
    val uri: Uri, val imageOnly: Boolean, val capture: File? = null,
    // Compose carries the IME grant in this bundle. Keep it alive until staging finishes.
    val imeGrant: Bundle? = null,
)
internal data class PreparedAttachment(
    val file: File?,
    val name: String,
    val size: Long,
    val preview: Bitmap?,
    val previewTooLarge: Boolean = false,
    val uploadKey: String = java.util.UUID.randomUUID().toString().replace("-", ""),
)
internal class AttachmentFileException(val problem: AttachmentProblem) : IOException()

internal class AttachmentFiles(private val context: Context) {
    private val cache by lazy {
        File(context.cacheDir, "attachments").apply {
            mkdirs()
            deleteStaleAttachments(this)
        }
    }

    fun accepts(uri: Uri): Boolean {
        val authority = uri.authority?.substringAfterLast('@') ?: return false
        return uri.scheme == ContentResolver.SCHEME_CONTENT && authority.isNotEmpty() &&
            authority != context.packageName && !authority.startsWith("${context.packageName}.")
    }

    fun prepare(source: AttachmentSource, keepGoing: () -> Boolean): PreparedAttachment {
        var staged: File? = null
        var converted: File? = null
        try {
            val resolver = context.contentResolver
            val name = if (source.capture != null) "camera.jpg"
                else resolver.query(source.uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                    ?.use { cursor ->
                        val index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                        if (index >= 0 && cursor.moveToFirst()) cursor.getString(index) else null
                    }
            val mime = if (source.capture != null) "image/jpeg"
                else resolver.getType(source.uri)?.substringBefore(';')?.trim()?.lowercase()

            val file = source.capture ?: File.createTempFile("draft-", ".cache", cache)
            if (source.capture == null) staged = file
            val format = (source.capture?.inputStream() ?: resolver.openInputStream(source.uri)
                ?: throw AttachmentFileException(AttachmentProblem.Read)).use { input ->
                val header = ByteArray(64)
                var count = 0
                while (count < header.size) {
                    val read = input.read(header, count, header.size - count)
                    if (read == -1) break
                    count += read
                }
                val image = attachmentImage(header.copyOf(count))
                if (source.imageOnly && (image == null || !image.matchesMime(mime))) {
                    throw AttachmentFileException(AttachmentProblem.InvalidImage)
                }
                if (source.capture == null) {
                    val content = SequenceInputStream(ByteArrayInputStream(header, 0, count), input)
                    file.outputStream().use { output ->
                        copyAttachment(content, output) { bytes ->
                            if (!keepGoing()) throw java.util.concurrent.CancellationException()
                            if (file.usableSpace - bytes < FREE_ATTACHMENT_CACHE_BYTES) {
                                throw AttachmentFileException(AttachmentProblem.Storage)
                            }
                        }
                    }
                }
                image
            }

            // Keep image transformations bounded, and keep the original if no transformation is needed.
            val size = file.length()
            val location = if (format != null && size <= MAX_ATTACHMENT_IMAGE_PROCESSING_BYTES) {
                runCatching { locationExif(file, format) }.getOrNull()
            } else null
            val stored = if (format != null && location != null) {
                val output = File.createTempFile("draft-", ".cache", cache).also { converted = it }
                val extension = if (format == AttachmentImage.Jpeg) {
                    file.copyTo(output, overwrite = true)
                    val exif = ExifInterface(output.absolutePath)
                    gpsTags.forEach { exif.setAttribute(it, null) }
                    exif.saveAttributes()
                    format.extension
                } else convertImage(file, output)
                prepared(output, safeAttachmentName(name, extension), image = true)
            } else {
                prepared(file, safeAttachmentName(name, format?.extension), image = format != null)
            }
            if (stored.file == staged) staged = null
            if (stored.file == converted) converted = null
            if (stored.file != source.capture) source.capture?.delete()
            return stored
        } catch (error: Exception) {
            source.capture?.delete()
            if (generateSequence<Throwable>(error) { it.cause }.any {
                it is android.system.ErrnoException && it.errno in setOf(android.system.OsConstants.ENOSPC, android.system.OsConstants.EDQUOT)
            }) throw AttachmentFileException(AttachmentProblem.Storage)
            throw error
        } finally {
            staged?.delete()
            converted?.delete()
        }
    }

    private fun prepared(file: File, name: String, image: Boolean): PreparedAttachment {
        val size = file.length()
        val preview = if (image && size <= MAX_ATTACHMENT_PREVIEW_BYTES) {
            runCatching { decode(file, 120) }.getOrNull()
        } else null
        return PreparedAttachment(file, name, size, preview, image && size > MAX_ATTACHMENT_PREVIEW_BYTES)
    }

    private fun locationExif(file: File, format: AttachmentImage): ExifInterface? {
        if (format == AttachmentImage.Gif || format == AttachmentImage.Bmp) return null
        val exif = ExifInterface(file.absolutePath)
        return exif.takeIf {
            listOf(
                ExifInterface.TAG_GPS_LATITUDE, ExifInterface.TAG_GPS_LONGITUDE, ExifInterface.TAG_GPS_ALTITUDE,
                ExifInterface.TAG_GPS_DEST_LATITUDE, ExifInterface.TAG_GPS_DEST_LONGITUDE,
                ExifInterface.TAG_GPS_AREA_INFORMATION, ExifInterface.TAG_GPS_PROCESSING_METHOD,
            ).any { tag -> exif.getAttribute(tag) != null }
        }
    }

    private fun convertImage(input: File, output: File): String {
        // Decode a bounded-size bitmap, applying orientation and leaving the source EXIF behind.
        val bitmap = decode(input, 3500)
        try {
            val alpha = bitmap.hasAlpha()
            val format = if (alpha) Bitmap.CompressFormat.PNG else Bitmap.CompressFormat.JPEG
            output.outputStream().use {
                if (!bitmap.compress(format, 92, it)) throw AttachmentFileException(AttachmentProblem.InvalidImage)
            }
            return if (alpha) "png" else "jpg"
        } finally {
            bitmap.recycle()
        }
    }

    private fun decode(file: File, maxEdge: Int?): Bitmap = try {
        ImageDecoder.decodeBitmap(ImageDecoder.createSource(file)) { decoder, info, _ ->
            val (width, height) = info.size.width to info.size.height
            if (maxEdge != null) {
                val (w, h) = fitAttachmentImage(width, height, maxEdge)
                decoder.setTargetSize(w, h)
            } else if (width.toLong() * height > 16_000_000L) {
                throw AttachmentFileException(AttachmentProblem.ImageDimensions)
            }
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
        }
    } catch (_: ImageDecoder.DecodeException) {
        throw AttachmentFileException(AttachmentProblem.InvalidImage)
    }
}

private val gpsTags = listOf(
    "GPSVersionID", "GPSLatitudeRef", "GPSLatitude", "GPSLongitudeRef", "GPSLongitude",
    "GPSAltitudeRef", "GPSAltitude", "GPSTimeStamp", "GPSSatellites", "GPSStatus", "GPSMeasureMode",
    "GPSDOP", "GPSSpeedRef", "GPSSpeed", "GPSTrackRef", "GPSTrack", "GPSImgDirectionRef",
    "GPSImgDirection", "GPSMapDatum", "GPSDestLatitudeRef", "GPSDestLatitude", "GPSDestLongitudeRef",
    "GPSDestLongitude", "GPSDestBearingRef", "GPSDestBearing", "GPSDestDistanceRef", "GPSDestDistance",
    "GPSProcessingMethod", "GPSAreaInformation", "GPSDateStamp", "GPSDifferential", "GPSHPositioningError",
)

internal fun cameraAuthority(context: Context) = "${context.packageName}.composer-camera"

internal fun createCameraAttachment(context: Context): File =
    File.createTempFile("photo-", ".jpg", File(context.cacheDir, "composer-camera").apply {
        mkdirs()
        deleteStaleAttachments(this)
    })

private fun deleteStaleAttachments(dir: File) {
    val stale = System.currentTimeMillis() - 24 * 60 * 60 * 1000L
    dir.listFiles()?.filter { it.lastModified() < stale }?.forEach { it.delete() }
}
