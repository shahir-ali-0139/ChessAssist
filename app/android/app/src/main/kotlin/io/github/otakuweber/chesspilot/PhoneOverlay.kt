package io.github.otakuweber.chesspilot

import android.accessibilityservice.AccessibilityService
import android.content.Intent
import android.content.res.ColorStateList
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.Rect
import android.graphics.Typeface
import android.graphics.drawable.BitmapDrawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.os.Build
import android.text.TextUtils
import android.util.Log
import android.view.*
import android.widget.Button
import android.widget.ImageButton
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import org.json.JSONObject
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * Compact dark Material floating overlay with exactly two action buttons: START and STOP.
 * Player color is permanently AUTO and detected from the board automatically.
 */
class PhoneOverlay(private val service: AccessibilityService) {
    private val windows = service.getSystemService(WindowManager::class.java)
    private val preferences = service.getSharedPreferences("phone_controls", 0)
    private var expanded = preferences.getBoolean("expanded", false)
    private var right = preferences.getBoolean("right", true)
    private var vertical = preferences.getFloat("vertical", 0.08f).coerceIn(0f, 1f)
    private var dragging = false
    private var closed = false
    private var layoutPending = true
    private var epoch = 0L
    private var lastBounds: Rect? = null
    private var state = JSONObject()
    private var bubble: ImageButton? = null
    private val bubbleLogo by lazy {
        // Decode the 1024 px app logo once at a size appropriate for the small control.
        BitmapDrawable(
            service.resources,
            BitmapFactory.decodeResource(
                service.resources,
                R.drawable.chessassist_logo,
                BitmapFactory.Options().apply { inSampleSize = 4 },
            ),
        )
    }
    private val stopIcon by lazy { service.getDrawable(R.drawable.ic_overlay_stop) }
    private var statusDot: View? = null
    private var identity: TextView? = null
    private var title: TextView? = null
    private var toggleButton: Button? = null

    private val root = LinearLayout(service).apply {
        orientation = LinearLayout.VERTICAL
        background = GradientDrawable().apply {
            setColor(Color.rgb(27, 33, 26))
            setStroke(dp(1), Color.rgb(60, 71, 56))
        }
        clipToOutline = true
        elevation = dp(6).toFloat()
    }

