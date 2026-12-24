import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:chesspilot/android_platform.dart';
import 'package:chesspilot/main.dart';
import 'package:chesspilot/pilot_controller.dart';

class FakeAndroidController extends PilotController {
  final List<String> actions = [];
  final List<String> commands = [];

  FakeAndroidController() : super(android: AndroidPlatform()) {
    state = {
      'depth': 10,
      'delay': 0.4,
      'mode': 'click',
      'kingside': true,
      'queenside': true,
      'color': null,
      'auto_color': true,
      'workflow_state': 'IDLE',
      'busy': false,
      'operation': null,
      'status': 'Ready — tap START',
      'game_result': null,
      'engine_ready': true,
      'capture_ready': false,
      'automation_ready': false,
      'confirmed_fen': null,
      'auto_mode': false,
      'auto_available': false,
      'generation': 0,
      'error': null,
      'download': null,
      'engine': 'stockfish',
      'rating': 1500,
      'human': {'ready': false, 'missing': true, 'size': 44000000},
      'analysis': null,
    };
    platformState = {
      'touch': false,
      'capture': false,
      'overlay': false,
      'battery_unrestricted': false,
      'install_unknown_apps': false,
      'notifications': true,
      'workflow_state': 'IDLE',
      'error': null,
    };
  }

  @override
  void initialize({bool initializeEngine = true, client}) {
    // Fake controller starts pre-connected with no native library needed.
  }

  @override
  Future<void> platformAction(String name) async {
    actions.add(name);
    if (name == 'enableOverlay') {
      platformState = {...platformState!, 'overlay': true};
      notifyListeners();
    } else if (name == 'disableBatteryOptimization') {
      platformState = {...platformState!, 'battery_unrestricted': true};
      notifyListeners();
    } else if (name == 'requestInstallPermission') {
      platformState = {...platformState!, 'install_unknown_apps': true};
      notifyListeners();
    }
  }

  @override
  void command(String name, [Map<String, dynamic> values = const {}]) {
    commands.add(name);
    if (name == 'stop') {
      state = {
        ...state!,
        'busy': false,
        'auto_mode': false,
        'workflow_state': 'IDLE',
        'status': 'Stopped',
      };
      notifyListeners();
    } else if (name == 'configure') {
      if (values.containsKey('depth')) state!['depth'] = values['depth'];
      if (values.containsKey('mode')) state!['mode'] = values['mode'];
      if (values.containsKey('delay')) state!['delay'] = values['delay'];
      notifyListeners();
    }
  }

  @override
  Future<void> close() async {}
}

