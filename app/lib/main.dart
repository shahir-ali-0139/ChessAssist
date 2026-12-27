import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'dart:ui' show AppExitResponse;
import 'dart:async';
import 'dart:io' show Platform, ProcessSignal;
import 'pilot_controller.dart';
import 'diagnostics.dart';
import 'desktop_platform.dart';
import 'update_check.dart';
import 'update_dialog.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  installErrorReporting();
  runApp(const ChessPilotApp());
}

class ChessPilotApp extends StatelessWidget {
  final PilotController? controller;
  const ChessPilotApp({super.key, this.controller});
  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'ChessAssist',
    debugShowCheckedModeBanner: false,
    theme: ThemeData(
      brightness: Brightness.dark,
      useMaterial3: true,
      // Stockfish-inspired palette: deep olive-charcoal surfaces, stone-cream ink, sage accents.
      scaffoldBackgroundColor: const Color(0xff1b211a),
      colorScheme: ColorScheme.fromSeed(
        seedColor: const Color(0xff5a6f4c),
        brightness: Brightness.dark,
        primary: const Color(0xff9bb883),
        onPrimary: const Color(0xff181d17),
        secondary: const Color(0xffc2c4b5),
        surface: const Color(0xff232b21),
        error: const Color(0xffd97770),
      ),
      cardTheme: const CardThemeData(
        color: Color(0xff232b21),
        elevation: 0,
        margin: EdgeInsets.zero,
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.all(Radius.circular(12)),
          side: BorderSide(color: Color(0xff3c4738)),
        ),
      ),
      filledButtonTheme: FilledButtonThemeData(
        style: FilledButton.styleFrom(
          backgroundColor: const Color(0xff556b47),
          foregroundColor: const Color(0xfff1f2eb),
          minimumSize: const Size(0, 44),
          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(8),
          ),
          textStyle: const TextStyle(
            fontSize: 15,
            fontWeight: FontWeight.w600,
            letterSpacing: 0.2,
          ),
        ),
      ),
      outlinedButtonTheme: OutlinedButtonThemeData(
        style: OutlinedButton.styleFrom(
          foregroundColor: const Color(0xffd5d7ca),
          side: const BorderSide(color: Color(0xff4a5645)),
          minimumSize: const Size(0, 40),
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(8),
          ),
        ),
      ),
      textButtonTheme: TextButtonThemeData(
        style: TextButton.styleFrom(
          foregroundColor: const Color(0xffb7caa4),
        ),
      ),
      sliderTheme: SliderThemeData(
        trackHeight: 4,
        trackGap: 0,
        inactiveTrackColor: const Color(0xff465242),
        tickMarkShape: SliderTickMarkShape.noTickMark,
        thumbShape: const RoundSliderThumbShape(enabledThumbRadius: 8),
        overlayShape: const RoundSliderOverlayShape(overlayRadius: 16),
      ),
      dividerTheme: const DividerThemeData(
        color: Color(0xff3c4738),
        thickness: 1,
      ),
      dialogTheme: const DialogThemeData(
        backgroundColor: Color(0xff232b21),
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.all(Radius.circular(14)),
          side: BorderSide(color: Color(0xff3c4738)),
        ),
      ),
      snackBarTheme: const SnackBarThemeData(
        backgroundColor: Color(0xff2c3529),
        contentTextStyle: TextStyle(color: Color(0xffe9ebe2)),
      ),
    ),
    home: PilotControls(controller: controller),
  );
}

class PilotControls extends StatefulWidget {
  final PilotController? controller;
  const PilotControls({super.key, this.controller});
  @override
  State<PilotControls> createState() => _PilotControlsState();
}

class _PilotControlsState extends State<PilotControls> {
  late final PilotController controller;
  late final AppLifecycleListener lifecycle;
  final playKey = GlobalKey();
  bool requestingPlay = false;
  bool _autoStartedWindows = false;
  bool? setupWindow;
  int? setupHeight;
  final setupKey = GlobalKey();
  UpdateInfo? update;
  bool updateDismissed = false;

  /// Why the last update didn't install, shown in the next update pop-up.
  String? updateFailure;

  /// "Later" closes the pop-up; the small notice stays so the update is one tap away.
  void showUpdate(UpdateInfo info) => showDialog<void>(
    context: context,
    barrierDismissible: false,
    builder: (_) => UpdateDialog(
      controller: controller,
      update: info,
      previousFailure: updateFailure,
    ),
  );

  Widget _updateNotice(UpdateInfo info) => Container(
    padding: const EdgeInsets.fromLTRB(12, 8, 4, 8),
    decoration: BoxDecoration(
      color: const Color(0xff9bb883).withValues(alpha: 0.1),
      border: Border.all(color: const Color(0xff9bb883).withValues(alpha: 0.35)),
      borderRadius: BorderRadius.circular(6),
    ),
    child: Row(
      children: [
        Expanded(
          child: Text(
            'A new version of ChessAssist is ready.',
            style: const TextStyle(fontSize: 13),
          ),
        ),
        TextButton(
          onPressed: () => showUpdate(info),
          child: const Text('Update'),
        ),
        IconButton(
          tooltip: 'Not now',
          iconSize: 18,
          onPressed: () => setState(() => updateDismissed = true),
          icon: const Icon(Icons.close),
        ),
      ],
    ),
  );

