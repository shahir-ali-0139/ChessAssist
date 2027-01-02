package io.github.otakuweber.chesspilot

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import android.util.Log
import org.json.JSONObject
import java.io.File

internal fun isWorkflowActive(workflowState: String, engineActive: Boolean): Boolean =
    engineActive || (workflowState != "IDLE" && workflowState != "READY")

/** Process owner survives Activity recreation; process death always starts stopped. */
object PilotRuntime {
    private const val TAG = "ChessPilotRuntime"
    @Volatile private var session: Long? = null
    @Volatile private var closing = false
    @Volatile var captureEpoch = 0L
    @Volatile var platformError: String? = null
    @Volatile var dashboardVisible = false
    @Volatile var workflowState: String = "IDLE"
    @Volatile var engineActive: Boolean = false
    @Volatile var pendingFrameRefresh: Boolean = false
    private var initialization = JSONObject()

    fun isWorkflowActive(): Boolean = isWorkflowActive(workflowState, engineActive)

    fun updateFromState(state: JSONObject) {
        workflowState = state.optString("workflow_state", "IDLE")
        engineActive = state.optBoolean("busy", false) || state.optBoolean("auto_mode", false)
    }

    @Synchronized fun connect(context: Context): String {
        check(!closing) { "ChessAssist is stopping. Open it again in a moment." }
        if (session == null) {
            Log.i(TAG, "Initializing native ChessPilot runtime")
            // App-private storage is provided explicitly; Android has no desktop HOME/XDG root.
            val logging=JSONObject(PlatformBridge.request(JSONObject().put("command","configure_diagnostics")
                .put("log_dir",File(context.filesDir,"logs").absolutePath).toString()))
            if(!logging.optBoolean("ok")) platformError="File logging unavailable: ${logging.optString("error") }"
            val directory = File(context.filesDir, "native").apply { mkdirs() }
            installPackagedAsset(File(directory,"nn-1a298aa575a0.nnue"),"1a298aa575a085434d29027978dc36867fe9c5bcea9376654b7a8eba1e52dfc2") {
                context.assets.open("networks/nn-1a298aa575a0.nnue")
            }
            val model = File(directory, "chess_detection.onnx")
            try {
                val expected = context.assets.open("chess_detection.onnx.sha256").bufferedReader().use { it.readText().trim() }
                installPackagedAsset(model,expected) { context.assets.open(model.name) }
            } catch (error: Exception) {
                platformError = "Chess detection model unavailable: ${error.message}"
                Log.e(TAG, platformError!!, error)
                throw IllegalStateException(platformError, error)
            }
            val native = context.applicationInfo.nativeLibraryDir
            val features=logging.optJSONObject("result")?.optJSONObject("system")?.optJSONArray("cpu_features")
            val dotprod=features!=null && (0 until features.length()).any { features.optString(it)=="dotprod" }
            val engine=if(dotprod) "libstockfish_dotprod.so" else "libstockfish.so"
            val config = File(context.filesDir, "engine_config.txt")
            val existing = if (config.exists()) runCatching { config.readText() }.getOrDefault("") else ""
            if (!config.exists() || !existing.contains("Skill Level") || !existing.contains("UCI_LimitStrength")) {
                val cores = Runtime.getRuntime().availableProcessors()
                val threads = if (cores >= 4) 2 else 1
                val hashMb = when {
                    cores >= 8 -> 192
                    cores >= 4 -> 128
                    else -> 64
                }
                config.writeText(
                    "# ChessAssist Grandmaster Stockfish Configuration\n" +
                        "setoption name Threads value $threads\n" +
                        "setoption name Hash value $hashMb\n" +
                        "setoption name Skill Level value 20\n" +
                        "setoption name UCI_LimitStrength value false\n" +
                        "setoption name MultiPV value 1\n"
                )
            }
            initialization = JSONObject()
                .put("engine_path", "$native/$engine")
                .put("fallback_engine_path", "$native/libstockfish.so")
                .put("engine_working_directory",directory.absolutePath)
                .put("model_path", model.absolutePath)
                .put("runtime_path", "$native/libonnxruntime.so")
                .put("config_path", config.absolutePath)
            if (!File(native, engine).isFile) {
                platformError = "Android Stockfish is missing from this build"
                Log.e(TAG, platformError!!)
            }
            session = envelope(JSONObject().put("command", "open")).getLong("session")
            Log.i(TAG, "Opened native session $session using engine=$engine")
        }
        val state = command("status").getJSONObject("state")
        updateFromState(state)
        return JSONObject()
            .put("session", session)
            .put("state", state)
            .put("resources", initialization)
            .put("platform", JSONObject(status(context))).toString()
    }
    private fun envelope(request: JSONObject): JSONObject {
        val reply = JSONObject(PlatformBridge.request(request.toString()))
        check(reply.optBoolean("ok")) { reply.optString("error", "Native operation failed") }
        return reply.getJSONObject("result")
    }
    @Synchronized fun command(name: String, values: JSONObject = JSONObject()): JSONObject {
        val id = checkNotNull(session) { "Open ChessAssist before starting automation" }
        values.put("command", name).put("session", id)
        val result = envelope(values)
        result.optJSONObject("state")?.let { updateFromState(it) }
        return result
    }
    fun initializeCapture() {
        val copy = synchronized(this) { JSONObject(initialization.toString()) }
        command("initialize_capture", copy)
    }
    fun dashboard(visible: Boolean) {
        dashboardVisible = visible
        if (visible && !closing && captureEpoch != 0L && session != null) {
            Log.i(TAG, "Dashboard visible; pausing automation")
            runCatching { command("stop") }
        }
        // Wake the accessibility poll loop immediately so the floating Play/Pause button
        // appears with zero lag on leaving the app and hides cleanly when returning.
        if (captureEpoch != 0L) {
            PilotTouchService.current?.refreshNow()
        }
    }
    @Synchronized fun stopCapture(reason: String) {
        Log.w(TAG, "Capture stopped: $reason")
        val epoch = captureEpoch
        captureEpoch = 0
        pendingFrameRefresh = false
        workflowState = "IDLE"
        engineActive = false
        if (epoch != 0L) PlatformBridge.invalidate(epoch, reason)
        platformError = reason
        if (session != null) command("capture_lost", JSONObject().put("reason", reason))
    }
    @Synchronized fun exit(context: Context, done: (String?) -> Unit = {}) {
        if (closing) { done(null); return }
        closing = true
        val id = session
        stopCapture("ChessAssist stopped")
        session = null
        context.stopService(android.content.Intent(context, ProjectionService::class.java))
        Thread({
            val error = runCatching {
                if (id != null) envelope(JSONObject().put("command", "close").put("session", id))
                synchronized(this) { initialization = JSONObject() }
            }.exceptionOrNull()
            if (error != null) synchronized(this) { session = id }
            closing = false
            android.os.Handler(android.os.Looper.getMainLooper()).post {
                if (error != null) {
                    platformError = "Could not stop ChessAssist: ${error.message}"
                    done(platformError)
                } else {
                    done(null)
                    context.getSystemService(android.app.ActivityManager::class.java).appTasks.forEach { it.finishAndRemoveTask() }
                }
            }
        }, "ChessPilot shutdown").start()
    }
    fun status(context: Context? = null): Map<String, Any?> {
        val overlayGranted = context?.let { Settings.canDrawOverlays(it) } ?: false
        val notificationsGranted = context?.let {
            Build.VERSION.SDK_INT < 33 ||
                it.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
        } ?: true
        val batteryUnrestricted = context?.let {
            Build.VERSION.SDK_INT < 23 ||
                it.getSystemService(PowerManager::class.java)
                    ?.isIgnoringBatteryOptimizations(it.packageName) == true
        } ?: false
        val installUnknownApps = context?.let {
            Build.VERSION.SDK_INT < 26 || it.packageManager.canRequestPackageInstalls()
        } ?: false
        return mapOf(
            "touch" to (PilotTouchService.current != null),
            "capture" to (captureEpoch != 0L),
            "overlay" to overlayGranted,
            "notifications" to notificationsGranted,
            "battery_unrestricted" to batteryUnrestricted,
            "install_unknown_apps" to installUnknownApps,
            "workflow_state" to workflowState,
            "error" to platformError,
        )
    }
}