void main() {
  testWidgets(
    'Android UI permanently uses AUTO color and hides manual color picker',
    (tester) async {
      tester.view.physicalSize = const Size(390, 844);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);

      final controller = FakeAndroidController();
      addTearDown(controller.dispose);

      await tester.pumpWidget(ChessPilotApp(controller: controller));

      expect(find.text('Select Your Color:'), findsNothing);
      expect(find.byTooltip('Back to the color screen (Esc)'), findsNothing);
      expect(find.text('AUTO · Detects automatically'), findsOneWidget);

      // All required status indicators are visible on the main screen.
      expect(find.text('Board recognition engine'), findsOneWidget);
      expect(find.text('Stockfish engine'), findsOneWidget);
      expect(find.text('Screen capture permission'), findsOneWidget);
      expect(find.text('Floating overlay permission'), findsOneWidget);
      expect(find.text('Touch control service'), findsOneWidget);
      expect(find.text('Battery optimization'), findsOneWidget);
      expect(find.text('Install unknown apps'), findsOneWidget);
      expect(find.text('Diagnostics & logs'), findsOneWidget);
      expect(find.text('IDLE'), findsOneWidget);

      // Stockfish-only, Click-only, Adaptive depth & delay: no manual settings remain.
      expect(find.text('Maia'), findsNothing);
      expect(find.text('Drag'), findsNothing);
      expect(find.byType(Slider), findsNothing);
      expect(find.text('Screenshot delay'), findsNothing);
      expect(find.textContaining('Delay:'), findsNothing);
      expect(find.byTooltip('Decrease screenshot delay'), findsNothing);
      expect(find.byTooltip('Increase screenshot delay'), findsNothing);
      await tester.scrollUntilVisible(
        find.textContaining('Adaptive'),
        200,
        scrollable: find.byType(Scrollable).first,
      );
      expect(find.textContaining('Adaptive'), findsOneWidget);
      expect(
        find.textContaining('auto-tuned for this device'),
        findsOneWidget,
      );

      // Granting overlay permission invokes the native action.
      await tester.ensureVisible(
        find.text('Allow floating overlay permission'),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Allow floating overlay permission'));
      await tester.pump();
      expect(controller.actions, contains('enableOverlay'));
      expect(find.text('Allow floating overlay permission'), findsNothing);
      await tester.drag(find.byType(ListView), const Offset(0, 600));
      await tester.pumpAndSettle();
      expect(find.text('Granted'), findsOneWidget);

      // Disabling battery optimization invokes the native action.
      await tester.ensureVisible(find.text('Disable battery optimization'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Disable battery optimization'));
      await tester.pump();
      expect(controller.actions, contains('disableBatteryOptimization'));
      expect(find.text('Disable battery optimization'), findsNothing);
      await tester.drag(find.byType(ListView), const Offset(0, 600));
      await tester.pumpAndSettle();
      expect(find.text('Unrestricted'), findsOneWidget);

      // Allowing install unknown apps invokes the native action.
      await tester.ensureVisible(find.text('Allow install unknown apps'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Allow install unknown apps'));
      await tester.pump();
      expect(controller.actions, contains('requestInstallPermission'));
      expect(find.text('Allow install unknown apps'), findsNothing);
      await tester.drag(find.byType(ListView), const Offset(0, 600));
      await tester.pumpAndSettle();
      expect(find.text('Allowed'), findsOneWidget);

      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('Android UI displays all workflow states cleanly', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(390, 844);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);

    final controller = FakeAndroidController();
    controller.platformState = {
      ...controller.platformState!,
      'touch': true,
      'capture': true,
      'overlay': true,
    };
    controller.state = {
      ...controller.state!,
      'capture_ready': true,
      'automation_ready': true,
      'auto_available': true,
      'color': 'b',
    };
    addTearDown(controller.dispose);

    await tester.pumpWidget(ChessPilotApp(controller: controller));
    expect(find.text('AUTO · Black at bottom'), findsOneWidget);

    for (final phase in [
      'INITIALIZING',
      'DETECTING_BOARD',
      'DETECTING_COLOR',
      'READY',
      'ANALYZING',
      'VALIDATING_MOVE',
      'EXECUTING_MOVE',
      'WAITING_FOR_OPPONENT',
      'IDLE',
    ]) {
      controller.state = {...controller.state!, 'workflow_state': phase};
      controller.notifyListeners();
      await tester.pump();
      expect(find.text(phase), findsOneWidget);
    }

    // STOP transitions active state safely to IDLE.
    controller.state = {
      ...controller.state!,
      'busy': true,
      'auto_mode': true,
      'workflow_state': 'ANALYZING',
    };
    controller.notifyListeners();
    await tester.pump();
    await tester.scrollUntilVisible(
      find.text('Stop'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Stop'));
    await tester.pump();
    expect(controller.commands, contains('stop'));
    expect(find.text('IDLE'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('Android UI fits small phone at large text scale without overflow', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(320, 640);
    tester.view.devicePixelRatio = 1;
    tester.platformDispatcher.textScaleFactorTestValue = 2.0;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);

    final controller = FakeAndroidController();
    addTearDown(controller.dispose);

    await tester.pumpWidget(ChessPilotApp(controller: controller));
    expect(find.text('ChessAssist'), findsOneWidget);
    expect(find.text('System Status'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });
}
