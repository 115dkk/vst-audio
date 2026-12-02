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
    val realtimeFactor: Double? = null,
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
    val glibcTotal: Int = 0,
) {
    val passedCount: Int get() = entries.count { it.passed }
    val passed: Boolean get() = fatal == null && total > 0 && entries.size == total && passedCount == total
    // Android Activity.RESULT_OK is -1, RESULT_CANCELED is 0. Keep Android out of JVM tests.
    val resultCode: Int get() = if (passed) -1 else 0
    fun summary(): String = "HARNESS PASSED $passedCount/$total"
    val glibcPassedCount: Int get() = entries.count { it.name.startsWith("glibc/") && it.passed }
    val glibcPassed: Boolean get() = fatal == null && glibcTotal > 0 && glibcPassedCount == glibcTotal
    fun glibcSummary(): String = "HARNESS GLIBC PASSED $glibcPassedCount/$glibcTotal"
    fun summaryLines(): String = summary() + "\n" + glibcSummary()
}

internal fun realtimeFactorLine(factor: Double?): String = "HARNESS GLIBC REALTIME_FACTOR " +
    (factor?.let { String.format(java.util.Locale.ROOT, "%.9f", it) } ?: "n/a")

internal fun runtimeTierRealtimeFactor(text: String): Double? {
    val match = Regex("(?:^|\\s)RUNTIME_TIER_PROCESS_SECONDS ([0-9]+(?:\\.[0-9]+)?)(?=\\s)")
        .findAll(text).lastOrNull() ?: return null
    val seconds = match.groupValues[1].toDoubleOrNull() ?: return null
    return (seconds / 10.0).takeIf { it.isFinite() }
}

internal fun readRuntimeTierRealtimeFactor(file: File): Double? {
    if (!file.isFile) return null
    // The marker may precede the last 64 KiB. Scan the entire output with bounded
    // chunks instead of loading a full file or an arbitrarily long line.
    return file.bufferedReader().use { reader ->
        val buffer = CharArray(4096)
        var carry = ""
        var factor: Double? = null
        while (true) {
            val count = reader.read(buffer)
            if (count < 0) break
            val chunk = carry + String(buffer, 0, count)
            runtimeTierRealtimeFactor(chunk)?.let { factor = it }
            carry = chunk.takeLast(256)
        }
        runtimeTierRealtimeFactor(carry + "\n") ?: factor
    }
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
