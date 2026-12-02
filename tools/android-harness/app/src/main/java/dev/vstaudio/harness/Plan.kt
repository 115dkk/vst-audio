package dev.vstaudio.harness

import java.io.File

internal data class PlanEntry(
    val name: String,
    val exe: String,
    val args: List<String>,
    val env: Map<String, String>,
    val timeoutSeconds: Long,
)

internal object Plan {
    private val suites = setOf(
        "offline", "native", "processes", "load_task", "latency", "supervision",
        "runtime", "application", "features", "long_callbacks", "stress", "scheduling",
        "vst3_hardening", "vst2_hardening",
    )
    val executables = suites.map { "libtest_$it.so" }.toSet() + setOf("libvst_audio_worker.so", "libvst_rtld.so")
    private val glibcCommand = listOf(
        "\${NATIVE}/libvst_rtld.so", "--inhibit-cache", "--library-path",
        "\${FILES}/glibc/lib", "\${FILES}/glibc/worker",
    )
    private val glibcFixtures = mapOf(
        "VST_AUDIO_TEST_VST2" to "\${FILES}/glibc/Matrix.vst3/Contents/aarch64-linux/Matrix.so",
        "VST_AUDIO_TEST_VST3" to "\${FILES}/glibc/Matrix.vst3",
        "VST_AUDIO_ADVANCED_VST2" to "\${FILES}/glibc/Advanced.vst3/Contents/aarch64-linux/Advanced.so",
        "VST_AUDIO_ADVANCED_VST3" to "\${FILES}/glibc/Advanced.vst3",
    )

    fun runtimeCommand(value: String): List<String> =
        (Json(value).read() as? List<*>)?.map { it as? String ?: error("Runtime command must contain strings") }
            ?: error("Runtime command must be a JSON array")

    private fun validateRuntime(entry: PlanEntry) {
        if (entry.name.startsWith("glibc/")) {
            require(entry.name in setOf("glibc/offline", "glibc/native")) { "Unknown glibc invocation" }
            val suite = entry.name.removePrefix("glibc/")
            require(entry.exe == "libtest_$suite.so") { "Wrong glibc test executable" }
            val filters = if (suite == "native") listOf("runtime_tier_matrix_numeric_audio") else emptyList()
            require(entry.args == filters + listOf("--ignored", "--nocapture", "--test-threads=1")) { "Wrong glibc test arguments" }
            require(entry.env["VST_AUDIO_RUNTIME"] == "glibc") { "Missing glibc runtime" }
            require(runtimeCommand(entry.env["VST_AUDIO_RUNTIME_WORKER"] ?: error("Missing glibc command")) == glibcCommand) {
                "Only the packed glibc loader and fixed worker prefix are allowed"
            }
            require(glibcFixtures.all { (key, value) -> entry.env[key] == value }) { "Wrong glibc fixtures" }
        } else {
            require("VST_AUDIO_RUNTIME" !in entry.env && "VST_AUDIO_RUNTIME_WORKER" !in entry.env) { "Runtime command outside glibc plan" }
        }
    }

    fun blockedReason(entry: PlanEntry): String? = when (entry.exe) {
        "libtest_processes.so" -> "BLOCKED: processes uses external ps/kill and fixture /bin/sleep; Rust changes required"
        "libtest_runtime.so" -> "BLOCKED: runtime invokes external kill (and may falsely pass when kill is missing); Rust changes required"
        else -> null
    }

    fun parse(text: String): List<PlanEntry> {
        require(text.length <= 1024 * 1024) { "Plan exceeds 1 MiB" }
        val array = Json(text).read() as? List<*> ?: error("Plan must be an array")
        require(array.isNotEmpty() && array.size <= 128) { "Plan must have 1..128 entries" }
        val names = mutableSetOf<String>()
        return array.map { value ->
            val obj = value as? Map<*, *> ?: error("Entry must be an object")
            require(obj.keys == setOf("name", "exe", "args", "env", "timeoutSeconds")) { "Unexpected entry fields" }
            val name = obj["name"] as? String ?: error("Missing name")
            val exe = obj["exe"] as? String ?: error("Missing exe")
            require(name.isNotBlank() && name.length <= 512 && name.none { it < ' ' } && names.add(name)) { "Invalid or duplicate name" }
            require(exe in executables && exe.startsWith("libtest_")) { "Executable is not an audited suite" }
            val args = (obj["args"] as? List<*>)?.map { it as? String ?: error("Argument must be a string") }
                ?: error("Missing args")
            require(args.size <= 64 && args.all { it.length <= 4096 && '\u0000' !in it }) { "Invalid args" }
            val env = (obj["env"] as? Map<*, *>)?.entries?.associate { (key, v) ->
                val k = key as? String ?: error("Environment key must be a string")
                val s = v as? String ?: error("Environment value must be a string")
                require(k.matches(Regex("(?:VST_AUDIO_[A-Z0-9_]+|TMPDIR|TMP|TEMP)")) && '\u0000' !in s) { "Invalid environment" }
                validatePlaceholders(s)
                k to s
            } ?: error("Missing env")
            require(env["VST_AUDIO_WORKER"] == "\${NATIVE}/libvst_audio_worker.so") { "Worker must be APK native executable" }
            require(env["TMPDIR"] == "\${TMP}") { "TMPDIR must be private cache directory" }
            args.forEach(::validatePlaceholders)
            val timeout = obj["timeoutSeconds"] as? Long ?: error("Timeout must be an integer")
            require(timeout in 1..3600) { "Timeout must be 1..3600 seconds" }
            PlanEntry(name, exe, args, env, timeout).also(::validateRuntime)
        }
    }

