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
    test("parse the actual staged plan") {
        val staged = Plan.parse(File(checkNotNull(System.getProperty("harness.planFile"))).readText())
        check(staged.size == 22)
        check(staged.count { Plan.blockedReason(it) != null } == 2)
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
