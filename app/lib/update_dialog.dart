import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'pilot_controller.dart';
import 'update_check.dart';

/// The "update available" pop-up: shows what changed, downloads the right file for this
/// device, checks it, and installs it after the user agrees.
class UpdateDialog extends StatefulWidget {
  const UpdateDialog({
    super.key,
    required this.controller,
    required this.update,
    this.previousFailure,
  });
  final PilotController controller;
  final UpdateInfo update;

  /// Why the last attempt didn't install, if it failed.
  final String? previousFailure;

  @override
  State<UpdateDialog> createState() => _UpdateDialogState();
}

enum _Stage { ready, downloading, permissionRequired, installing, failed }

class _UpdateDialogState extends State<UpdateDialog>
    with WidgetsBindingObserver {
  _Stage stage = _Stage.ready;
  double progress = 0;
  String? problem;
  bool cancelled = false;
  File? downloaded;
  UpdateAsset? asset;

  UpdateInfo get update => widget.update;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed &&
        stage == _Stage.permissionRequired &&
        widget.controller.isAndroid &&
        downloaded != null &&
        asset != null) {
      _checkPermissionAndInstall();
    }
  }

  Future<void> _checkPermissionAndInstall() async {
    final allowed = await widget.controller.canInstallUpdates();
    if (!mounted) return;
    if (allowed) {
      await _installDownloaded();
    }
  }

  Future<void> _installDownloaded() async {
    final file = downloaded;
    final currentAsset = asset;
    if (file == null || currentAsset == null) {
      await start();
      return;
    }
    setState(() {
      stage = _Stage.installing;
      problem = null;
    });
    try {
      if (widget.controller.isAndroid) {
        final allowed = await widget.controller.canInstallUpdates();
        if (!mounted) return;
        if (!allowed) {
          setState(() => stage = _Stage.permissionRequired);
          return;
        }
        await widget.controller.installUpdate(file, currentAsset.sha256);
        if (mounted) Navigator.of(context).pop();
        return;
      }
      await widget.controller.installUpdate(file, currentAsset.sha256);
      // The installer waits for ChessAssist to close, then reopens the new version.
      // Never wait forever: the installer is already waiting for ChessAssist to exit.
      await widget.controller
          .close()
          .timeout(const Duration(seconds: 5))
          .catchError((Object _) {});
      exit(0);
    } on PlatformException catch (error) {
      if (error.code == 'install_permission_required') {
        if (mounted) setState(() => stage = _Stage.permissionRequired);
        return;
      }
      if (error.code == 'signature_mismatch') {
        if (mounted) {
          setState(() {
            stage = _Stage.failed;
            problem =
                'Signed with a different key than the installed app, so Android cannot update in place. Tap "Download it myself", uninstall ChessAssist once, then install the new APK.';
          });
        }
        return;
      }
      if (mounted) {
        setState(() {
          stage = _Stage.failed;
          problem = error.message ?? error.code;
        });
      }
    } catch (error) {
      downloaded = null;
      if (mounted) {
        setState(() {
          stage = _Stage.failed;
          problem = '$error'
              .replaceFirst('Bad state: ', '')
              .replaceFirst('HttpException: ', '');
        });
      }
    }
  }

  Future<void> start() async {
    if (downloaded != null &&
        asset != null &&
        await downloaded!.exists()) {
      await _installDownloaded();
      return;
    }
    setState(() {
      stage = _Stage.downloading;
      progress = 0;
      problem = null;
      cancelled = false;
    });
    try {
      final target = await widget.controller.updateTarget();
      asset = assetFor(update, target.kind, abi: target.abi);
      if (asset == null) {
        // This kind of install cannot update itself (for example the one-file Linux app).
        await widget.controller.openReleasePage(update.url);
        if (mounted) Navigator.of(context).pop();
        return;
      }
      final file = await downloadUpdate(
        asset!,
        target.folder,
        cancelled: () => cancelled,
        onProgress: (value) {
          if (mounted) setState(() => progress = value);
        },
      );
      downloaded = file;
      if (!mounted) return;
      // Cancel pressed while the last bytes were being saved.
      if (cancelled) {
        setState(() => stage = _Stage.ready);
        return;
      }
      await _installDownloaded();
    } on UpdateCancelled {
      if (mounted) setState(() => stage = _Stage.ready);
    } catch (error) {
      downloaded = null;
      if (mounted) {
        setState(() {
          stage = _Stage.failed;
          problem = '$error'
              .replaceFirst('Bad state: ', '')
              .replaceFirst('HttpException: ', '');
        });
      }
    }
  }

  /// One line on what Update now does on this device.
  String get readyText => widget.controller.isAndroid
      ? 'Downloads inside ChessAssist and opens the Android installer. Your settings stay.'
      : Platform.isMacOS
      // An ad-hoc signed app is a new app to macOS after each update.
      ? 'ChessAssist will restart by itself in about a minute. macOS may ask you to allow it again. Your settings stay.'
      : 'ChessAssist will restart by itself in about a minute. Your settings stay.';

  /// At most three one-line highlights; the full notes are one tap away.
  List<String> get highlights {
    final bullets = [
      for (final note in update.notes)
        if (note.style == NoteStyle.bullet) note.text,
    ];
    if (bullets.isNotEmpty) return bullets.take(3).toList();
    return [
      for (final note in update.notes)
        if (note.style == NoteStyle.text) note.text,
    ].take(1).toList();
  }

  @override
  Widget build(BuildContext context) {
    final busy = stage == _Stage.downloading || stage == _Stage.installing;
    final theme = Theme.of(context);
    const green = Color(0xff9bb883);
    const muted = TextStyle(fontSize: 12, color: Colors.white60);
    final error = TextStyle(fontSize: 12, color: theme.colorScheme.error);
    final buttons = switch (stage) {
      _Stage.downloading => [
        TextButton(
          onPressed: () => cancelled = true,
          child: const Text('Cancel'),
        ),
      ],
      _Stage.permissionRequired => [
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('Later'),
        ),
        OutlinedButton(
          onPressed: _installDownloaded,
          child: const Text('Install update'),
        ),
        FilledButton(
          onPressed: () => widget.controller
              .requestInstallPermission()
              .catchError((Object _) {}),
          child: const Text('Allow permission'),
        ),
      ],
      _Stage.installing => <Widget>[],
      _Stage.failed => [
        TextButton(
          onPressed: () {
            widget.controller
                .openReleasePage(update.url)
                .catchError((Object _) {});
            Navigator.of(context).pop();
          },
          child: const Text('Download it myself'),
        ),
        FilledButton(onPressed: start, child: const Text('Try again')),
      ],
      _ => [
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('Later'),
        ),
        FilledButton(onPressed: start, child: const Text('Update now')),
      ],
    };
    return PopScope(
      canPop: !busy,
      child: Dialog(
        insetPadding: const EdgeInsets.symmetric(horizontal: 20, vertical: 24),
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 380),
          child: Padding(
            padding: const EdgeInsets.fromLTRB(22, 22, 22, 14),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Row(
                  children: [
                    const Icon(Icons.system_update_alt, color: green, size: 22),
                    const SizedBox(width: 10),
                    Expanded(
                      child: Text(
                        'Update available',
                        style: theme.textTheme.titleLarge?.copyWith(
                          fontSize: 19,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 4),
                Text(
                  'Version ${update.version} · ${update.kind}',
                  style: const TextStyle(fontSize: 12.5, color: green),
                ),
                const SizedBox(height: 14),
                // Scrolls only when the screen is tiny or the text is very large.
                Flexible(
                  child: SingleChildScrollView(
                    key: const Key('update-notes'),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        if (stage == _Stage.ready &&
                            widget.previousFailure != null)
                          Padding(
                            padding: const EdgeInsets.only(bottom: 12),
                            child: Text(
                              'The last update couldn\'t finish, so you still have the old version. Try again, or download it yourself from the What\'s new page.',
                              style: error,
                            ),
                          ),
                        if (stage == _Stage.failed)
                          Padding(
                            padding: const EdgeInsets.only(bottom: 12),
                            child: Text(
                              problem == null || problem!.isEmpty
                                  ? 'The update couldn\'t be installed. Nothing was changed. Check your internet connection and try again, or download it yourself.'
                                  : 'The update couldn\'t be installed: $problem',
                              style: error,
                            ),
                          ),
                        if (stage == _Stage.permissionRequired)
                          const Padding(
                            padding: EdgeInsets.only(bottom: 12),
                            child: Text(
                              'Update downloaded. Allow "Install unknown apps" for ChessAssist to install it directly inside the app.',
                              style: TextStyle(
                                fontSize: 12.5,
                                color: Color(0xffd8b86a),
                              ),
                            ),
                          ),
                        for (final line in highlights)
                          Padding(
                            padding: const EdgeInsets.only(bottom: 6),
                            child: Row(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                const Padding(
                                  padding: EdgeInsets.only(top: 6, right: 10),
                                  child: Icon(
                                    Icons.circle,
                                    size: 5,
                                    color: green,
                                  ),
                                ),
                                Expanded(
                                  child: Text(
                                    line,
                                    style: const TextStyle(
                                      fontSize: 13.5,
                                      height: 1.35,
                                    ),
                                  ),
                                ),
                              ],
                            ),
                          ),
                        TextButton(
                          style: TextButton.styleFrom(
                            padding: EdgeInsets.zero,
                            minimumSize: const Size(0, 32),
                            tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                          ),
                          onPressed: () => widget.controller
                              .openReleasePage(update.url)
                              .catchError((Object _) {}),
                          child: const Text("What's new"),
                        ),
                        if (stage == _Stage.ready) ...[
                          const SizedBox(height: 8),
                          Text(readyText, style: muted),
                        ],
                      ],
                    ),
                  ),
                ),
                switch (stage) {
                  _Stage.downloading => Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      const SizedBox(height: 12),
                      LinearProgressIndicator(value: progress),
                      const SizedBox(height: 6),
                      Text(
                        'Downloading… ${(progress * 100).round()}%'
                        '${asset == null ? '' : ' of ${(asset!.size / 1048576).toStringAsFixed(0)} MB'}',
                        style: muted,
                      ),
                    ],
                  ),
                  _Stage.installing => Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      const SizedBox(height: 12),
                      const LinearProgressIndicator(),
                      const SizedBox(height: 6),
                      Text(
                        widget.controller.isAndroid
                            ? 'Opening Android installer…'
                            : 'Installing… ChessAssist will restart in a moment.',
                        style: muted,
                      ),
                    ],
                  ),
                  _ => const SizedBox.shrink(),
                },
                if (buttons.isNotEmpty) ...[
                  const SizedBox(height: 10),
                  Wrap(
                    alignment: WrapAlignment.end,
                    spacing: 8,
                    runSpacing: 8,
                    children: buttons,
                  ),
                ],
              ],
            ),
          ),
        ),
      ),
    );
  }
}
