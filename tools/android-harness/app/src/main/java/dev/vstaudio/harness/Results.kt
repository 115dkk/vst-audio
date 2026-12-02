package dev.vstaudio.harness

import java.io.File
import java.io.RandomAccessFile

internal const val TAIL_BYTES = 64 * 1024

internal data class EntryResult(
    val name: String,
    val exitCode: Int?,
    val timedOut: Boolean,
    val durationMillis: Long,
    val tail: String,
    val error: String? = null,
) {
    val passed: Boolean get() = exitCode == 0 && !timedOut && error == null
    fun line(): String = "${if (passed) "PASS" else "FAIL"} $name " +
        "exit=${exitCode ?: "none"} timeout=$timedOut durationMs=$durationMillis" +
        (error?.let { " error=${it.replace('\n', ' ').replace('\r', ' ')}" } ?: "")
}

internal data class RunResult(
    val entries: List<EntryResult>,
    val total: Int,
    val fatal: String? = null,
    val reportAvailable: Boolean = false,
) {
    val passedCount: Int get() = entries.count { it.passed }
    val passed: Boolean get() = fatal == null && total > 0 && entries.size == total && passedCount == total
    // Android Activity.RESULT_OK is -1, RESULT_CANCELED is 0. Keep Android out of JVM tests.
    val resultCode: Int get() = if (passed) -1 else 0
    fun summary(): String = "HARNESS PASSED $passedCount/$total"
}

internal fun readTail(file: File): String {
    if (!file.isFile) return ""
    return RandomAccessFile(file, "r").use { input ->
        val size = minOf(input.length(), TAIL_BYTES.toLong()).toInt()
        input.seek(input.length() - size)
        val bytes = ByteArray(size)
        input.readFully(bytes)
        bytes.toString(Charsets.UTF_8)
    }
}

internal fun hasExecutedTests(tail: String): Boolean {
    val summary = Regex("test result: ok\\. ([0-9]+) passed;").findAll(tail).lastOrNull()
    return summary != null && summary.groupValues[1].toLong() > 0
}
