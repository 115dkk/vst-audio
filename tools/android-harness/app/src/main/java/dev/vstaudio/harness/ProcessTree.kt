package dev.vstaudio.harness

import android.os.Process
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import java.io.File

/** No shell, ps, kill executable, hidden PID API or ProcessHandle (not on API 30).
 * Track same-UID /proc identities while running. Freeze the tree before killing,
 * rescanning until it cannot fork; identify reparented workers by their APK exe.
 * A PID's start time is checked again before each signal to limit PID reuse races.
 */
internal class ProcessTree(private val native: File) {
    private data class Identity(val pid: Int, val parent: Int, val start: Long, val state: Char)
    private val ownPid = Process.myPid()
    private val uid = Process.myUid()
    private val known = linkedMapOf<Int, Identity>()
    private val baseline = snapshot().associate { it.pid to it.start }
    private val allowed = Plan.executables.map { File(native, it).canonicalPath }.toSet()

    private fun identity(pid: Int): Identity? {
        return try {
            val stat = File("/proc/$pid/stat").readText()
            val fields = stat.substring(stat.lastIndexOf(')') + 2).split(' ')
            Identity(pid, fields[1].toInt(), fields[19].toLong(), fields[0].single())
        } catch (error: Exception) {
            if (File("/proc/$pid").exists()) throw IllegalStateException("Cannot inspect same-UID PID $pid", error)
            null // exited between directory listing and read
        }
    }

    private fun snapshot(): List<Identity> {
        val result = mutableListOf<Identity>()
        val directories = File("/proc").listFiles() ?: error("Cannot list /proc for descendant cleanup")
        for (directory in directories) {
            val pid = directory.name.toIntOrNull() ?: continue
            if (pid == ownPid) continue
            val owner = try { Os.stat(directory.path).st_uid } catch (error: ErrnoException) {
                if (error.errno == OsConstants.ENOENT || error.errno == OsConstants.EACCES) continue
                throw error
            }
            if (owner == uid) identity(pid)?.let(result::add)
        }
        return result
    }

    fun sample(): Int {
        val current = snapshot()
        var added = 0
        do {
            var changed = false
            for (item in current) {
                if (baseline[item.pid] == item.start || known[item.pid]?.start == item.start) continue
                val parent = current.find { it.pid == item.parent }
                val inTree = item.parent == ownPid ||
                    (parent != null && known[parent.pid]?.start == parent.start)
                val packaged = if (inTree) false else try {
                    Os.readlink("/proc/${item.pid}/exe") in allowed
                } catch (error: ErrnoException) {
                    if (error.errno == OsConstants.ENOENT || item.state == 'Z') false
                    else throw IllegalStateException("Cannot identify same-UID PID ${item.pid}", error)
                }
                if (inTree || packaged) {
                    known[item.pid] = item
                    changed = true
                    added++
                }
            }
        } while (changed)
        return added
    }

    private fun signal(item: Identity, signal: Int) {
        if (identity(item.pid)?.start != item.start) return
        try {
            Os.kill(item.pid, signal)
        } catch (error: ErrnoException) {
            if (error.errno != OsConstants.ESRCH) throw error
        }
    }

    fun cleanup(process: java.lang.Process): String? {
        return try {
            // Each stopped process is unable to create more descendants. Two
            // stable scans allow children born while their parent was stopping.
            var stable = 0
            var rounds = 0
            while (stable < 2 && rounds++ < 100) {
                val added = sample()
                known.values.forEach { signal(it, OsConstants.SIGSTOP) }
                val stopped = known.values.all {
                    val current = identity(it.pid)
                    current?.start != it.start || current.state in "TtZ"
                }
                stable = if (added == 0 && stopped) stable + 1 else 0
                Thread.sleep(10)
            }
            known.values.toList().asReversed().forEach { signal(it, OsConstants.SIGKILL) }
            process.destroyForcibly()
            if (!process.waitFor(5, java.util.concurrent.TimeUnit.SECONDS)) {
                "Child did not exit after SIGKILL"
            } else {
                fun survivors() = known.values.filter {
                    val current = identity(it.pid)
                    current?.start == it.start && current.state != 'Z'
                }
                val deadline = android.os.SystemClock.elapsedRealtime() + 5000
                var remaining = survivors()
                while (remaining.isNotEmpty() && android.os.SystemClock.elapsedRealtime() < deadline) {
                    Thread.sleep(10)
                    remaining = survivors()
                }
                when {
                    stable < 2 -> "Process tree did not stabilize during cleanup"
                    remaining.isNotEmpty() -> "Descendants survived SIGKILL: ${remaining.map { it.pid }}"
                    else -> null
                }
            }
        } catch (error: Exception) {
            // Still attempt every known child and the direct Process on error.
            known.values.toList().asReversed().forEach {
                runCatching { signal(it, OsConstants.SIGKILL) }
            }
            process.destroyForcibly()
            process.waitFor(5, java.util.concurrent.TimeUnit.SECONDS)
            "Descendant cleanup failed: $error"
        }
    }
}
