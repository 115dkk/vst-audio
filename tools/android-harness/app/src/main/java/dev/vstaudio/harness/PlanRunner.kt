package dev.vstaudio.harness

import android.content.Context
import android.os.Build
import android.os.SystemClock
import java.io.File
import java.io.RandomAccessFile
import java.util.concurrent.TimeUnit

/** The only command source is assets/plan.json inside this APK. No entry point
 * supplies a path, environment, argument or command. Child output is redirected
 * straight to disk, so a full pipe or inherited stdout cannot block the runner.
 */
internal class PlanRunner(private val context: Context) {
    val reportFile: File get() = File(context.filesDir, "vst-audio-harness-report.txt")

    fun run(log: (String) -> Unit = {}, status: (EntryResult) -> Unit = {}): RunResult {
        RandomAccessFile(File(context.filesDir, "harness.lock"), "rw").use { lockFile ->
            val lock = try { lockFile.channel.tryLock() } catch (_: java.nio.channels.OverlappingFileLockException) { null }
            if (lock == null) {
                val result = RunResult(emptyList(), 1, "Another harness run is active")
                log("Another harness run is active\n${result.summaryLines()}")
                return result // do not overwrite an active run's report
            }
            lock.use { return runLocked(log, status) }
        }
    }

    private fun extract(asset: String, destination: File, readOnly: Boolean = false) {
        val children = context.assets.list(asset) ?: error("Missing fixture asset $asset")
        if (children.isEmpty()) {
            destination.parentFile?.mkdirs()
            context.assets.open(asset).use { input -> destination.outputStream().use(input::copyTo) }
            // glibc worker/libraries/plugins are mapped as data, never exec'd.
            if (readOnly) android.system.Os.chmod(destination.path, 0x100) // 0400
        } else {
            check(destination.mkdirs() || destination.isDirectory)
            for (name in children) {
                require(name != "." && name != ".." && '/' !in name)
                extract("$asset/$name", File(destination, name), readOnly)
            }
        }
    }

    private fun runLocked(log: (String) -> Unit, status: (EntryResult) -> Unit): RunResult {
        val results = mutableListOf<EntryResult>()
        var total = 1 // malformed/missing plans must never produce a passing 0/0
        var glibcTotal = 0
        var fatal: String? = null
        val runDirectory = File(context.filesDir, "harness-run")
        var temporary: File? = null
        reportFile.outputStream().buffered().use { report ->
            fun write(text: String) {
                report.write((text + "\n").toByteArray(Charsets.UTF_8))
                report.flush()
                log(text)
            }
            try {
                val plan = context.assets.open("plan.json").bufferedReader().use { Plan.parse(it.readText()) }
                total = plan.size
                glibcTotal = plan.count { it.name.startsWith("glibc/") }
                val native = File(context.applicationInfo.nativeLibraryDir).canonicalFile
                write("vst-audio Android application-sandbox harness")
                write("sdk=${Build.VERSION.SDK_INT} targetSdk=${context.applicationInfo.targetSdkVersion} abi=${Build.SUPPORTED_ABIS.joinToString()}")
                write("nativeLibraryDir=$native")
                write("Plan invocations=$total; only APK assets supply commands and environment")
                if (runDirectory.exists()) check(runDirectory.deleteRecursively()) { "Cannot remove previous run output" }
                check(runDirectory.mkdirs())
                val fixtures = File(runDirectory, "fixtures")
                extract("fixtures", fixtures)
                if (glibcTotal > 0) {
                    val loader = File(native, "libvst_rtld.so").canonicalFile
                    check(loader.parentFile == native && loader.isFile && loader.canExecute()) { "Missing APK glibc loader" }
                    extract("glibc", File(fixtures, "glibc"), readOnly = true)
                }
                temporary = java.nio.file.Files.createTempDirectory(context.cacheDir.toPath(), "harness-").toFile()
                for ((index, entry) in plan.withIndex()) {
                    write("START ${index + 1}/$total ${entry.name}")
                    val output = File(runDirectory, "entry-${index + 1}.log")
                    val result = execute(entry, native, fixtures, temporary, output)
                    results += result
                    // Streaming copy, never load a complete entry/report into memory.
                    if (output.isFile) output.inputStream().use { it.copyTo(report) }
                    report.write('\n'.code)
                    write(result.line())
                    if (entry.name == "glibc/offline") write(realtimeFactorLine(result.realtimeFactor))
                    status(result)
                    if (result.error?.startsWith("Descendant cleanup failed") == true) {
                        error("Stopping plan because cleanup could not be verified")
                    }
                }
            } catch (error: Exception) {
                fatal = error.toString()
                write("HARNESS ERROR $fatal")
            } finally {
                temporary?.deleteRecursively()
            }
            val result = RunResult(results, total, fatal, reportAvailable = true, glibcTotal = glibcTotal)
            write(result.summaryLines())
            return result
        }
    }

    private fun execute(entry: PlanEntry, native: File, fixtures: File, tmp: File, output: File): EntryResult {
        val started = SystemClock.elapsedRealtime()
        Plan.blockedReason(entry)?.let {
            return EntryResult(entry.name, null, false, 0, "", it)
        }
        var process: java.lang.Process? = null
        var tree: ProcessTree? = null
        var exit: Int? = null
        var timedOut = false
        var error: String? = null
        try {
            val exe = Plan.executable(entry, native)
            tree = ProcessTree(native)
            val builder = ProcessBuilder(listOf(exe.path) + entry.args.map { Plan.substitute(it, native, fixtures, tmp) })
                .directory(tmp)
                .redirectErrorStream(true)
                .redirectOutput(output)
            // Do not inherit Termux paths, VST fixture modes, loader variables or
            // caller environment. Bionic library lookup uses system defaults.
            builder.environment().clear()
            builder.environment().putAll(entry.env.mapValues { Plan.substitute(it.value, native, fixtures, tmp) })
            process = builder.start()
            process.outputStream.close()
            val deadline = started + entry.timeoutSeconds * 1000
            while (true) {
                tree.sample()
                if (process.waitFor(50, TimeUnit.MILLISECONDS)) {
                    exit = process.exitValue()
                    break
                }
                if (SystemClock.elapsedRealtime() >= deadline) {
                    timedOut = true
                    break
                }
            }
        } catch (failure: Exception) {
            error = failure.toString()
        } finally {
            if (process != null) {
                val cleanup = tree?.cleanup(process)
                if (cleanup != null) error = "Descendant cleanup failed: $cleanup" + (error?.let { "; $it" } ?: "")
                if (!process.isAlive) exit = process.exitValue()
            }
        }
        val tail = readTail(output)
        if (exit == 0 && !timedOut && error == null && !hasExecutedTests(tail)) {
            error = "No nonempty successful libtest result; zero selected tests is not a pass"
        }
        val factor = if (entry.name == "glibc/offline") readRuntimeTierRealtimeFactor(output) else null
        if (entry.name == "glibc/offline" && factor == null && error == null && exit == 0 && !timedOut) {
            error = "Missing RUNTIME_TIER_PROCESS_SECONDS measurement; rebuild the offline executable"
        }
        return EntryResult(entry.name, exit, timedOut, SystemClock.elapsedRealtime() - started, tail, error, factor)
    }
}
