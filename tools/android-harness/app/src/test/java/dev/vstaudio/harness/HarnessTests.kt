package dev.vstaudio.harness

import java.io.File

/** Dependency-free JVM unit tests invoked by :app:testDebugUnitTest. */
fun main() {
    var checks = 0
    fun test(name: String, body: () -> Unit) {
        body()
        checks++
        println("PASS $name")
    }
    fun rejects(body: () -> Unit) {
        check(runCatching(body).isFailure) { "Expected rejection" }
    }
    val json = """[{"name":"native","exe":"libtest_native.so",
        "args":["--ignored","--test-threads=1","--skip","third_party_vst3"],
        "env":{"VST_AUDIO_WORKER":"${'$'}{NATIVE}/libvst_audio_worker.so","TMPDIR":"${'$'}{TMP}"},
        "timeoutSeconds":300}]"""
    val glibcJson = """[{"name":"glibc/offline","exe":"libtest_offline.so",
        "args":["--ignored","--nocapture","--test-threads=1"],
        "env":{"VST_AUDIO_WORKER":"${'$'}{NATIVE}/libvst_audio_worker.so","TMPDIR":"${'$'}{TMP}",
        "VST_AUDIO_RUNTIME":"glibc",
        "VST_AUDIO_RUNTIME_WORKER":"[\"${'$'}{NATIVE}/libvst_rtld.so\", \"--inhibit-cache\", \"--library-path\", \"${'$'}{FILES}/glibc/lib\", \"${'$'}{FILES}/glibc/worker\"]",
        "VST_AUDIO_TEST_VST2":"${'$'}{FILES}/glibc/Matrix.vst3/Contents/aarch64-linux/Matrix.so",
        "VST_AUDIO_TEST_VST3":"${'$'}{FILES}/glibc/Matrix.vst3",
        "VST_AUDIO_ADVANCED_VST2":"${'$'}{FILES}/glibc/Advanced.vst3/Contents/aarch64-linux/Advanced.so",
        "VST_AUDIO_ADVANCED_VST3":"${'$'}{FILES}/glibc/Advanced.vst3"},"timeoutSeconds":300}]"""
    test("parse the actual staged plan") {
        val staged = Plan.parse(File(checkNotNull(System.getProperty("harness.planFile"))).readText())
        val glibcCount = staged.count { it.name.startsWith("glibc/") }
        check(glibcCount == 0 || glibcCount == 2)
        check(staged.size == 22 + glibcCount)
        check(staged.count { Plan.blockedReason(it) != null } == 2)
    }
    test("substitute inside the fixed JSON runtime command") {
        val entry = Plan.parse(glibcJson).single()
        val expanded = Plan.substitute(entry.env.getValue("VST_AUDIO_RUNTIME_WORKER"), File("/apk/with spaces"), File("/private/files"), File("/cache/new"))
        check(Plan.runtimeCommand(expanded) == listOf(
            "/apk/with spaces/libvst_rtld.so", "--inhibit-cache", "--library-path",
            "/private/files/glibc/lib", "/private/files/glibc/worker",
        ))
        check("libvst_rtld.so" in Plan.executables)
    }
    test("reject paths that could corrupt a JSON command") {
        val command = Plan.parse(glibcJson).single().env.getValue("VST_AUDIO_RUNTIME_WORKER")
        for (bad in listOf("/path/quote\"", "/path/back\\slash", "/path/new\nline", "/path/tab\t")) {
            rejects { Plan.substitute(command, File(bad), File("/files"), File("/cache")) }
            rejects { Plan.substitute(command, File("/native"), File(bad), File("/cache")) }
            rejects { Plan.substitute(command, File("/native"), File("/files"), File(bad)) }
        }
    }
    test("reject changed loader command and mismatched runtime entries") {
        for (bad in listOf(
            glibcJson.replace("/libvst_rtld.so", "/other.so"),
            glibcJson.replace("--inhibit-cache", "--help"),
            glibcJson.replace("/glibc/worker", "/glibc/../worker"),
            glibcJson.replace("glibc/offline", "offline"),
            glibcJson.replace("libtest_offline.so", "libtest_native.so"),
            glibcJson.replace("aarch64-linux/Matrix.so", "aarch64-linux/Other.so"),
            glibcJson.replace("--nocapture", "--list"),
        )) rejects { Plan.parse(bad) }
    }
    test("parse schema, args and environment") {
        val entry = Plan.parse(json).single()
        check(entry.name == "native")
        check(entry.exe == "libtest_native.so")
        check(entry.timeoutSeconds == 300L)
        check(entry.args == listOf("--ignored", "--test-threads=1", "--skip", "third_party_vst3"))
        check(entry.env["TMPDIR"] == "\${TMP}")
    }
    test("reject empty, malformed and trailing JSON") {
        listOf("[]", "{}", "[", json + "[]", json.replace("300", "0300"), json.replace("300", "3.5"))
            .forEach { rejects { Plan.parse(it) } }
    }
    test("reject traversal and unaudited executables") {
        listOf("../libtest_native.so", "/system/bin/sh", "libtest_unknown.so", "libvst_audio_worker.so")
            .forEach { path -> rejects { Plan.parse(json.replace("libtest_native.so", path)) } }
    }
    test("reject duplicate keys and duplicate invocation names") {
        rejects { Plan.parse(json.replace("\"name\":\"native\"", "\"name\":\"native\",\"name\":\"again\"")) }
        rejects { Plan.parse("[${json.trim().removePrefix("[").removeSuffix("]")},${json.trim().removePrefix("[").removeSuffix("]")}]") }
    }
    test("reject invalid env, placeholders and timeouts") {
        for (bad in listOf(
            json.replace("TMPDIR", "LD_PRELOAD"), json.replace("\${TMP}", "\${OUTSIDE}"),
            json.replace("\${TMP}", "\${TMP"), json.replace("300", "0"), json.replace("300", "3601"),
            json.replace("\${NATIVE}/libvst_audio_worker.so", "/system/bin/sh"),
        )) rejects { Plan.parse(bad) }
    }
    test("substitution preserves spaces and performs one pass") {
        val native = File("/apk/with spaces/\${TMP}")
        val value = Plan.substitute("\${NATIVE}/x|\${FILES}|\${TMP}", native, File("/files"), File("/cache/new"))
        check(value == "/apk/with spaces/\${TMP}/x|/files|/cache/new")
        rejects { Plan.substitute("\${HOME}", native, native, native) }
    }
    test("known external-command suites are blocked") {
        val native = Plan.parse(json).single()
        check(Plan.blockedReason(native) == null)
        check(Plan.blockedReason(native.copy(exe = "libtest_processes.so"))!!.startsWith("BLOCKED:"))
        check(Plan.blockedReason(native.copy(exe = "libtest_runtime.so"))!!.startsWith("BLOCKED:"))
    }
    val good = EntryResult("native", 0, false, 123, "")
    test("result formatting records status and duration") {
        check(good.line() == "PASS native exit=0 timeout=false durationMs=123")
        check(!good.copy(exitCode = 139).passed)
        check(!good.copy(timedOut = true).passed)
        check(!good.copy(error = "capture failed").passed)
        check(good.copy(exitCode = null).line().startsWith("FAIL native exit=none"))
    }
    test("summary and instrumentation result code") {
        val success = RunResult(listOf(good), 1)
        check(success.summary() == "HARNESS PASSED 1/1" && success.resultCode == -1)
        val failed = RunResult(listOf(good, good.copy(exitCode = 1)), 2)
        check(failed.summary() == "HARNESS PASSED 1/2" && failed.resultCode == 0)
        check(!RunResult(emptyList(), 0).passed)
        check(!RunResult(listOf(good), 2).passed)
        check(!success.copy(fatal = "report write failed").passed)
    }
    test("glibc summary counts planned invocations even after an early failure") {
        val glibc = good.copy(name = "glibc/offline")
        val result = RunResult(listOf(good, glibc), 3, glibcTotal = 2)
        check(result.glibcSummary() == "HARNESS GLIBC PASSED 1/2" && !result.glibcPassed)
        val complete = RunResult(listOf(good.copy(exitCode = 1), glibc, glibc.copy(name = "glibc/native")), 3, glibcTotal = 2)
        check(complete.glibcPassed && !complete.passed)
        check(complete.summaryLines() == "HARNESS PASSED 2/3\nHARNESS GLIBC PASSED 2/2")
        check(!complete.copy(fatal = "report failed").glibcPassed)
        check(RunResult(emptyList(), 1).glibcSummary() == "HARNESS GLIBC PASSED 0/0")
        check(!RunResult(emptyList(), 1).glibcPassed)
    }
    test("runtime measurement is seconds divided by ten with stable formatting") {
        check(runtimeTierRealtimeFactor("RUNTIME_TIER_PROCESS_SECONDS 0.890000000\n") == 0.089)
        check(runtimeTierRealtimeFactor("RUNTIME_TIER_PROCESS_SECONDS NaN\n") == null)
        check(runtimeTierRealtimeFactor("RUNTIME_TIER_PROCESS_SECONDS -1\n") == null)
        check(runtimeTierRealtimeFactor("RUNTIME_TIER_PROCESS_SECONDS 0.89garbage\n") == null)
        check(runtimeTierRealtimeFactor("no timing marker") == null)
        val locale = java.util.Locale.getDefault()
        try {
            java.util.Locale.setDefault(java.util.Locale.GERMANY)
            check(realtimeFactorLine(0.089) == "HARNESS GLIBC REALTIME_FACTOR 0.089000000")
            check(realtimeFactorLine(null) == "HARNESS GLIBC REALTIME_FACTOR n/a")
        } finally { java.util.Locale.setDefault(locale) }
    }
    test("measurement survives chunk boundaries and output longer than the tail") {
        val file = File.createTempFile("harness-timing-", ".log", File(checkNotNull(System.getProperty("harness.testTmp"))))
        try {
            file.writeText(" ".repeat(4080) + "RUNTIME_TIER_PROCESS_SECONDS 0.890000000\n" + "x".repeat(TAIL_BYTES * 2))
            check(runtimeTierRealtimeFactor(readTail(file)) == null)
            check(readRuntimeTierRealtimeFactor(file) == 0.089)
        } finally { file.delete() }
    }
    test("zero tests and missing libtest summaries never pass") {
        check(hasExecutedTests("test result: ok. 2 passed; 0 failed;"))
        check(!hasExecutedTests("test result: ok. 0 passed; 0 failed;"))
        check(!hasExecutedTests("test result: FAILED. 2 passed; 1 failed;"))
        check(!hasExecutedTests("test result: ok. 2 passed; 0 failed;\ntest result: ok. 0 passed; 0 failed;"))
        check(!hasExecutedTests(""))
    }
    test("output tail is bounded to the last 64 KiB") {
        val file = File.createTempFile("harness-output-", ".log", File(checkNotNull(System.getProperty("harness.testTmp"))))
        try {
            file.writeBytes(ByteArray(TAIL_BYTES * 2) { 'a'.code.toByte() } + "end".toByteArray())
            val tail = readTail(file)
            check(tail.toByteArray().size == TAIL_BYTES && tail.endsWith("end"))
        } finally { file.delete() }
    }
    println("JVM unit tests passed: $checks/$checks")
}
