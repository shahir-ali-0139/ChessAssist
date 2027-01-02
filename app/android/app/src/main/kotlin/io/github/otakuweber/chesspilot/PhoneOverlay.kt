package io.github.otakuweber.chesspilot

import android.accessibilityservice.AccessibilityService
import android.content.Intent
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.Rect
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.os.Build
import android.util.Log
import android.view.*
import android.widget.FrameLayout
import android.widget.ImageButton
import android.widget.ImageView
import org.json.JSONObject
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * Single draggable circular floating button: tap Play to start auto mode immediately,
 * tap Pause to stop immediately. Player color is permanently AUTO.
 */
class PhoneOverlay(private val service: AccessibilityService) {
    private val windows = service.getSystemService(WindowManager::class.java)
    private val preferences = service.getSharedPreferences("phone_controls", 0)
    private var right = preferences.getBoolean("right", true)
    private var vertical = preferences.getFloat("vertical", 0.08f).coerceIn(0f, 1f)
    private var dragging = false
    private var closed = false
    private var layoutPending = true
    private var epoch = 0L
    private var lastBounds: Rect? = null
    private var state = JSONObject()

    private val playIcon by lazy { service.getDrawable(R.drawable.ic_overlay_play) }
    private val pauseIcon by lazy { service.getDrawable(R.drawable.ic_overlay_pause) }