    private val placeholder = Regex("\\$\\{([^}]+)\\}")
    private fun validatePlaceholders(value: String) {
        require(placeholder.findAll(value).all { it.groupValues[1] in setOf("NATIVE", "FILES", "TMP") }) { "Unknown placeholder" }
        require("\${" !in placeholder.replace(value, "")) { "Unclosed placeholder" }
    }

    fun substitute(value: String, native: File, fixtures: File, temporary: File): String {
        validatePlaceholders(value)
        val paths = mapOf("NATIVE" to native.absolutePath, "FILES" to fixtures.absolutePath, "TMP" to temporary.absolutePath)
        // These paths are also substituted inside VST_AUDIO_RUNTIME_WORKER's
        // JSON strings. Reject JSON-special/control characters rather than
        // permit a path to alter the fixed loader command or break its parsing.
        require(paths.values.all { path -> path.none { it == '"' || it == '\\' || it < ' ' } }) {
            "Paths containing quotes, backslashes or control characters are not supported"
        }
        // One pass: a substituted path is never interpreted as another placeholder.
        return placeholder.replace(value) { paths.getValue(it.groupValues[1]) }
    }

    fun executable(entry: PlanEntry, native: File): File {
        require(entry.exe in executables && entry.exe.startsWith("libtest_"))
        val file = File(native, entry.exe).canonicalFile
        require(file.parentFile == native.canonicalFile && file.isFile && file.canExecute()) {
            "Missing or non-executable APK native payload: ${entry.exe}"
        }
        return file
    }
}

/** Small strict JSON reader for the packed schema; no Android classes in JVM tests. */
private class Json(private val text: String) {
    private var at = 0
    fun read(): Any {
        val result = value(0)
        whitespace()
        require(at == text.length) { "Trailing JSON data" }
        return result
    }
    private fun whitespace() {
        while (at < text.length && text[at] in " \r\n\t") at++
    }
    private fun take(c: Char): Boolean {
        whitespace()
        if (at < text.length && text[at] == c) { at++; return true }
        return false
    }
    private fun value(depth: Int): Any {
        require(depth < 16) { "JSON nesting too deep" }
        whitespace()
        require(at < text.length) { "Incomplete JSON" }
        return when (text[at]) {
            '"' -> string()
            '[' -> {
                at++
                val items = mutableListOf<Any>()
                if (!take(']')) {
                    do { items += value(depth + 1) } while (take(','))
                    require(take(']')) { "Expected ]" }
                }
                items
            }
            '{' -> {
                at++
                val fields = linkedMapOf<String, Any>()
                if (!take('}')) {
                    do {
                        whitespace()
                        val key = string()
                        require(take(':')) { "Expected :" }
                        require(!fields.containsKey(key)) { "Duplicate JSON key" }
                        fields[key] = value(depth + 1)
                    } while (take(','))
                    require(take('}')) { "Expected }" }
                }
                fields
            }
            in '0'..'9' -> {
                val start = at
                while (at < text.length && text[at] in '0'..'9') at++
                val number = text.substring(start, at)
                require(number.length == 1 || number[0] != '0') { "Leading zero" }
                number.toLong()
            }
            else -> error("Unexpected JSON token at $at")
        }
    }
    private fun string(): String {
        require(take('"')) { "Expected string" }
        val out = StringBuilder()
        while (at < text.length) {
            val c = text[at++]
            if (c == '"') return out.toString()
            require(c >= ' ') { "Unescaped control character" }
            if (c != '\\') { out.append(c); continue }
            require(at < text.length) { "Incomplete escape" }
            out.append(when (val escaped = text[at++]) {
                '"', '\\', '/' -> escaped
                'b' -> '\b'
                'f' -> '\u000c'
                'n' -> '\n'
                'r' -> '\r'
                't' -> '\t'
                'u' -> {
                    require(at + 4 <= text.length) { "Incomplete unicode escape" }
                    val code = text.substring(at, at + 4).toInt(16).toChar()
                    at += 4
                    code
                }
                else -> error("Invalid escape")
            })
        }
        error("Unclosed string")
    }
}
