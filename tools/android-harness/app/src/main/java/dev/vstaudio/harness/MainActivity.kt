package dev.vstaudio.harness

import android.app.Activity
import android.graphics.Typeface
import android.os.Bundle
import android.view.WindowManager
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import java.util.concurrent.atomic.AtomicBoolean

/** One button that runs the packed plan and a log of what it did. The screen
 * has no entry fields and no intent data is read: the plan is the APK's own.
 */
class MainActivity : Activity() {
    private val running = AtomicBoolean(false)
    private val logTail = StringBuilder()
    private lateinit var runButton: Button
    private lateinit var logView: TextView
    private lateinit var scroll: ScrollView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val pad = (16 * resources.displayMetrics.density).toInt()
        runButton = Button(this).apply {
            text = "Run the packed plan"
            isAllCaps = false
            setOnClickListener { runPlan() }
        }
        logView = TextView(this).apply {
            typeface = Typeface.MONOSPACE
            setTextIsSelectable(true)
        }
        scroll = ScrollView(this).apply { addView(logView) }
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(pad, pad, pad, pad)
            fitsSystemWindows = true
            addView(runButton)
            addView(scroll, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f))
        }
        setContentView(column)
        render()
    }

    fun runPlan() {
        if (!running.compareAndSet(false, true)) return
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        logTail.clear()
        render()
        Thread({
            val runner = PlanRunner(applicationContext)
            try {
                val result = runner.run(log = ::append)
                if (result.reportAvailable) {
                    val uri = ReportDownloads.save(applicationContext, runner.reportFile)
                    append("Report saved to Downloads: $uri")
                }
            } catch (error: Exception) {
                append("Run or report export failed: $error")
            } finally {
                runOnUiThread {
                    running.set(false)
                    window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                    render()
                }
            }
        }, "harness-plan").start()
    }

    private fun append(message: String) {
        runOnUiThread {
            logTail.append(message).append('\n')
            if (logTail.length > TAIL_BYTES) logTail.delete(0, logTail.length - TAIL_BYTES)
            render()
        }
    }

    private fun render() {
        runButton.isEnabled = !running.get()
        runButton.text = if (running.get()) "Running…" else "Run the packed plan"
        logView.text = if (logTail.isEmpty() && !running.get()) "Nothing has run yet." else logTail.toString()
        scroll.post { scroll.fullScroll(ScrollView.FOCUS_DOWN) }
    }
}
