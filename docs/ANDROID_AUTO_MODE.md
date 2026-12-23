# ChessPilot Android — Simplified Auto Mode

This document describes the architectural changes made to transform ChessPilot into a streamlined Android-first application while preserving its existing ONNX board-detection pipeline, Stockfish UCI engine, move validation, and desktop support.

## Summary of Changes

### 1. Permanent AUTO Pawn-Color Selection
- **Rust (`native/core/src/detection.rs`, `native/runtime/src/session.rs`):**
  - On Android builds (`cfg!(target_os = "android")`), `State::default()` initializes `auto_color = true` and rejects manual `"w"` / `"b"` overrides in `Session::configure`.
  - Added `BoardOrientation` (`WhiteBottom`, `BlackBottom`, `Rotated`, `Unknown`), `detect_board_orientation()`, `board_confidence()`, and `is_starting_position()`.
  - Sideways rotated boards (90°/270°) are detected and rejected cleanly with a clear error instead of guessing a side or making an illegal move.
  - Low-confidence detections log a warning and abort initial side selection.
  - New games are automatically detected both when the board flips side and when a fresh starting position appears after a progressed or completed game (even with the same color), resetting FEN history and castling flags.
- **Flutter (`app/lib/pilot_controller.dart`, `app/lib/main.dart`):**
  - Removed the manual color picker (`Auto` / `White` / `Black`) and back-to-color-picker arrow on Android.
  - Displays the detected side read-only (`AUTO · White at bottom`, `AUTO · Black at bottom`, or `AUTO · Detects automatically`).
  - Existing desktop controls and tests remain intact.

### 2. Two-Button Floating Overlay (`PhoneOverlay.kt`)
- Replaced the previous four-button overlay (`Play`, `Auto`, `Stop`, `×`) and manual `W/B/Auto` side-cycle button with **exactly two action buttons**:
  - **START** — triggers automatic operation (`set_auto(true)`), detecting the board and player side, validating the position, calculating the best move, executing it in permitted environments, and continuously monitoring opponent moves.
  - **STOP** — immediately cancels pending execution (`stop`), preserves current game state when safe, stops active frame processing, and transitions every active state to `IDLE`.
- Polished dark Material styling with rounded corners, subtle stroke, live colored status indicator dot, read-only detected side and engine metadata, draggable positioning respecting system bars and cutouts, and 48 dp minimum touch targets.
- Foreground notification actions updated to `START`, `STOP`, and `Exit`.

### 3. Explicit Workflow State Machine
Added `WorkflowPhase` (`native/runtime/src/controller.rs`) exposed in `Session::snapshot()["workflow_state"]`:

```
IDLE → INITIALIZING → DETECTING_BOARD → DETECTING_COLOR → READY
     → ANALYZING → VALIDATING_MOVE → EXECUTING_MOVE → WAITING_FOR_OPPONENT
     → DETECTING_BOARD
```

`STOP` safely transitions every active state back to `IDLE`.

### 4. Android Architecture, Permissions & Battery Optimization
- Declared `SYSTEM_ALERT_WINDOW` in `AndroidManifest.xml` and exposed real overlay permission status (`Settings.canDrawOverlays`) plus an `enableOverlay` settings shortcut in `MainActivity.kt` / `PilotRuntime.kt`.
- Retained `MediaProjection` foreground service (`foregroundServiceType="mediaProjection"`), Android 13+ `POST_NOTIFICATIONS`, Android 14+ `MediaProjectionConfig.createConfigForDefaultDisplay()`, and non-content-reading `AccessibilityService` (`canRetrieveWindowContent="false"`).
- **Idle throttling:** `ProjectionService.forwardFrame()` skips RGBA→RGB conversion when the workflow is `IDLE`/`READY` (unless a fresh frame was explicitly requested), and `PilotTouchService` slows its poll loop from 16 ms to 250 ms while idle.
- Wrapped receiver unregistration and window removal in safe cleanup guards and added structured Android logs across `PilotRuntime`, `ProjectionService`, `PilotTouchService`, and `PhoneOverlay`.
- Respects Android security restrictions: does not attempt to bypass `FLAG_SECURE` or restricted-app protections.

### 5. Build, Verification & GitHub Releases
- `tool/prepare_android.ps1` now auto-detects installed Android SDK CMake versions if `3.22.1` is absent.
- `tool/build_android.ps1` supports `-IncludeDebug` and `-IncludeBundle` to produce:
  - Release APKs (`armv7`, `arm64`, `x86_64`, `universal`)
  - Debug APK (`arm64`)
  - Release Android App Bundle (`.aab`)
- `tool/test_android_packages.ps1` auto-detects installed Android build-tools and verifies signatures, 16 KB alignment, ABIs, permissions, ONNX model hash, NNUE hash, and license notices.
- `.github/workflows/native.yml` runs Rust tests, Flutter analysis, debug APK, release APKs, AAB, Android unit tests, and package validation.
- `.github/workflows/release.yml` publishes versioned release artifacts using repository signing secrets (`ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, optional `ANDROID_CERT_SHA256`). No signing keys or passwords are committed.
- **Platform note:** No iOS build is provided or promised; Android `MediaProjection`, overlay, and accessibility APIs are Android-specific.

### 6. Main App Dark UI
- Modern dark Material 3 palette (`#181C1A` background, `#212724` cards, subtle borders, rounded corners).
- **System Status** card displaying:
  - Live workflow state badge
  - Read-only AUTO color status
  - Board recognition engine status
  - Stockfish engine status
  - Screen capture permission status
  - Floating overlay permission status
  - Touch control service status
  - Direct **Diagnostics & logs** button
- Move mode (`Drag` / `Click`) and screenshot delay controls remain available directly on Android.
