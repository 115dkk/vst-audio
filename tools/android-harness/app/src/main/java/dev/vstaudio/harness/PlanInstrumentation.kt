package dev.vstaudio.harness

import android.app.Instrumentation
import android.os.Bundle

class PlanInstrumentation : Instrumentation() {
    override fun onCreate(arguments: Bundle?) {
        // Intentionally ignore every instrumentation argument (including -e).
        super.onCreate(null)
        start()
    }

    override fun onStart() {
        // Instrumentation.start invokes onStart on the instrumentation thread,
        // not the application's main/UI thread.
        var result = RunResult(emptyList(), 1, "Instrumentation did not run")
        try {
            result = PlanRunner(targetContext).run(status = { entry ->
                sendStatus(if (entry.passed) 0 else 1, Bundle().apply {
                    putString("name", entry.name)
                    putString("result", if (entry.passed) "PASS" else "FAIL")
                    putString("details", entry.line())
                    if (!entry.passed) putString("tail", entry.tail)
                    val measurement = if (entry.name == "glibc/offline") realtimeFactorLine(entry.realtimeFactor) + "\n" else ""
                    putString("stream", "${entry.line()}\n" + measurement + if (entry.passed) "" else "${entry.tail}\n")
                })
            })
        } catch (error: Throwable) {
            // Errors too (a missing class, a failed native link): without this the
            // run would end with the placeholder result and no reason.
            result = RunResult(emptyList(), 1, error.stackTraceToString())
        } finally {
            finish(result.resultCode, Bundle().apply {
                putString("summary", result.summary())
                putBoolean("passed", result.passed)
                putInt("passedCount", result.passedCount)
                putInt("total", result.total)
                putString("glibcSummary", result.glibcSummary())
                putBoolean("glibcPassed", result.glibcPassed)
                putInt("glibcPassedCount", result.glibcPassedCount)
                putInt("glibcTotal", result.glibcTotal)
                result.fatal?.let { putString("error", it) }
                putString("stream", (result.fatal?.let { "HARNESS ERROR $it\n" } ?: "") + result.summaryLines() + "\n")
            })
        }
    }
}
