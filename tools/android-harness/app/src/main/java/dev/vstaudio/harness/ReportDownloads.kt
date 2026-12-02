package dev.vstaudio.harness

import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Environment
import android.provider.MediaStore
import java.io.File

internal object ReportDownloads {
    private const val NAME = "vst-audio-harness-report.txt"

    fun save(context: Context, report: File): Uri {
        val resolver = context.contentResolver
        val collection = MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
        val folder = Environment.DIRECTORY_DOWNLOADS + "/"
        val previous = resolver.query(
            collection,
            arrayOf(MediaStore.Downloads._ID),
            "${MediaStore.Downloads.DISPLAY_NAME}=? AND ${MediaStore.Downloads.RELATIVE_PATH}=? AND ${MediaStore.Downloads.OWNER_PACKAGE_NAME}=?",
            arrayOf(NAME, folder, context.packageName), null,
        )?.use { cursor ->
            if (cursor.moveToFirst()) ContentUris.withAppendedId(collection, cursor.getLong(0)) else null
        }
        val values = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, NAME)
            put(MediaStore.Downloads.MIME_TYPE, "text/plain")
            put(MediaStore.Downloads.RELATIVE_PATH, folder)
            put(MediaStore.Downloads.IS_PENDING, 1)
        }
        // The query is scoped to this installation's owned downloads. Never
        // request consent to overwrite another application's or old install's file.
        val uri = if (previous != null) {
            resolver.update(previous, values, null, null)
            previous
        } else resolver.insert(collection, values) ?: error("Could not create Downloads report")
        try {
            val output = resolver.openOutputStream(uri, "wt") ?: error("Could not open Downloads report")
            output.use { target -> report.inputStream().use { it.copyTo(target) } }
            resolver.update(uri, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
            return uri
        } catch (error: Exception) {
            if (previous == null) resolver.delete(uri, null, null)
            else resolver.update(uri, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
            throw error
        }
    }
}
