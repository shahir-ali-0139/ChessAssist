import 'dart:async';
import 'dart:isolate';
import 'dart:io';
import 'package:flutter/foundation.dart';
import 'android_platform.dart';
import 'native_client.dart';

/// The snapshot is presentation data; Rust owns all settings and session state.
class PilotController extends ChangeNotifier {
  final AndroidPlatform? android;
  PilotController({AndroidPlatform? android})
    : android = android ?? (Platform.isAndroid ? AndroidPlatform() : null);
  bool get isAndroid => android != null;
  bool get isWindows => !isAndroid && Platform.isWindows;
  Map<String, dynamic>? platformState;
  Map<String, dynamic> _resources = {};

  /// Extra paths sent with every initialize command, for tests that run outside the
  /// packaged app (for example ONNX Runtime's `runtime_path`).
  @visibleForTesting
  void addResources(Map<String, dynamic> values) => _resources.addAll(values);
  bool _connecting = false;
  bool _refreshingPlatform = false;
  bool _captureAttempted = false;
  NativeClient? _client;
  int? _session;
  Timer? _timer;
  Map<String, dynamic>? state;
  String? error;
  bool setupAttempted = false;
  bool _disposed = false;
  Future<void>? _closing;

  void initialize({bool initializeEngine = true, NativeClient? client}) {
    if (_disposed || _session != null || _connecting || _closing != null) {
      return;
    }
    if (android != null) {
      unawaited(_initializeAndroid(initializeEngine, client));
      return;
    }
    try {
      _client = client ?? NativeClient.discover();
      final result = _client!.request({'command': 'open'});
      _session = result['session'] as int;
      state = result['state'] as Map<String, dynamic>;
      if (isWindows) {
        command('configure', {'color': 'auto', 'engine': 'stockfish'});
      }
      if (initializeEngine) command('initialize');
    } catch (e) {
      error = '$e';
    }
    notifyListeners();
  }

  Future<void> _initializeAndroid(
    bool initializeEngine,
    NativeClient? client,
  ) async {
    _connecting = true;
    try {
      final connected = await android!.connect();
      if (_disposed) return;
      _client = client ?? NativeClient.discover();
      _session = connected['session'] as int;
      state = connected['state'] as Map<String, dynamic>;
      _resources = connected['resources'] as Map<String, dynamic>;
      platformState = connected['platform'] as Map<String, dynamic>;
      if (state!['auto_color'] != true || state!['mode'] != 'click') {
        command('configure', {'color': 'auto', 'mode': 'click'});
      }
      if (initializeEngine &&
          state!['engine_ready'] != true &&
          state!['busy'] != true) {
        command('initialize_engine');
      }
      _timer ??= Timer.periodic(const Duration(milliseconds: 750), (_) {
        command('status');
        unawaited(refreshPlatform());
      });
    } catch (e) {
      if (!_disposed) error = '$e';
    } finally {
      _connecting = false;
      if (!_disposed) notifyListeners();
    }
  }

  Future<void> refreshPlatform() async {
    if (_disposed || android == null || _refreshingPlatform) return;
    _refreshingPlatform = true;
    try {
      final next = await android!.status();
      if (_disposed) return;
      platformState = next;
      if (next['capture'] != true) _captureAttempted = false;
      if (next['capture'] == true &&
          next['touch'] == true &&
          !_captureAttempted &&
          state?['engine_ready'] == true &&
          state?['capture_ready'] != true &&
          state?['busy'] != true) {
        _captureAttempted = true;
        command('initialize_capture');
      }
    } catch (e) {
      if (!_disposed) error = '$e';
    } finally {
      _refreshingPlatform = false;
      if (!_disposed) notifyListeners();
    }
  }

  Future<void> platformAction(String name) async {
    try {
      if (name == 'exit') command('stop');
      await android!.action(name);
      if (name == 'exit') {
        _timer?.cancel();
        _timer = null;
      } else if (!_disposed) {
        await refreshPlatform();
      }
    } catch (e) {
      if (!_disposed) {
        error = '$e';
        notifyListeners();
      }
    }
  }

  void configure(Map<String, dynamic> values) {
    final next = <String, dynamic>{...values};
    // Enforce Stockfish as the only engine and Click as the only move mode.
    if (next.containsKey('engine')) next['engine'] = 'stockfish';
    if (next.containsKey('mode')) next['mode'] = 'click';
    // Android permanently enforces AUTO pawn-color detection.
    if (isAndroid && next.containsKey('color')) next['color'] = 'auto';
    command('configure', next);
  }

  Future<Map<String, dynamic>> diagnostics() async {
    final path = _client?.path ?? NativeClient.discover().path;
    return Isolate.run(
      () => NativeClient(
        path,
      ).request({'command': 'diagnostics', 'include_tail': true}),
    );
  }

  /// Installed Android versionCode for comparing against rolling `latest` releases.
  Future<int> installedBuildNumber() async {
    if (android == null) return 0;
    try {
      final device = await android!.updateDevice();
      final code = device['versionCode'];
      return code is int ? code : (code as num?)?.toInt() ?? 0;
    } catch (_) {
      return 0;
    }
  }

  /// How this copy was installed, the phone's CPU type, and where to download updates.
  Future<({String kind, String abi, Directory folder})> updateTarget() async {
    if (android != null) {
      final device = await android!.updateDevice();
      return (
        kind: 'android',
        abi: device['abi'] as String,
        folder: Directory(device['dir'] as String),
      );
    }
    final path = _client?.path ?? NativeClient.discover().path;
    final reply = await Isolate.run(
      () => NativeClient(path).request({'command': 'update_kind'}),
    );
    return (
      kind: reply['kind'] as String,
      abi: '',
      folder: desktopUpdateFolder(),
    );
  }