  /// [returnPointer] puts the mouse back on the Play button after the move; a global shortcut
  /// leaves it on the board, where the player is.
  Future<void> play({bool returnPointer = true}) async {
    if (!canPlay || requestingPlay) return;
    requestingPlay = true;
    final generation = controller.state!['generation'];
    Map<String, dynamic>? target;
    try {
      final box = playKey.currentContext?.findRenderObject();
      if (returnPointer &&
          !controller.isAndroid &&
          box is RenderBox &&
          box.hasSize) {
        try {
          target = await DesktopPlatform.returnTarget(
            box.localToGlobal(box.size.center(Offset.zero)),
          );
        } catch (error, stack) {
          FlutterError.reportError(
            FlutterErrorDetails(
              exception: error,
              stack: stack,
              context: ErrorDescription('reading the pointer return target'),
            ),
          );
        }
      }
      if (Platform.isMacOS) await DesktopPlatform.focusBoard();
      if (mounted && canPlay && generation == controller.state!['generation']) {
        controller.command('play', {'return_target': ?target});
      }
    } finally {
      requestingPlay = false;
    }
  }

  /// White, Black, Auto (found from the board on Play) or null before choosing.
  /// On Android and Windows, player color is permanently AUTO.
  String? get color => controller.isAndroid || controller.isWindows
      ? 'Auto'
      : switch (controller.state?['color']) {
          'w' => 'White',
          'b' => 'Black',
          _ => controller.state?['auto_color'] == true ? 'Auto' : null,
        };
  String get workflowState =>
      (controller.state?['workflow_state'] as String?) ?? 'IDLE';
  String get detectedColorLabel => switch (controller.state?['color']) {
    'w' => 'AUTO · White at bottom',
    'b' => 'AUTO · Black at bottom',
    _ => 'AUTO · Detects automatically',
  };
  int get depth => controller.state!['depth'] as int;
  bool get kingside => controller.state!['kingside'] as bool;
  bool get queenside => controller.state!['queenside'] as bool;
  bool get canPlay =>
      color != null &&
      controller.state!['game_result'] == null &&
      controller.state!['auto_mode'] != true &&
      controller.state!['busy'] != true &&
      controller.state!['engine_ready'] == true &&
      controller.state!['automation_ready'] == true;
  bool get autoMode => controller.state!['auto_mode'] == true;
  bool get canStartAuto =>
      canPlay && controller.state!['auto_available'] == true;
  Timer? hotkeys;
  List<StreamSubscription<ProcessSignal>> signals = const [];
  void toggleAuto() => setAuto(!autoMode);
  Future<void> setAuto(bool enabled) async {
    if (enabled ? !canStartAuto : !autoMode) return;
    if (enabled && Platform.isMacOS) await DesktopPlatform.focusBoard();
    if (!mounted) return;
    controller.command('set_auto', {'enabled': enabled});
  }

  void selectColor(String value) => controller.configure({
    'color': switch (value) {
      'White' => 'w',
      'Black' => 'b',
      _ => 'auto',
    },
  });
  void changeColor() {
    controller.command('stop');
    controller.configure({'color': null});
  }

  /// With Auto, a new game finds the color again instead of going back to the picker.
  void newGame() {
    if (controller.state?['auto_color'] != true) return changeColor();
    controller.command('stop');
    controller.configure({'color': 'auto'});
  }