    // Secure overlays block the whole capture on some devices; the bridge masks our measured bounds.
    private val params = WindowManager.LayoutParams(
        dp(if (expanded) PANEL_WIDTH_DP else BUBBLE_SIZE_DP),
        WindowManager.LayoutParams.WRAP_CONTENT,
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
        render()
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
        val height = root.height.takeIf { it > 0 } ?: dp(BUBBLE_SIZE_DP)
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
                kotlin.math.abs(bounds.left - lastBounds!!.left) > 2 ||
                kotlin.math.abs(bounds.top - lastBounds!!.top) > 2 ||
                kotlin.math.abs(bounds.right - lastBounds!!.right) > 2 ||
                kotlin.math.abs(bounds.bottom - lastBounds!!.bottom) > 2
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
        val slop = ViewConfiguration.get(service).scaledTouchSlop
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
                    if (!dragging && (abs(dx) > slop || abs(dy) > slop)) {
                        dragging = true
                        command("stop")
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

    private fun actionButton(label: String, description: String, action: () -> Unit): Button =
        Button(service).apply {
            text = label
            contentDescription = description
            isAllCaps = false
            textSize = 14f
            setTypeface(null, Typeface.BOLD)
            isSingleLine = true
            includeFontPadding = false
            stateListAnimator = null
            elevation = 0f
            minimumWidth = dp(48)
            minimumHeight = dp(48)
            setPadding(dp(8), 0, dp(8), 0)
            setTextColor(
                ColorStateList(
                    arrayOf(intArrayOf(-android.R.attr.state_enabled), intArrayOf()),
                    intArrayOf(Color.rgb(122, 130, 118), Color.rgb(241, 242, 235)),
                ),
            )
            background = RippleDrawable(
                ColorStateList.valueOf(0x30FFFFFF),
                GradientDrawable().apply {
                    setColor(Color.WHITE)
                    cornerRadius = dp(12).toFloat()
                },
                null,
            )
            setOnClickListener { action() }
        }

    private fun buttonTint(normal: Int, disabled: Int = Color.rgb(44, 53, 41)) = ColorStateList(
        arrayOf(intArrayOf(-android.R.attr.state_enabled), intArrayOf()),
        intArrayOf(disabled, normal),
    )

    private fun command(name: String, values: JSONObject = JSONObject()) {
        try {
            Log.i(TAG, "Overlay command: $name")
            state = PilotRuntime.command(name, values).getJSONObject("state")
            update(state)
        } catch (error: Exception) {
            Log.e(TAG, "Overlay command $name failed: ${error.message}", error)
            PilotRuntime.platformError = error.message
            title?.text = "Open app for details"
            title?.setTextColor(COLOR_ERROR)
        }
    }

    private fun toggle() {
        if (closed) return
        expanded = !expanded
        preferences.edit().putBoolean("expanded", expanded).apply()
        layoutPending = true
        render()
        params.width = dp(if (expanded) PANEL_WIDTH_DP else BUBBLE_SIZE_DP)
        runCatching { windows.updateViewLayout(root, params) }
        root.post { dock() }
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

    private fun render() {
        root.removeAllViews()
        bubble = null
        statusDot = null
        identity = null
        title = null
        toggleButton = null
        (root.background as GradientDrawable).cornerRadius =
            dp(if (expanded) 18 else BUBBLE_SIZE_DP / 2).toFloat()
        if (expanded) renderPanel() else renderBubble()
        update(state)
    }

    private fun renderBubble() {
        root.setPadding(0, 0, 0, 0)
        val control = ImageButton(service).apply {
            minimumWidth = dp(BUBBLE_SIZE_DP)
            minimumHeight = dp(BUBBLE_SIZE_DP)
            setPadding(dp(2), dp(2), dp(2), dp(2))
            scaleType = ImageView.ScaleType.FIT_CENTER
            imageTintList = null
            stateListAnimator = null
            elevation = 0f
            background = RippleDrawable(
                ColorStateList.valueOf(0x30FFFFFF),
                GradientDrawable().apply {
                    setColor(Color.WHITE)
                    cornerRadius = dp(BUBBLE_SIZE_DP / 2).toFloat()
                },
                null,
            )
        }
        bubble = control
        draggable(control) { if (isActive()) command("stop") else toggle() }
        root.addView(control, LinearLayout.LayoutParams(-1, dp(BUBBLE_SIZE_DP)))
    }

    private fun renderPanel() {
        root.setPadding(dp(8), dp(6), dp(8), dp(8))
        val largeText = service.resources.configuration.fontScale > 1.3f
        root.addView(createHeader(largeText))
        root.addView(
            View(service).apply { setBackgroundColor(Color.rgb(60, 71, 56)) },
            LinearLayout.LayoutParams(-1, dp(1)).apply {
                topMargin = dp(4)
                bottomMargin = dp(8)
            },
        )
        root.addView(createControls(largeText))
    }

    private fun createHeader(largeText: Boolean): LinearLayout {
        val header = LinearLayout(service).apply {
            gravity = Gravity.CENTER_VERTICAL
        }
        val dot = View(service).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(COLOR_IDLE)
            }
        }
        statusDot = dot
        header.addView(
            dot,
            LinearLayout.LayoutParams(dp(9), dp(9)).apply {
                marginStart = dp(2)
                marginEnd = dp(8)
            },
        )
        val metadata = TextView(service).apply {
            textSize = 12f
            setTextColor(Color.rgb(218, 220, 206))
            isSingleLine = true
            maxLines = 1
            includeFontPadding = false
            ellipsize = TextUtils.TruncateAt.END
            setTypeface(null, Typeface.BOLD)
            contentDescription = "Drag controls or tap to open ChessAssist"
        }
        identity = metadata
        draggable(metadata) { openApp() }
        val status = TextView(service).apply {
            textSize = 11f
            setTextColor(Color.rgb(174, 179, 164))
            isSingleLine = !largeText
            maxLines = if (largeText) 2 else 1
            includeFontPadding = false
            ellipsize = TextUtils.TruncateAt.END
            contentDescription = "Drag controls or tap for status details"
        }
        title = status
        draggable(status) { openApp() }
        // Fixed height prevents status text changes from shifting overlay bounds and
        // bumping overlay_revision mid-move (which would cancel dispatch in Rust).
        val headerHeight = dp(if (largeText) 54 else 42)
        val info = LinearLayout(service).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_VERTICAL
            addView(metadata, LinearLayout.LayoutParams(-1, -2))
            addView(status, LinearLayout.LayoutParams(-1, -2))
        }
        header.addView(info, LinearLayout.LayoutParams(0, headerHeight, 1f))
        val collapse = Button(service).apply {
            text = "−"
            contentDescription = "Collapse floating controls"
            textSize = 20f
            setTextColor(Color.rgb(183, 190, 174))
            setTypeface(null, Typeface.NORMAL)
            includeFontPadding = false
            stateListAnimator = null
            elevation = 0f
            minimumWidth = dp(40)
            minimumHeight = dp(40)
            setPadding(0, 0, 0, 0)
            background = RippleDrawable(
                ColorStateList.valueOf(0x22FFFFFF),
                GradientDrawable().apply {
                    setColor(Color.TRANSPARENT)
                    cornerRadius = dp(10).toFloat()
                },
                null,
            )
            setOnClickListener { toggle() }
        }
        header.addView(collapse, LinearLayout.LayoutParams(dp(40), dp(40)))
        return header
    }