  /// Linux's temporary folder is shared by every account, so updates go to the user's own
  /// cache there. Windows and macOS temporary folders are already per-user.
  static Directory desktopUpdateFolder() {
    final env = Platform.environment;
    final separator = Platform.pathSeparator;
    if (Platform.isLinux) {
      final cache = env['XDG_CACHE_HOME']?.startsWith('/') == true
          ? env['XDG_CACHE_HOME']!
          : '${env['HOME']}/.cache';
      return Directory('$cache/chesspilot/updates');
    }
    return Directory(
      '${Directory.systemTemp.path}${separator}chesspilot-updates',
    );
  }

  /// Why the last update didn't install, if it failed: the Windows and Mac helpers
  /// leave the reason beside the download. Read it before [clearOldUpdates] removes the folder.
  Future<String?> lastUpdateFailure() async {
    if (android != null) return null;
    try {
      final file = File(
        '${desktopUpdateFolder().path}${Platform.pathSeparator}update-failed.txt',
      );
      if (!await file.exists()) return null;
      final reason = (await file.readAsString()).trim();
      return reason.isEmpty ? 'Unknown error' : reason;
    } catch (_) {
      return null;
    }
  }

  /// Removes downloads left by an earlier update; the installers do not clean up after
  /// themselves, and Android APKs are about 100 MB.
  Future<void> clearOldUpdates() async {
    try {
      final folder = (await updateTarget()).folder;
      if (await folder.exists()) await folder.delete(recursive: true);
    } catch (_) {
      // A file still in use (such as a setup that is finishing) is removed next time.
    }
  }

  /// Checks whether this app can hand a downloaded APK to Android's installer.
  Future<bool> canInstallUpdates() async {
    if (android != null) return android!.canInstallPackages();
    return true;
  }

  /// Opens Android Settings for the "Install unknown apps" permission.
  Future<void> requestInstallPermission() async {
    if (android != null) await android!.requestInstallPermission();
  }

  /// Checks the file's SHA-256 and starts installing it. On desktop, ChessAssist must
  /// quit next so the installer can replace it. On Android, the native package installer
  /// opens directly inside the app.
  Future<void> installUpdate(File file, String sha256) async {
    if (android != null) {
      await android!.installApk(file.path, sha256);
      return;
    }
    final path = _client?.path ?? NativeClient.discover().path;
    await Isolate.run(
      () => NativeClient(path).request({
        'command': 'apply_update',
        'path': file.path,
        'sha256': sha256,
      }),
    );
  }

  Future<void> openReleasePage(String url) async {
    if (android != null) {
      await android!.openUrl(url);
      return;
    }
    final path = _client?.path ?? NativeClient.discover().path;
    await Isolate.run(
      () => NativeClient(
        path,
      ).request({'command': 'open_release_page', 'url': url}),
    );
  }

  Future<void> openLogs() async {
    if (android != null) {
      await android!.action('shareLogs');
      return;
    }
    final path = _client?.path ?? NativeClient.discover().path;
    await Isolate.run(
      () => NativeClient(path).request({'command': 'open_log_folder'}),
    );
  }

  /// Why a global shortcut is unavailable on this computer, or null when all three work.
  String? hotkeyProblem;

  /// The global shortcuts (play, auto, stop) pressed since the last call. Desktop only; the
  /// first call starts the native listener.
  List<String> takeHotkeys() {
    if (_disposed || isAndroid || _client == null || _closing != null) {
      return const [];
    }
    try {
      final result = _client!.request({'command': 'hotkeys'});
      hotkeyProblem = result['error'] as String?;
      return (result['keys'] as List).cast<String>();
    } catch (_) {
      return const [];
    }
  }

  void command(String name, [Map<String, dynamic> values = const {}]) {
    if (_disposed || _session == null || _closing != null) return;
    if (name == 'initialize' || name == 'initialize_engine') {
      setupAttempted = true;
    }
    try {
      final result = _client!.request({
        if (name.startsWith('initialize')) ..._resources,
        ...values,
        'command': name,
        'session': _session,
      });
      state = result['state'] as Map<String, dynamic>;
      error = state!['error'] as String?;
      if (state!['busy'] == true && _timer == null) {
        _timer = Timer.periodic(Duration(milliseconds: isAndroid ? 750 : 100), (
          _,
        ) {
          command('status');
          if (isAndroid) unawaited(refreshPlatform());
        });
      } else if (state!['busy'] != true && android == null) {
        _timer?.cancel();
        _timer = null;
      }
    } catch (e) {
      error = '$e';
      if (!isAndroid) {
        _timer?.cancel();
        _timer = null;
      }
    }
    notifyListeners();
  }

  Future<void> close() => _closing ??= _closeNative();

  Future<void> _closeNative() async {
    _timer?.cancel();
    _timer = null;
    final session = _session;
    final path = _client?.path;
    // The Android service owns the session while the Activity is backgrounded/recreated.
    if (android != null) {
      _session = null;
      return;
    }
    try {
      if (session != null && path != null) {
        await Isolate.run(() {
          NativeClient(path).request({'command': 'close', 'session': session});
        });
      }
      _session = null;
    } catch (_) {
      _closing = null;
      rethrow;
    }
  }

  @override
  void dispose() {
    _disposed = true;
    unawaited(
      close().catchError((Object error, StackTrace stack) {
        FlutterError.reportError(
          FlutterErrorDetails(
            exception: error,
            stack: stack,
            context: ErrorDescription('closing the native session'),
          ),
        );
      }),
    );
    super.dispose();
  }
}
