package io.github.otakuweber.chesspilot

import android.app.Activity
import android.content.Intent
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.Manifest
import android.content.pm.PackageManager
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel

class MainActivity : FlutterActivity() {
    private var consentPending = false
    override fun onResume() { super.onResume();PilotRuntime.dashboard(true) }
    override fun onPause() { PilotRuntime.dashboard(false);super.onPause() }
    override fun configureFlutterEngine(engine: FlutterEngine) {
        super.configureFlutterEngine(engine)
        MethodChannel(engine.dartExecutor.binaryMessenger, "chesspilot/android").setMethodCallHandler { call, result ->
            try {
                when (call.method) {
                    "connect" -> {
                        val context=applicationContext
                        Thread({
                            val connected=runCatching { PilotRuntime.connect(context) }
                            runOnUiThread {
                                connected.fold({ result.success(it) },{ result.error("android_setup",it.message,null) })
                            }
                        },"ChessPilot setup").start()
                    }
                    "status" -> result.success(PilotRuntime.status(applicationContext))
                    "shareLogs" -> {
                        val reply=org.json.JSONObject(PlatformBridge.request(org.json.JSONObject().put("command","diagnostics").put("include_tail",true).toString()))
                        check(reply.optBoolean("ok")) {reply.optString("error")}
                        val details=reply.getJSONObject("result")
                        val folder=java.io.File(cacheDir,"diagnostics").apply{mkdirs()}
                        val file=java.io.File(folder,"chesspilot-diagnostics.txt")
                        file.writeText("ChessAssist diagnostics\n${details.getJSONObject("system").toString(2)}\nFile logging: ${details.optString("write_error")}\nDropped file records: ${details.optLong("dropped_records")}\n\n${details.optString("tail")}")
                        val uri=androidx.core.content.FileProvider.getUriForFile(this,"$packageName.diagnostics",file)
                        val send=Intent(Intent.ACTION_SEND).setType("text/plain")
                            .putExtra(Intent.EXTRA_STREAM,uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                        send.clipData=android.content.ClipData.newRawUri("ChessAssist recent logs",uri)
                        startActivity(Intent.createChooser(send,"Share recent ChessAssist logs"))
                        result.success(null)
                    }
                    "updateDevice" -> result.success(updateDevice())
                    "canInstallPackages" -> result.success(canInstallPackages())
                    "requestInstallPermission" -> {
                        requestInstallPermission()
                        result.success(null)
                    }
                    "installApk" -> {
                        val args = call.arguments as? Map<*, *>
                        val apkPath = args?.get("path") as? String
                        val sha256 = args?.get("sha256") as? String ?: ""
                        installApk(apkPath, sha256, result)
                    }
                    "openUrl" -> {
                        openReleasePage(call.arguments as? String)
                        result.success(null)
                    }
                    "disableBatteryOptimization" -> {
                        if (Build.VERSION.SDK_INT >= 23) {
                            val pm = getSystemService(android.os.PowerManager::class.java)
                            if (pm != null && !pm.isIgnoringBatteryOptimizations(packageName)) {
                                try {
                                    startActivity(
                                        Intent(
                                            Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                                            Uri.parse("package:$packageName"),
                                        ),
                                    )
                                } catch (_: Exception) {
                                    startActivity(
                                        Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS),
                                    )
                                }
                            }
                        }
                        result.success(null)
                    }
                    "enableOverlay" -> {
                        val overlayIntent = if (Build.VERSION.SDK_INT >= 23) {
                            Intent(
                                Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                                Uri.parse("package:$packageName"),
                            )
                        } else {
                            Intent(
                                Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                                Uri.fromParts("package", packageName, null),
                            )
                        }
                        try {
                            startActivity(overlayIntent)
                        } catch (_: Exception) {
                            startActivity(
                                Intent(
                                    Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                                    Uri.fromParts("package", packageName, null),
                                ),
                            )
                        }
                        result.success(null)
                    }
                    "enableTouch" -> {
                        startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
                        result.success(null)
                    }
                    "appInfo" -> {
                        startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                            Uri.fromParts("package", packageName, null)))
                        result.success(null)
                    }
                    "startCapture" -> {
                        check(PilotTouchService.current != null) { "Enable ChessAssist touch control in Accessibility first" }
                        check(!consentPending && PilotRuntime.captureEpoch == 0L) { "Capture is already starting or active" }
                        consentPending = true
                        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 902)
                        } else requestCaptureConsent()
                        result.success(null)
                    }
                    "showControls" -> {
                        check(PilotRuntime.captureEpoch != 0L && PilotTouchService.current != null) { "Enable touch control and screen sharing first" }
                        moveTaskToBack(true)
                        result.success(null)
                    }
                    "exit" -> PilotRuntime.exit(applicationContext) { error ->
                        if (error == null) result.success(null) else result.error("android_stop", error, null)
                    }
                    "stopCapture" -> {
                        PilotRuntime.stopCapture("Screen sharing stopped")
                        stopService(Intent(this, ProjectionService::class.java))
                        result.success(null)
                    }
                    else -> result.notImplemented()
                }
            } catch (error: Exception) { result.error("android_setup", error.message, null) }
        }
    }
    // Native in-app updates: Flutter downloads the APK into cacheDir/updates, then
    // hands it to Android's package installer via FileProvider after checking the
    // "Install unknown apps" permission and optional SHA-256 digest.
    private fun canInstallPackages(): Boolean =
        Build.VERSION.SDK_INT < 26 || packageManager.canRequestPackageInstalls()

    private fun requestInstallPermission() {
        val intent = if (Build.VERSION.SDK_INT >= 26) {
            Intent(
                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:$packageName"),
            )
        } else {
            Intent(
                Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                Uri.fromParts("package", packageName, null),
            )
        }
        try {
            startActivity(intent)
        } catch (_: Exception) {
            startActivity(
                Intent(
                    Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.fromParts("package", packageName, null),
                ),
            )
        }
    }

    private fun signerDigests(info: android.content.pm.PackageInfo?): Set<String> {
        if (info == null) return emptySet()
        val sigs = if (Build.VERSION.SDK_INT >= 28) {
            val signing = info.signingInfo ?: return emptySet()
            if (signing.hasMultipleSigners()) signing.apkContentsSigners
            else signing.signingCertificateHistory
        } else {
            @Suppress("DEPRECATION")
            info.signatures
        } ?: return emptySet()
        return sigs.map { sig ->
            java.security.MessageDigest.getInstance("SHA-256")
                .digest(sig.toByteArray())
                .joinToString("") { "%02x".format(it) }
        }.toSet()
    }

    private fun hasMatchingSignature(apkFile: java.io.File): Boolean? {
        val flags = if (Build.VERSION.SDK_INT >= 28) {
            PackageManager.GET_SIGNING_CERTIFICATES
        } else {
            @Suppress("DEPRECATION")
            PackageManager.GET_SIGNATURES
        }
        val installed = runCatching { packageManager.getPackageInfo(packageName, flags) }.getOrNull()
        val archive = runCatching { packageManager.getPackageArchiveInfo(apkFile.path, flags) }.getOrNull()
            ?: return null
        val installedSigners = signerDigests(installed)
        val archiveSigners = signerDigests(archive)
        if (installedSigners.isEmpty() || archiveSigners.isEmpty()) return null
        return installedSigners == archiveSigners
    }

    private fun installApk(apkPath: String?, sha256: String, result: MethodChannel.Result) {
        if (apkPath.isNullOrBlank()) {
            result.error("invalid_apk", "Missing update APK path", null)
            return
        }
        if (!canInstallPackages()) {
            result.error(
                "install_permission_required",
                "Allow 'Install unknown apps' for ChessAssist to install updates",
                null,
            )
            return
        }
        val updatesDir = java.io.File(cacheDir, "updates").canonicalFile
        val apkFile = java.io.File(apkPath).canonicalFile
        if (!apkFile.path.startsWith(updatesDir.path + java.io.File.separator) ||
            !apkFile.isFile ||
            !apkFile.name.endsWith(".apk", ignoreCase = true)
        ) {
            result.error("invalid_apk", "Update file is missing or invalid", null)
            return
        }
        Thread({
            var errorCode = "invalid_apk"
            val verificationError = runCatching {
                val expected = sha256.removePrefix("sha256:").lowercase()
                if (expected.isNotEmpty()) {
                    val digest = java.security.MessageDigest.getInstance("SHA-256")
                    apkFile.inputStream().buffered().use { stream ->
                        val buffer = ByteArray(8192)
                        while (true) {
                            val read = stream.read(buffer)
                            if (read <= 0) break
                            digest.update(buffer, 0, read)
                        }
                    }
                    val actual = digest.digest().joinToString("") { "%02x".format(it) }
                    check(actual == expected) { "Downloaded APK failed integrity check" }
                }
                if (hasMatchingSignature(apkFile) == false) {
                    errorCode = "signature_mismatch"
                    error(
                        "This update was signed with a different key than your installed ChessAssist. " +
                            "Save it from the release page, uninstall the old app, and install the new APK " +
                            "(or configure permanent signing secrets in GitHub for in-place updates).",
                    )
                }
            }.exceptionOrNull()
            runOnUiThread {
                if (verificationError != null) {
                    result.error(errorCode, verificationError.message, null)
                    return@runOnUiThread
                }
                try {
                    val uri = androidx.core.content.FileProvider.getUriForFile(
                        this,
                        "$packageName.diagnostics",
                        apkFile,
                    )
                    val intent = Intent(Intent.ACTION_VIEW).apply {
                        setDataAndType(uri, "application/vnd.android.package-archive")
                        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    }
                    startActivity(intent)
                    result.success(null)
                } catch (error: Exception) {
                    result.error("install_failed", "Could not start installer: ${error.message}", null)
                }
            }
        }, "ChessAssist update verify").start()
    }

    @Suppress("DEPRECATION")
    private fun updateDevice(): Map<String, Any> {
        val info = packageManager.getPackageInfo(packageName, 0)
        val buildCode = if (Build.VERSION.SDK_INT >= 28) info.longVersionCode else info.versionCode.toLong()
        return mapOf(
            "abi" to Build.SUPPORTED_ABIS.firstOrNull().orEmpty(),
            "dir" to java.io.File(cacheDir, "updates").path,
            "versionCode" to buildCode,
        )
    }
    /** Only this project's release pages and downloads; the update pop-up is the only caller. */
    private fun openReleasePage(url: String?) {
        check(url!=null && url.startsWith("https://github.com/shahir-ali-0139/ChessAssist/releases/") && url.length<300 &&
            url.all{it.isLetterOrDigit() && it.code<128 || it in "/:.-_"}) {"Refusing to open that address"}
        startActivity(Intent(Intent.ACTION_VIEW,Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE))
    }
    private fun requestCaptureConsent() {
        try {
            val manager = getSystemService(MediaProjectionManager::class.java)
            val intent = if (Build.VERSION.SDK_INT >= 34) manager.createScreenCaptureIntent(MediaProjectionConfig.createConfigForDefaultDisplay())
                else manager.createScreenCaptureIntent()
            @Suppress("DEPRECATION") startActivityForResult(intent, 901)
        } catch (error: Exception) {
            consentPending = false
            PilotRuntime.platformError = "Cannot request screen sharing: ${error.message}"
        }
    }
    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == 902 && consentPending) requestCaptureConsent()
    }
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != 901) return
        consentPending = false
        if (resultCode != Activity.RESULT_OK || data == null) {
            PilotRuntime.platformError = "Screen sharing permission was not granted"
            return
        }
        val intent = Intent(this, ProjectionService::class.java).setAction(ProjectionService.START).putExtra("token", data)
        try {
            if (Build.VERSION.SDK_INT >= 26) startForegroundService(intent) else startService(intent)
        } catch (error: Exception) { PilotRuntime.platformError = "Capture service could not start: ${error.message}" }
    }
}