    private val root = FrameLayout(service).apply {
        background = GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            setColor(COLOR_START)
            setStroke(dp(2), Color.rgb(155, 184, 131))
        }
        clipToOutline = true
        elevation = dp(6).toFloat()
    }

    private val button = ImageButton(service).apply {
        setImageDrawable(playIcon)
        imageTintList = ColorStateList.valueOf(Color.WHITE)
        scaleType = ImageView.ScaleType.FIT_CENTER
        setPadding(dp(13), dp(13), dp(13), dp(13))
        stateListAnimator = null
        elevation = 0f
        background = RippleDrawable(
            ColorStateList.valueOf(0x38FFFFFF),
            GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(Color.TRANSPARENT)
            },
            GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(Color.WHITE)
            },
        )
        contentDescription = "Start ChessAssist"
    }

    // Secure overlays block the whole capture on some devices; the bridge masks our measured bounds.
    private val params = WindowManager.LayoutParams(
        dp(BUTTON_SIZE_DP),
        dp(BUTTON_SIZE_DP),
        WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
        WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
            WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL or
            WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
        PixelFormat.TRANSLUCENT,
    ).apply { gravity = Gravity.TOP or Gravity.LEFT }

    private val preDrawListener = ViewTreeObserver.OnPreDrawListener {
        val moved = !dragging && dock()
        if (!moved) publishBounds()
        !moved
    }

    init {
        draggable(button) { onTap() }
        root.addView(button, FrameLayout.LayoutParams(-1, -1))
        update(state)
        windows.addView(root, params)
        root.viewTreeObserver.addOnPreDrawListener(preDrawListener)
    }

    private fun dp(value: Int) = (value * service.resources.displayMetrics.density).roundToInt()

    @Suppress("DEPRECATION")
    private fun usable(): Rect {
        val size = if (Build.VERSION.SDK_INT >= 30) {
            windows.maximumWindowMetrics.bounds
        } else {
            val metrics = android.util.DisplayMetrics()
            windows.defaultDisplay.getRealMetrics(metrics)
            Rect(0, 0, metrics.widthPixels, metrics.heightPixels)
        }
        val insets = root.rootWindowInsets
        if (Build.VERSION.SDK_INT >= 30 && insets != null) {
            val bars = insets.getInsetsIgnoringVisibility(
                WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout(),
            )
            return Rect(
                size.left + bars.left,
                size.top + bars.top,
                size.right - bars.right,
                size.bottom - bars.bottom,
            )
        } else if (insets != null) {
            return Rect(
                size.left + insets.stableInsetLeft,
                size.top + insets.stableInsetTop,
                size.right - insets.stableInsetRight,
                size.bottom - insets.stableInsetBottom,
            )
        }
        return size
    }

    private fun dock(): Boolean {
        if (closed) return false
        val safe = usable()
        val width = root.width.takeIf { it > 0 } ?: params.width
        val height = root.height.takeIf { it > 0 } ?: params.height
        val x = if (right) (safe.right - width).coerceAtLeast(safe.left) else safe.left
        val y = safe.top + ((safe.height() - height).coerceAtLeast(0) * vertical).roundToInt()
        if (params.x != x || params.y != y) {
            params.x = x
            params.y = y
            layoutPending = true
            runCatching { windows.updateViewLayout(root, params) }
            return true
        }
        return false
    }

    private fun publishBounds() {
        if (closed) return
        val current = PilotRuntime.captureEpoch
        if (current == 0L || root.width <= 0 || root.height <= 0) return
        val point = IntArray(2)
        root.getLocationOnScreen(point)
        val bounds = Rect(
            point[0] - dp(2),
            point[1] - dp(2),
            point[0] + root.width + dp(2),
            point[1] + root.height + dp(2),
        )
        if (current != epoch || lastBounds == null || bounds != lastBounds) {
            val movedMeaningfully = lastBounds == null ||
                current != epoch ||
                abs(bounds.left - lastBounds!!.left) > 2 ||
                abs(bounds.top - lastBounds!!.top) > 2 ||
                abs(bounds.right - lastBounds!!.right) > 2 ||
                abs(bounds.bottom - lastBounds!!.bottom) > 2
            if (!movedMeaningfully) {
                layoutPending = false
                return
            }
            try {
                PlatformBridge.overlay(current, bounds.left, bounds.top, bounds.right, bounds.bottom, true)
            } catch (error: Exception) {
                layoutPending = true
                if (current == PilotRuntime.captureEpoch) {
                    PilotRuntime.stopCapture("Floating controls lost capture mapping: ${error.message}")
                }
                return
            }
            epoch = current
            lastBounds = bounds
        }
        layoutPending = false
    }

    fun inputReady() =
        !closed && root.isShown && !layoutPending && !dragging && epoch != 0L && epoch == PilotRuntime.captureEpoch

    private fun draggable(view: View, click: () -> Unit) {
        view.setOnClickListener { click() }
        var downX = 0f
        var downY = 0f
        var originX = 0
        var originY = 0
        val dragThreshold = (ViewConfiguration.get(service).scaledTouchSlop * 1.5f).coerceAtLeast(dp(12).toFloat())
        view.setOnTouchListener { target, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downX = event.rawX
                    downY = event.rawY
                    originX = params.x
                    originY = params.y
                    dragging = false
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = event.rawX - downX
                    val dy = event.rawY - downY
                    if (!dragging && (abs(dx) > dragThreshold || abs(dy) > dragThreshold)) {
                        dragging = true
                        if (isActive()) command("stop")
                    }
                    if (dragging) {
                        val safe = usable()
                        params.x = (originX + dx.roundToInt()).coerceIn(
                            safe.left,
                            (safe.right - root.width).coerceAtLeast(safe.left),
                        )
                        params.y = (originY + dy.roundToInt()).coerceIn(
                            safe.top,
                            (safe.bottom - root.height).coerceAtLeast(safe.top),
                        )
                        layoutPending = true
                        runCatching { windows.updateViewLayout(root, params) }
                    }
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    val moved = dragging
                    dragging = false
                    if (moved) {
                        val safe = usable()
                        right = params.x + root.width / 2 >= safe.centerX()
                        vertical = ((params.y - safe.top).toFloat() /
                            (safe.height() - root.height).coerceAtLeast(1)).coerceIn(0f, 1f)
                        preferences.edit()
                            .putBoolean("right", right)
                            .putFloat("vertical", vertical)
                            .apply()
                        dock()
                    } else if (event.actionMasked == MotionEvent.ACTION_UP) {
                        target.performClick()
                    }
                    true
                }
                else -> false
            }
        }
    }

    private fun onTap() {
        if (closed) return
        // Refresh live state before acting so a tap right after opening the overlay never
        // bounces back to the dashboard due to stale state.
        runCatching {
            state = PilotRuntime.command("status").getJSONObject("state")
            PilotRuntime.updateFromState(state)
        }
        when {
            isActive() -> command("stop")
            canStart() -> {
                PilotRuntime.pendingFrameRefresh = true
                command("set_auto", JSONObject().put("enabled", true))
            }
            else -> {
                update(state)
                openApp()
            }
        }
    }

    private fun command(name: String, values: JSONObject = JSONObject()) {
        try {
            Log.i(TAG, "Overlay command: $name")
            state = PilotRuntime.command(name, values).getJSONObject("state")
            update(state)
        } catch (error: Exception) {
            Log.e(TAG, "Overlay command $name failed: ${error.message}", error)
            PilotRuntime.platformError = error.message
            update(state)
        }
    }

    private fun openApp() {
        try {
            service.startActivity(
                Intent(service, MainActivity::class.java)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP),
            )
        } catch (error: Exception) {
            PilotRuntime.platformError = "Cannot open dashboard: ${error.message}"
        }
    }

    private fun isActive() = state.optBoolean("busy") || state.optBoolean("auto_mode")

    private fun canStart() = !isActive() &&
        state.optBoolean("engine_ready") &&
        state.optBoolean("automation_ready") &&
        (state.optBoolean("auto_available") || state.optBoolean("auto_color"))

    fun update(snapshot: JSONObject) {
        if (closed) return
        state = snapshot
        val active = isActive()
        val ready = canStart()
        val workflow = state.optString("workflow_state", if (active) "ANALYZING" else "IDLE")
        val hasError = !state.isNull("error")
        val ringColor = indicatorColor(workflow, active, hasError)
        val fillColor = when {
            active -> COLOR_STOP
            hasError -> COLOR_ERROR_BG
            ready -> COLOR_START
            else -> COLOR_DISABLED
        }
        (root.background as? GradientDrawable)?.apply {
            setColor(fillColor)
            setStroke(dp(2), ringColor)
        }
        button.setImageDrawable(if (active) pauseIcon else playIcon)
        button.imageTintList = ColorStateList.valueOf(
            if (active || ready) Color.WHITE else Color.rgb(185, 192, 178),
        )
        button.contentDescription = when {
            active -> "Pause ChessAssist"
            ready -> "Start ChessAssist"
            else -> "Open ChessAssist"
        }
    }

    private fun indicatorColor(workflow: String, active: Boolean, hasError: Boolean): Int = when {
        hasError -> COLOR_ERROR
        !active && state.optString("game_result") == "checkmate" -> Color.rgb(155, 184, 131)
        workflow == "ANALYZING" || workflow == "VALIDATING_MOVE" -> Color.rgb(160, 186, 200)
        workflow == "EXECUTING_MOVE" -> Color.rgb(155, 184, 131)
        workflow == "WAITING_FOR_OPPONENT" -> Color.rgb(216, 184, 106)
        workflow == "DETECTING_BOARD" || workflow == "DETECTING_COLOR" || workflow == "INITIALIZING" ->
            Color.rgb(194, 196, 181)
        state.optBoolean("engine_ready") && state.optBoolean("automation_ready") ->
            Color.rgb(155, 184, 131)
        else -> COLOR_IDLE
    }

    fun close() {
        if (closed) return
        closed = true
        runCatching { root.viewTreeObserver.removeOnPreDrawListener(preDrawListener) }
        runCatching { windows.removeViewImmediate(root) }
        if (epoch != 0L && epoch == PilotRuntime.captureEpoch) {
            runCatching { PlatformBridge.overlay(epoch, 0, 0, 0, 0, false) }
        }
        epoch = 0
    }

    companion object {
        private const val TAG = "ChessPilotOverlay"
        private const val BUTTON_SIZE_DP = 52
        private val COLOR_START = Color.rgb(85, 107, 71)
        private val COLOR_STOP = Color.rgb(164, 66, 60)
        private val COLOR_DISABLED = Color.rgb(44, 53, 41)
        private val COLOR_ERROR_BG = Color.rgb(112, 58, 52)
        private val COLOR_IDLE = Color.rgb(160, 168, 152)
        private val COLOR_ERROR = Color.rgb(217, 119, 112)
    }
}