    /** Single toggle button: START when idle, immediately switches to STOP when running (and vice versa). */
    private fun createControls(@Suppress("UNUSED_PARAMETER") largeText: Boolean): LinearLayout {
        val controls = LinearLayout(service).apply {
            isBaselineAligned = false
            orientation = LinearLayout.HORIZONTAL
        }
        val toggle = actionButton("START", "Start automatic chess analysis and play") {
            if (isActive()) {
                command("stop")
            } else {
                command("set_auto", JSONObject().put("enabled", true))
            }
        }.apply {
            backgroundTintList = buttonTint(COLOR_START)
        }
        toggleButton = toggle
        controls.addView(toggle, LinearLayout.LayoutParams(-1, dp(48)))
        return controls
    }

    private fun isActive() = state.optBoolean("busy") || state.optBoolean("auto_mode")

    fun update(snapshot: JSONObject) {
        if (closed) return
        state = snapshot
        val active = isActive()
        val workflow = state.optString("workflow_state", if (active) "ANALYZING" else "IDLE")
        val hasError = !state.isNull("error")
        val detectedSide = when (state.optString("color")) {
            "w" -> "White"
            "b" -> "Black"
            else -> "AUTO"
        }
        val engineLabel = "Auto d${state.optInt("depth", 11)}"
        identity?.text = "$detectedSide · $engineLabel"
        title?.text = statusText(workflow, active, hasError)
        val dotColor = indicatorColor(workflow, active, hasError)
        (statusDot?.background as? GradientDrawable)?.setColor(dotColor)
        title?.setTextColor(
            if (hasError) COLOR_ERROR else Color.rgb(178, 184, 168),
        )
        updateBubble(active, hasError, dotColor)
        updateControls(active)
    }

    private fun updateBubble(active: Boolean, hasError: Boolean, dotColor: Int) {
        bubble?.apply {
            if (active) {
                setImageDrawable(stopIcon)
                imageTintList = ColorStateList.valueOf(Color.WHITE)
                setPadding(dp(10), dp(10), dp(10), dp(10))
            } else {
                setImageDrawable(bubbleLogo)
                imageTintList = null
                setPadding(dp(2), dp(2), dp(2), dp(2))
            }
            contentDescription = if (active) "Stop ChessAssist" else "Expand ChessAssist controls"
            val fill = when {
                active -> Color.rgb(164, 66, 60)
                hasError -> Color.rgb(112, 58, 52)
                else -> Color.rgb(40, 49, 37)
            }
            backgroundTintList = buttonTint(fill)
            (root.background as? GradientDrawable)?.setStroke(
                dp(2),
                if (active || hasError) dotColor else Color.rgb(183, 184, 168),
            )
        }
        if (expanded) {
            (root.background as? GradientDrawable)?.setStroke(dp(1), Color.rgb(60, 71, 56))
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
            Color.rgb(139, 168, 112)
        else -> COLOR_IDLE
    }

    private fun statusText(workflow: String, active: Boolean, hasError: Boolean) = when {
        state.optString("game_result") == "checkmate" -> "Checkmate!"
        state.optString("game_result") == "stalemate" -> "Draw · stalemate"
        !state.isNull("game_result") -> "Game over"
        state.optString("status") == "Stopping..." -> "Stopping…"
        state.optString("status").startsWith("Re-syncing") -> "Re-syncing board…"
        workflow == "INITIALIZING" -> "Initializing…"
        workflow == "DETECTING_BOARD" -> "Detecting board…"
        workflow == "DETECTING_COLOR" -> "Detecting color…"
        workflow == "ANALYZING" -> "Analyzing…"
        workflow == "VALIDATING_MOVE" -> "Validating move…"
        workflow == "EXECUTING_MOVE" -> "Executing move…"
        workflow == "WAITING_FOR_OPPONENT" -> "Waiting for opponent…"
        active -> "Running…"
        hasError -> "Open app for details"
        !state.optBoolean("engine_ready") -> "Initializing engine…"
        !state.optBoolean("automation_ready") -> "Share screen to start"
        state.optString("status") == "Stopped" -> "Stopped · tap START"
        else -> "Ready · tap START"
    }

    private fun updateControls(active: Boolean) {
        val ready = !active &&
            state.optBoolean("engine_ready") &&
            state.optBoolean("automation_ready") &&
            state.optBoolean("auto_available")
        // Allow START again after a finished game when AUTO mode can detect a new game.
        val canStart = ready || (
            !active &&
                state.optBoolean("engine_ready") &&
                state.optBoolean("automation_ready") &&
                state.optBoolean("auto_color")
            )
        toggleButton?.apply {
            if (active) {
                text = "STOP"
                contentDescription = "Stop automatic operation immediately"
                backgroundTintList = buttonTint(COLOR_STOP)
                isEnabled = true
            } else {
                text = "START"
                contentDescription = "Start automatic chess analysis and play"
                backgroundTintList = buttonTint(COLOR_START)
                isEnabled = canStart
            }
        }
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
        private const val PANEL_WIDTH_DP = 198
        private const val BUBBLE_SIZE_DP = 50
        private val COLOR_START = Color.rgb(85, 107, 71)
        private val COLOR_STOP = Color.rgb(164, 66, 60)
        private val COLOR_IDLE = Color.rgb(160, 168, 152)
        private val COLOR_ERROR = Color.rgb(217, 119, 112)
    }
}