  void refresh() {
    if (!mounted) return;
    if (controller.isWindows &&
        !_autoStartedWindows &&
        controller.state?['engine_ready'] == true &&
        controller.state?['automation_ready'] == true &&
        controller.state?['auto_color'] == true &&
        controller.state?['busy'] != true &&
        controller.state?['auto_mode'] != true &&
        controller.state?['game_result'] == null) {
      _autoStartedWindows = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted &&
            controller.state?['busy'] != true &&
            controller.state?['auto_mode'] != true) {
          controller.command('set_auto', {'enabled': true});
        }
      });
    }
    setState(() {});
    WidgetsBinding.instance.addPostFrameCallback((_) => _syncSetupWindow());
  }

  void _syncSetupWindow() {
    if (!mounted || controller.isAndroid || controller.state == null) return;
    final enabled = _compactSetup;
    final box = setupKey.currentContext?.findRenderObject();
    final height = enabled && box is RenderBox && box.hasSize
        ? box.size.height.ceil().clamp(160, 600)
        : 160;
    if (setupWindow == enabled && setupHeight == height) return;
    setupWindow = enabled;
    setupHeight = height;
    DesktopPlatform.setupWindow(enabled, height: height).catchError((
      Object error,
      StackTrace stack,
    ) {
      setupWindow = null;
      FlutterError.reportError(
        FlutterErrorDetails(
          exception: error,
          stack: stack,
          context: ErrorDescription('switching the Stockfish setup window'),
        ),
      );
    });
  }

  @override
  void initState() {
    super.initState();
    controller = widget.controller ?? PilotController();
    controller.addListener(refresh);
    controller.initialize();
    // Tests never reach the network.
    if (widget.controller == null &&
        !Platform.environment.containsKey('FLUTTER_TEST')) {
      // Wait a moment so the check never slows down startup.
      Future.delayed(const Duration(seconds: 5), () async {
        updateFailure = await controller.lastUpdateFailure();
        await controller.clearOldUpdates();
        final build = await controller.installedBuildNumber();
        return checkForUpdate(currentBuild: build);
      }).then((found) {
        if (mounted && found != null) {
          setState(() => update = found);
          // Never interrupt a move or Auto; the small notice is enough then.
          final idle =
              controller.state?['busy'] != true &&
              controller.state?['auto_mode'] != true;
          if (idle) showUpdate(found);
        }
      });
    }
    // Tests never take keys away from the machine they run on.
    if (!controller.isAndroid &&
        !Platform.environment.containsKey('FLUTTER_TEST')) {
      // Alt+Shift+P / A / S work while another window has the keyboard (native/runtime hotkeys.rs).
      hotkeys = Timer.periodic(const Duration(milliseconds: 100), (_) {
        if (!mounted || controller.state == null) return;
        // Stop always works. Play and Auto wait while a dialog is open (an update, the logs),
        // as the single keys do.
        final open = ModalRoute.of(context)?.isCurrent ?? true;
        for (final key in controller.takeHotkeys()) {
          switch (key) {
            case 'play':
              if (open) play(returnPointer: false);
            case 'auto':
              if (open || autoMode) toggleAuto();
            case 'stop':
              controller.command('stop');
          }
        }
      });
      // Wayland hides other windows' keys from apps, so a compositor key binding sends these.
      if (Platform.isLinux) {
        signals = [
          ProcessSignal.sigusr1.watch().listen((_) {
            if (mounted && controller.state != null) {
              play(returnPointer: false);
            }
          }),
          ProcessSignal.sigusr2.watch().listen((_) {
            if (mounted && controller.state != null) toggleAuto();
          }),
        ];
      }
    }
    lifecycle = AppLifecycleListener(
      onExitRequested: () async {
        if (controller.isAndroid) return AppExitResponse.exit;
        controller.command('stop');
        try {
          await controller.close();
          return AppExitResponse.exit;
        } catch (error, stack) {
          controller.error = 'Cannot close ChessAssist: $error';
          refresh();
          FlutterError.reportError(
            FlutterErrorDetails(
              exception: error,
              stack: stack,
              context: ErrorDescription('waiting for native shutdown'),
            ),
          );
          return AppExitResponse.cancel;
        }
      },
    );
  }

  @override
  void dispose() {
    hotkeys?.cancel();
    for (final signal in signals) {
      signal.cancel();
    }
    lifecycle.dispose();
    controller.removeListener(refresh);
    if (widget.controller == null) controller.dispose();
    super.dispose();
  }

  bool get busy => controller.state!['busy'] == true;
  bool get _showSetup {
    if (controller.isAndroid) {
      return controller.setupAttempted &&
          controller.state!['engine_ready'] != true;
    }
    return controller.state!['download'] != null ||
        busy && _setupOperation ||
        controller.setupAttempted &&
            (controller.state!['engine_ready'] != true ||
                !controller.isAndroid &&
                    controller.state!['capture_ready'] != true) ||
        controller.error != null && controller.state!['capture_ready'] != true;
  }

  bool get _compactSetup =>
      !controller.isAndroid &&
      _showSetup &&
      (controller.state!['engine_ready'] != true || busy && _setupOperation);

  /// Engine and capture setup take over the window; the Maia check does not.
  bool get _setupOperation {
    final operation = controller.state!['operation'] as String? ?? '';
    return operation.startsWith('initialize') &&
        operation != 'initialize_human';
  }

  Widget _header() => SizedBox(
    height: controller.isAndroid ? 48 : 40,
    child: Row(
      children: [
        SizedBox(
          width: controller.isAndroid ? 48 : 40,
          child: color == null || controller.isAndroid || controller.isWindows
              ? null
              : IconButton(
                  tooltip: 'Back to the color screen (Esc)',
                  onPressed: changeColor,
                  icon: const Icon(Icons.arrow_back, size: 20),
                  padding: EdgeInsets.zero,
                ),
        ),
        const Expanded(
          child: FittedBox(
            fit: BoxFit.scaleDown,
            child: Text(
              'ChessAssist',
              style: TextStyle(
                color: Color(0xffd2d4c6),
                fontSize: 25,
                fontWeight: FontWeight.w700,
                letterSpacing: 0.6,
              ),
            ),
          ),
        ),
        SizedBox(
          width: controller.isAndroid ? 48 : 40,
          child: IconButton(
            tooltip: controller.isAndroid ? 'Help and logs' : 'Shortcuts',
            icon: Icon(
              controller.isAndroid
                  ? Icons.help_outline
                  : Icons.keyboard_outlined,
              size: 22,
            ),
            padding: EdgeInsets.zero,
            onPressed: () => showDialog<void>(
              context: context,
              builder: (_) => AlertDialog(
                scrollable: true,
                title: Text(
                  controller.isAndroid
                      ? 'Phone controls'
                      : 'Keyboard shortcuts',
                ),
                content: Text(
                  controller.isAndroid
                      ? 'Pawn color is permanently AUTO. ChessAssist automatically detects whether White or Black is at the bottom of your board and re-detects it for each new game.\n\nEnable touch control, grant floating overlay permission, and share your entire display.\n\nSwitch to your chessboard and use the single circular floating Play / Pause button:\n• Play — immediately starts detecting board & color, analyzing with Stockfish, executing validated moves, and tracking opponent replies until the match ends.\n• Pause — immediately cancels pending work, preserves game state, and switches back to Play.\n• Drag the circle anywhere along the screen edge to reposition it.'
                      : Platform.isWindows
                      ? 'Color screen\nF — find my color from the board (Auto)\nW / B — White / Black\n\nWhile guiding\nP — show best move arrow\nA — Auto Guide on / off (graphical arrow only; no mouse/touch control)\nK / Q — kingside / queenside castling\nEsc — stop and go back to the color screen\n\nAnywhere\n← / → — depth (Stockfish)\n\nWithout clicking ChessAssist first\nAlt+Shift+P / A / S — show guide / Auto Guide on or off / stop${controller.hotkeyProblem == null ? '' : '\n\n${controller.hotkeyProblem}'}'
                      : 'Color screen\nF — find my color from the board (Auto)\nW / B — White / Black\nD / C — drag / click moves\n\nWhile playing\nP — play next move\nA — Auto play on / off (start on your turn)\nK / Q — kingside / queenside castling\nEsc — stop and go back to the color screen\n\nAnywhere\n← / → — depth (Stockfish) or rating (Maia)\n\nWithout clicking ChessPilot first\n${Platform.isMacOS ? '⌥⇧P / ⌥⇧A / ⌥⇧S' : 'Alt+Shift+P / A / S'} — play next move / Auto on or off / stop${controller.hotkeyProblem == null ? '' : '\n\n${controller.hotkeyProblem}'}',
                ),
                actions: [
                  TextButton(
                    onPressed: checkingUpdate ? null : () {
                      Navigator.of(context).pop();
                      _manualUpdateCheck();
                    },
                    child: Text(checkingUpdate ? 'Checking…' : 'Check updates'),
                  ),
                  TextButton(
                    onPressed: () => showDialog<void>(
                      context: context,
                      builder: (_) => DiagnosticsDialog(controller: controller),
                    ),
                    child: const Text('Diagnostics / logs'),
                  ),
                  TextButton(
                    onPressed: () => Navigator.of(context).pop(),
                    child: const Text('Close'),
                  ),
                ],
              ),
            ),
          ),
        ),
        if (controller.isAndroid)
          IconButton(
            tooltip: 'Stop sharing and exit',
            onPressed: () => controller.platformAction('exit'),
            icon: const Icon(Icons.close, size: 22),
          ),
      ],
    ),
  );

  Widget _setup() {
    WidgetsBinding.instance.addPostFrameCallback((_) => _syncSetupWindow());
    final download = controller.state!['download'] as Map?;
    final engineReady = controller.state!['engine_ready'] == true;
    return Card(
      key: setupKey,
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              controller.error != null
                  ? 'Setup needs attention'
                  : engineReady
                  ? 'Preparing screen capture'
                  : 'Preparing Stockfish',
              style: const TextStyle(fontSize: 16, fontWeight: FontWeight.w600),
            ),
            const SizedBox(height: 8),
            Text(
              controller.error ??
                  download?['stage'] as String? ??
                  controller.state!['status'] as String,
              style: const TextStyle(color: Colors.white70, fontSize: 13),
            ),
            if (download != null) ...[
              if (download['cpu'] != null)
                Padding(
                  padding: const EdgeInsets.only(top: 8),
                  child: Text(
                    download['cpu'] as String,
                    style: const TextStyle(fontSize: 12, color: Colors.white70),
                  ),
                ),
              const SizedBox(height: 12),
              LinearProgressIndicator(
                value:
                    download['total'] is num && (download['total'] as num) > 0
                    ? ((download['downloaded'] as num? ?? 0) /
                              (download['total'] as num))
                          .clamp(0, 1)
                          .toDouble()
                    : null,
              ),
              const SizedBox(height: 8),
              Wrap(
                alignment: WrapAlignment.spaceBetween,
                spacing: 12,
                children: [
                  if (download['total'] != null)
                    Text(
                      '${((download['downloaded'] as num? ?? 0) / 1048576).toStringAsFixed(1)} / ${((download['total'] as num) / 1048576).toStringAsFixed(1)} MB',
                      style: const TextStyle(fontSize: 12),
                    ),
                  if (download['bytes_per_second'] case final num speed)
                    Text(
                      '${(speed / 1048576).toStringAsFixed(1)} MB/s',
                      style: const TextStyle(fontSize: 12),
                    ),
                  if (download['total'] is num &&
                      (download['total'] as num) > 0)
                    Text(
                      '${(((download['downloaded'] as num? ?? 0) / (download['total'] as num)) * 100).clamp(0, 100).round()}%',
                      style: const TextStyle(fontSize: 12),
                    ),
                ],
              ),
            ] else if (busy) ...[
              const SizedBox(height: 12),
              const LinearProgressIndicator(),
            ],
            const SizedBox(height: 12),
            Align(
              alignment: Alignment.centerRight,
              child: OutlinedButton(
                onPressed: busy
                    ? () => controller.command('stop')
                    : () => controller.command(
                        engineReady ? 'initialize_capture' : 'initialize',
                      ),
                child: Text(busy ? 'Cancel' : 'Try again'),
              ),
            ),
          ],
        ),
      ),
    );
  }

  Future<void> _enablePhoneTouch() async {
    final allowed = await showDialog<bool>(
      context: context,
      builder: (dialogContext) => AlertDialog(
        title: const Text('Touch control for chess moves'),
        content: const SingleChildScrollView(
          child: Text(
            'ChessAssist uses Android Accessibility to tap chess pieces (Click mode) when you start automatic play. '
            'The touch service does not read accessibility window text.\n\n'
            'Screen sharing is a separate permission. Captured images are processed on your device. '
            'Stop pauses moves; Exit also ends screen sharing.\n\n'
            'Continue to Android settings, then choose ChessAssist touch control. You can disable it there at any time.',
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(dialogContext, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(dialogContext, true),
            child: const Text('Continue'),
          ),
        ],
      ),
    );
    if (allowed == true && mounted) {
      await controller.platformAction('enableTouch');
    }
  }

  Widget _statusRow(
    String label,
    String value, {
    required bool ok,
    bool warn = false,
  }) {
    final color = ok
        ? const Color(0xff9bb883)
        : warn
        ? const Color(0xffd8b86a)
        : const Color(0xffd97770);
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 4),
      child: Row(
        children: [
          Icon(
            ok
                ? Icons.check_circle_outline
                : warn
                ? Icons.warning_amber_rounded
                : Icons.radio_button_unchecked,
            size: 18,
            color: color,
          ),
          const SizedBox(width: 10),
          Expanded(
            child: Text(
              label,
              style: const TextStyle(fontSize: 13, color: Colors.white70),
            ),
          ),
          const SizedBox(width: 8),
          Flexible(
            child: Text(
              value,
              textAlign: TextAlign.end,
              style: TextStyle(
                fontSize: 12,
                fontWeight: FontWeight.w600,
                color: color,
              ),
            ),
          ),
        ],
      ),
    );
  }

  bool checkingUpdate = false;

  Future<void> _manualUpdateCheck() async {
    if (checkingUpdate) return;
    setState(() => checkingUpdate = true);
    try {
      final build = await controller.installedBuildNumber();
      final found = await checkForUpdate(currentBuild: build);
      if (!mounted) return;
      if (found != null) {
        setState(() {
          update = found;
          updateDismissed = false;
        });
        showUpdate(found);
      } else {
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(
            content: Text('You are on the latest ChessAssist build.'),
            duration: Duration(seconds: 2),
          ),
        );
      }
    } finally {
      if (mounted) setState(() => checkingUpdate = false);
    }
  }

  Widget _desktopStatusCard() {
    final engineReady = controller.state!['engine_ready'] == true;
    final captureReady = controller.state!['capture_ready'] == true;
    final isInitializing =
        busy &&
        controller.state!['operation']?.toString().startsWith('initialize') ==
            true;
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Wrap(
              alignment: WrapAlignment.spaceBetween,
              crossAxisAlignment: WrapCrossAlignment.center,
              spacing: 8,
              runSpacing: 6,
              children: [
                const Text(
                  'System Status',
                  style: TextStyle(fontSize: 15, fontWeight: FontWeight.w600),
                ),
                Container(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 10,
                    vertical: 4,
                  ),
                  decoration: BoxDecoration(
                    color: const Color(0xff5a6f4c).withValues(alpha: 0.25),
                    border: Border.all(
                      color: const Color(0xff9bb883).withValues(alpha: 0.5),
                    ),
                    borderRadius: BorderRadius.circular(6),
                  ),
                  child: Text(
                    workflowState,
                    style: const TextStyle(
                      fontSize: 11,
                      fontWeight: FontWeight.w700,
                      letterSpacing: 0.7,
                      fontFamily: 'monospace',
                      color: Color(0xffd2dcc6),
                    ),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 6),
            Text(
              detectedColorLabel,
              style: const TextStyle(fontSize: 12, color: Colors.white60),
            ),
            const Divider(height: 20),
            _statusRow(
              'Board recognition engine',
              captureReady
                  ? 'Ready'
                  : isInitializing
                  ? 'Initializing'
                  : 'Not ready',
              ok: captureReady,
              warn: isInitializing,
            ),
            _statusRow(
              'Stockfish engine',
              engineReady
                  ? 'Ready'
                  : isInitializing
                  ? 'Initializing'
                  : 'Not ready',
              ok: engineReady,
              warn: isInitializing,
            ),
            _statusRow(
              'Graphical guide overlay',
              autoMode
                  ? 'Active'
                  : captureReady
                  ? 'Ready (arrow only)'
                  : 'Waiting',
              ok: captureReady,
            ),
            const SizedBox(height: 10),
            Wrap(
              alignment: WrapAlignment.end,
              spacing: 4,
              children: [
                TextButton.icon(
                  onPressed: checkingUpdate ? null : _manualUpdateCheck,
                  icon: const Icon(Icons.system_update_alt, size: 18),
                  label: Text(checkingUpdate ? 'Checking…' : 'Check updates'),
                ),
                TextButton.icon(
                  onPressed: () => showDialog<void>(
                    context: context,
                    builder: (_) => DiagnosticsDialog(controller: controller),
                  ),
                  icon: const Icon(Icons.terminal, size: 18),
                  label: const Text('Diagnostics & logs'),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  Widget _phoneStatusCard() {
    final engineReady = controller.state!['engine_ready'] == true;
    final sharing = controller.platformState?['capture'] == true;
    final captureReady = sharing && controller.state!['capture_ready'] == true;
    final overlayGranted = controller.platformState?['overlay'] == true;
    final batteryUnrestricted =
        controller.platformState?['battery_unrestricted'] == true;
    final installUnknownApps =
        controller.platformState?['install_unknown_apps'] == true;
    final touch = controller.platformState?['touch'] == true;
    final isInitializing =
        busy &&
        controller.state!['operation']?.toString().startsWith('initialize') ==
            true;
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Wrap(
              alignment: WrapAlignment.spaceBetween,
              crossAxisAlignment: WrapCrossAlignment.center,
              spacing: 8,
              runSpacing: 6,
              children: [
                const Text(
                  'System Status',
                  style: TextStyle(fontSize: 15, fontWeight: FontWeight.w600),
                ),
                Container(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 10,
                    vertical: 4,
                  ),
                  decoration: BoxDecoration(
                    color: const Color(0xff5a6f4c).withValues(alpha: 0.25),
                    border: Border.all(
                      color: const Color(0xff9bb883).withValues(alpha: 0.5),
                    ),
                    borderRadius: BorderRadius.circular(6),
                  ),
                  child: Text(
                    workflowState,
                    style: const TextStyle(
                      fontSize: 11,
                      fontWeight: FontWeight.w700,
                      letterSpacing: 0.7,
                      fontFamily: 'monospace',
                      color: Color(0xffd2dcc6),
                    ),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 6),
            Text(
              detectedColorLabel,
              style: const TextStyle(fontSize: 12, color: Colors.white60),
            ),
            const Divider(height: 20),
            _statusRow(
              'Board recognition engine',
              captureReady
                  ? 'Ready'
                  : isInitializing
                  ? 'Initializing'
                  : 'Waiting for capture',
              ok: captureReady,
              warn: isInitializing || !sharing,
            ),
            _statusRow(
              'Stockfish engine',
              engineReady
                  ? 'Ready'
                  : isInitializing
                  ? 'Initializing'
                  : 'Not ready',
              ok: engineReady,
              warn: isInitializing,
            ),
            _statusRow(
              'Screen capture permission',
              captureReady
                  ? 'Active'
                  : sharing
                  ? 'Restart needed'
                  : 'Not granted',
              ok: captureReady,
              warn: sharing && !captureReady,
            ),
            _statusRow(
              'Floating overlay permission',
              overlayGranted ? 'Granted' : 'Recommended',
              ok: overlayGranted,
              warn: !overlayGranted,
            ),
            _statusRow(
              'Touch control service',
              touch ? 'Enabled' : 'Disabled',
              ok: touch,
            ),
            _statusRow(
              'Battery optimization',
              batteryUnrestricted ? 'Unrestricted' : 'Optimized',
              ok: batteryUnrestricted,
              warn: !batteryUnrestricted,
            ),
            _statusRow(
              'Install unknown apps',
              installUnknownApps ? 'Allowed' : 'Not allowed',
              ok: installUnknownApps,
              warn: !installUnknownApps,
            ),
            const SizedBox(height: 10),
            Wrap(
              alignment: WrapAlignment.end,
              spacing: 4,
              children: [
                TextButton.icon(
                  onPressed: checkingUpdate ? null : _manualUpdateCheck,
                  icon: const Icon(Icons.system_update_alt, size: 18),
                  label: Text(checkingUpdate ? 'Checking…' : 'Check updates'),
                ),
                TextButton.icon(
                  onPressed: () => showDialog<void>(
                    context: context,
                    builder: (_) => DiagnosticsDialog(controller: controller),
                  ),
                  icon: const Icon(Icons.terminal, size: 18),
                  label: const Text('Diagnostics & logs'),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  Widget _phoneSetup() {
    final touch = controller.platformState?['touch'] == true;
    final sharing = controller.platformState?['capture'] == true;
    final overlayGranted = controller.platformState?['overlay'] == true;
    final batteryUnrestricted =
        controller.platformState?['battery_unrestricted'] == true;
    final installUnknownApps =
        controller.platformState?['install_unknown_apps'] == true;
    final ready = sharing && controller.state!['capture_ready'] == true;
    final preparing =
        busy && controller.state!['operation'] == 'initialize_capture';
    final failure =
        controller.platformState?['error'] as String? ?? controller.error;
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              !touch
                  ? 'Enable touch control'
                  : ready
                  ? 'Ready for your board'
                  : preparing
                  ? 'Preparing screen capture'
                  : sharing
                  ? 'Restart screen sharing'
                  : 'Share your board',
              style: const TextStyle(fontSize: 15, fontWeight: FontWeight.w600),
            ),
            const SizedBox(height: 6),
            Text(
              !touch
                  ? 'Allow ChessAssist to tap chess pieces (Click mode) in permitted practice or bot games. Turn on ChessAssist touch control in Android Accessibility.'
                  : ready
                  ? 'Switch to your board and tap the floating Play / Pause button.'
                  : preparing
                  ? 'Checking the shared display and board detector…'
                  : sharing
                  ? failure ??
                        'Capture is not ready. Restart sharing to reconnect your display.'
                  : 'Share your entire display so ChessAssist can read the board. Allow notifications for visible START and STOP controls while sharing.',
              style: const TextStyle(fontSize: 13, color: Colors.white70),
            ),
            const SizedBox(height: 10),
            if (!touch) ...[
              OutlinedButton(
                onPressed: _enablePhoneTouch,
                child: const Text('Open accessibility settings'),
              ),
              ExpansionTile(
                tilePadding: EdgeInsets.zero,
                title: const Text(
                  "Can't enable touch control?",
                  style: TextStyle(fontSize: 13),
                ),
                children: [
                  const Text(
                    'If Android shows “Restricted setting”, open ChessAssist App info, tap the three-dot menu, '
                    'and choose Allow restricted settings if you trust this installation. '
                    'If the menu is missing, open Settings → Apps → App management (or See all apps) → ChessAssist yourself. '
                    'Some phones hide this menu when App info is opened from a shortcut. '
                    'Then return to Accessibility and enable ChessAssist touch control.\n\n'
                    'The option varies by phone and may be unavailable on managed devices. '
                    'ChessAssist cannot enable this permission for you.',
                    style: TextStyle(fontSize: 13, color: Colors.white70),
                  ),
                  TextButton.icon(
                    onPressed: () => controller.platformAction('appInfo'),
                    icon: const Icon(Icons.info_outline),
                    label: const Text('Open ChessAssist App info'),
                  ),
                ],
              ),
            ] else ...[
              const Text(
                'Touch control enabled',
                style: TextStyle(fontSize: 12, color: Color(0xff9bb883)),
              ),
              const SizedBox(height: 6),
              OutlinedButton(
                onPressed: preparing
                    ? null
                    : () async {
                        if (sharing) {
                          await controller.platformAction('stopCapture');
                        }
                        if (!sharing || !ready) {
                          await controller.platformAction('startCapture');
                        }
                      },
                child: Text(
                  sharing
                      ? ready
                            ? 'Stop screen sharing'
                            : 'Restart screen sharing'
                      : 'Share entire display',
                ),
              ),
            ],
            if (!overlayGranted) ...[
              const SizedBox(height: 8),
              OutlinedButton.icon(
                onPressed: () => controller.platformAction('enableOverlay'),
                icon: const Icon(Icons.layers_outlined, size: 18),
                label: const Text('Allow floating overlay permission'),
              ),
            ],
            if (!batteryUnrestricted) ...[
              const SizedBox(height: 8),
              OutlinedButton.icon(
                onPressed: () =>
                    controller.platformAction('disableBatteryOptimization'),
                icon: const Icon(Icons.battery_saver_outlined, size: 18),
                label: const Text('Disable battery optimization'),
              ),
            ],
            if (!installUnknownApps) ...[
              const SizedBox(height: 8),
              OutlinedButton.icon(
                onPressed: () =>
                    controller.platformAction('requestInstallPermission'),
                icon: const Icon(Icons.install_mobile_outlined, size: 18),
                label: const Text('Allow install unknown apps'),
              ),
            ],
          ],
        ),
      ),
    );
  }

  Widget _checkbox(String label, bool value, ValueChanged<bool>? changed) =>
      CheckboxListTile(
        title: Text(label, style: const TextStyle(fontSize: 14)),
        value: value,
        onChanged: changed == null ? null : (value) => changed(value!),
        controlAffinity: ListTileControlAffinity.leading,
        contentPadding: EdgeInsets.zero,
        dense: true,
        visualDensity: controller.isAndroid
            ? VisualDensity.standard
            : const VisualDensity(horizontal: -4, vertical: -4),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(5)),
      );

  Widget _engineControl() => Container(
    padding: const EdgeInsets.all(12),
    decoration: BoxDecoration(
      color: const Color(0xff2c3529),
      border: Border.all(color: const Color(0xff3c4738)),
      borderRadius: BorderRadius.circular(10),
    ),
    child: Row(
      children: [
        const Icon(Icons.memory, size: 20, color: Color(0xffb8c5a8)),
        const SizedBox(width: 10),
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                'Stockfish 19 · Depth: Adaptive (d$depth)',
                style: const TextStyle(
                  fontSize: 13,
                  fontWeight: FontWeight.w600,
                  color: Color(0xffe7e9df),
                ),
              ),
              const SizedBox(height: 2),
              const Text(
                'Full Grandmaster strength · auto-tuned for this device.',
                style: TextStyle(fontSize: 11, color: Color(0xffaeb3a4)),
              ),
            ],
          ),
        ),
      ],
    ),
  );

  Widget _moveStatus() {
    final result = controller.state!['game_result'] as String?;
    final error = controller.error;
    final invalidPosition =
        error != null &&
        (error.contains('Unsupported position') ||
            error.contains('King can be captured') ||
            error.contains('Invalid FEN') ||
            error.contains('Expected one king'));
    final accent = error != null
        ? Theme.of(context).colorScheme.error
        : result != null
        ? const Color(0xff9bb883)
        : Colors.white70;
    final title = error != null
        ? invalidPosition
              ? 'Check the board position'
              : 'Move could not be completed'
        : switch (result) {
            'checkmate' => 'Checkmate!',
            'stalemate' => 'Draw by stalemate',
            'game_over' => 'Game over',
            _ => controller.state!['status'] as String,
          };
    final move = (controller.state!['analysis'] as Map?)?['best_move'];
    return Container(
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: accent.withValues(alpha: 0.07),
        border: Border.all(color: accent.withValues(alpha: 0.25)),
        borderRadius: BorderRadius.circular(6),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Icon(
                error != null
                    ? Icons.info_outline
                    : result == 'checkmate'
                    ? Icons.emoji_events_outlined
                    : result != null
                    ? Icons.flag_outlined
                    : Icons.play_circle_outline,
                color: accent,
                size: 20,
              ),
              const SizedBox(width: 8),
              Expanded(
                child: Text(
                  title,
                  style: TextStyle(
                    fontSize: result != null ? 16 : 13,
                    color: accent,
                    fontWeight: result != null || error != null
                        ? FontWeight.w600
                        : FontWeight.normal,
                  ),
                ),
              ),
            ],
          ),
          if (error != null || result != null) ...[
            const SizedBox(height: 8),
            Text(
              error != null
                  ? invalidPosition
                        ? 'Make sure the board is fully visible and your selected color is correct, then try Play again.'
                        : 'Check the board before trying Play again. Your settings are unchanged.'
                  : move != null
                  ? 'Move played: $move'
                  : 'This game has finished.',
              style: const TextStyle(fontSize: 12, color: Colors.white70),
            ),
            const SizedBox(height: 8),
            Align(
              alignment: Alignment.centerRight,
              child: error != null
                  ? TextButton(
                      onPressed: () => showDialog<void>(
                        context: context,
                        builder: (_) => AlertDialog(
                          title: const Text('Move details'),
                          scrollable: true,
                          content: SelectableText(error),
                          actions: [
                            TextButton(
                              onPressed: () => Navigator.of(context).pop(),
                              child: const Text('Close'),
                            ),
                          ],
                        ),
                      ),
                      child: const Text('Details'),
                    )
                  : OutlinedButton(
                      onPressed: newGame,
                      child: const Text('New game'),
                    ),
            ),
          ],
        ],
      ),
    );
  }

  Widget _controls() => Card(
    child: Padding(
      padding: const EdgeInsets.all(16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (color == null) ...[
            const Text(
              'Select Your Color:',
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 15),
            ),
            const SizedBox(height: 10),
            Row(
              children: [
                Expanded(
                  child: Tooltip(
                    message:
                        'Find your color from the board when you press Play (F)',
                    child: FilledButton(
                      onPressed: () => selectColor('Auto'),
                      child: const FittedBox(child: Text('Auto')),
                    ),
                  ),
                ),
                const SizedBox(width: 8),
                Expanded(
                  child: Tooltip(
                    message: 'Play as White (W)',
                    child: FilledButton(
                      onPressed: () => selectColor('White'),
                      child: const FittedBox(child: Text('White')),
                    ),
                  ),
                ),
                const SizedBox(width: 8),
                Expanded(
                  child: Tooltip(
                    message: 'Play as Black (B)',
                    child: FilledButton(
                      onPressed: () => selectColor('Black'),
                      child: const FittedBox(child: Text('Black')),
                    ),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 18),
            _engineControl(),
          ] else if (controller.isWindows) ...[
            FilledButton.icon(
              key: playKey,
              style: FilledButton.styleFrom(
                minimumSize: const Size(double.infinity, 48),
                backgroundColor: busy || autoMode
                    ? const Color(0xffa4423c)
                    : const Color(0xff556b47),
                foregroundColor: Colors.white,
              ),
              onPressed: busy || autoMode
                  ? () => controller.command('stop')
                  : (controller.state!['engine_ready'] == true &&
                            controller.state!['automation_ready'] == true
                        ? () => controller.command('set_auto', {
                            'enabled': true,
                          })
                        : null),
              icon: Icon(
                busy || autoMode ? Icons.pause_rounded : Icons.play_arrow_rounded,
              ),
              label: Text(busy || autoMode ? 'STOP' : 'START'),
            ),
            const SizedBox(height: 12),
            _moveStatus(),
            const Divider(height: 26),
            _engineControl(),
          ] else ...[
            Row(
              children: [
                Expanded(
                  child: FilledButton(
                    key: playKey,
                    style: FilledButton.styleFrom(
                      minimumSize: Size(0, controller.isAndroid ? 48 : 45),
                    ),
                    onPressed:
                        controller.isAndroid
                            ? (controller.state!['engine_ready'] == true &&
                                      controller.state!['automation_ready'] ==
                                          true &&
                                      !busy
                                  ? () =>
                                        controller.platformAction('showControls')
                                  : null)
                            : (!canPlay ? null : play),
                    child: Text(
                      controller.isAndroid
                          ? 'Show floating controls'
                          : Platform.isWindows
                          ? 'Show Best Move'
                          : 'Play Next Move',
                    ),
                  ),
                ),
                const SizedBox(width: 8),
                OutlinedButton(
                  style: OutlinedButton.styleFrom(
                    minimumSize: Size(68, controller.isAndroid ? 48 : 45),
                  ),
                  onPressed: busy || autoMode
                      ? () => controller.command('stop')
                      : null,
                  child: const Text('Stop'),
                ),
              ],
            ),
            const SizedBox(height: 16),
            if (!controller.isAndroid) ...[
              const Text(
                'Castling Rights:',
                style: TextStyle(fontSize: 14, fontWeight: FontWeight.w500),
              ),
              const SizedBox(height: 4),
              Row(
                children: [
                  Expanded(
                    child: _checkbox(
                      'Kingside',
                      kingside,
                      (value) => controller.configure({'kingside': value}),
                    ),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: _checkbox(
                      'Queenside',
                      queenside,
                      (value) => controller.configure({'queenside': value}),
                    ),
                  ),
                ],
              ),
              const Divider(height: 18),
              Tooltip(
                message: Platform.isWindows
                    ? 'Continuously scans the board and draws the recommended move arrow over it. Never moves your mouse or clicks.'
                    : 'Start on your turn. Auto plays the first move, then waits for the opponent.',
                child: _checkbox(
                  Platform.isWindows ? 'Auto Guide' : 'Auto Next Moves',
                  autoMode,
                  autoMode || canStartAuto ? (value) => setAuto(value) : null,
                ),
              ),
            ],
            const SizedBox(height: 8),
            _moveStatus(),
            const Divider(height: 26),
            _engineControl(),
          ],
        ],
      ),
    ),
  );

  @override
  Widget build(BuildContext context) => controller.state == null
      ? Scaffold(
          body: Center(
            child: Text(controller.error ?? 'Starting ChessAssist...'),
          ),
        )
      : CallbackShortcuts(
          bindings: controller.isAndroid
              ? {}
              : {
                  const SingleActivator(LogicalKeyboardKey.escape): changeColor,
                  // Color keys only on the color screen: a stray key mid-game would
                  // switch sides and drop the tracked game. Esc goes back first.
                  const SingleActivator(LogicalKeyboardKey.keyF): () {
                    if (color == null) selectColor('Auto');
                  },
                  const SingleActivator(LogicalKeyboardKey.keyW): () {
                    if (color == null) selectColor('White');
                  },
                  const SingleActivator(LogicalKeyboardKey.keyB): () {
                    if (color == null) selectColor('Black');
                  },
                  const SingleActivator(LogicalKeyboardKey.arrowRight): () =>
                      controller.configure({'depth': (depth + 1).clamp(10, 30)}),
                  const SingleActivator(LogicalKeyboardKey.arrowLeft): () =>
                      controller.configure({'depth': (depth - 1).clamp(10, 30)}),
                  const SingleActivator(LogicalKeyboardKey.keyP): () {
                    play();
                  },
                  const SingleActivator(LogicalKeyboardKey.keyA): toggleAuto,
                  const SingleActivator(LogicalKeyboardKey.keyC): () {
                    if (color == null) controller.configure({'mode': 'click'});
                  },
                  const SingleActivator(LogicalKeyboardKey.keyK): () {
                    if (color != null) {
                      controller.configure({'kingside': !kingside});
                    }
                  },
                  const SingleActivator(LogicalKeyboardKey.keyQ): () {
                    if (color != null) {
                      controller.configure({'queenside': !queenside});
                    }
                  },
                },
          child: Focus(
            autofocus: true,
            child: Scaffold(
              backgroundColor: _compactSetup ? const Color(0xff232b21) : null,
              appBar: controller.isAndroid
                  ? AppBar(
                      automaticallyImplyLeading: false,
                      title: _header(),
                      titleSpacing: 15,
                      toolbarHeight: 60,
                      backgroundColor: Theme.of(
                        context,
                      ).scaffoldBackgroundColor,
                      scrolledUnderElevation: 0,
                    )
                  : null,
              body: SafeArea(
                child: ListView(
                  padding: _compactSetup
                      ? EdgeInsets.zero
                      : const EdgeInsets.symmetric(
                          horizontal: 15,
                          vertical: 12,
                        ),
                  children: [
                    if (!_compactSetup && !controller.isAndroid) ...[
                      _header(),
                      const SizedBox(height: 12),
                    ],
                    if (update case final info?
                        when !updateDismissed && !_compactSetup) ...[
                      _updateNotice(info),
                      const SizedBox(height: 12),
                    ],
                    if (_showSetup) ...[_setup(), const SizedBox(height: 12)],
                    if (!_showSetup ||
                        controller.state!['engine_ready'] == true && !busy) ...[
                      if (controller.isAndroid) ...[
                        _phoneStatusCard(),
                        const SizedBox(height: 12),
                        _phoneSetup(),
                        const SizedBox(height: 12),
                      ] else if (controller.isWindows) ...[
                        _desktopStatusCard(),
                        const SizedBox(height: 12),
                      ],
                      _controls(),
                    ],
                  ],
                ),
              ),
            ),
          ),
        );
}
