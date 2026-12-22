// The Windows and Linux camera path, end to end: open, read a code, take a frame, close, again.
//
// Needs a camera that shows a code and the text it holds:
//   WXSCAN_TEST_TEXT='...' [WXSCAN_CAMERA=files:/dir/with/jpegs | /dev/videoN] \
//     flutter test integration_test/desktop_camera_test.dart -d linux
// Without the text the tests are skipped.
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:wxscan_live/wxscan_live.dart';

Future<Uint8List?> _asset(String path) async {
  try {
    final data = await rootBundle.load(path);
    return data.buffer.asUint8List(data.offsetInBytes, data.lengthInBytes);
  } on Object {
    return null;
  }
}

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();
  final text = Platform.environment['WXSCAN_TEST_TEXT'];
  final skip = text == null || !(Platform.isLinux || Platform.isWindows);

  Future<WxScanController> open() async {
    final controller = WxScanController();
    await controller.initialize(
      detectModel: await _asset('assets/models/detect.tflite'),
      srModel: await _asset('assets/models/sr.tflite'),
    );
    return controller;
  }

  testWidgets('a code in front of the camera is read', (t) async {
    await t.runAsync(() async {
      final controller = await open();
      expect(controller.value.isInitialized, isTrue);
      expect(controller.value.textureId, isNonNegative);
      final outcome = await controller.scans
          .firstWhere((o) => o.results.isNotEmpty)
          .timeout(const Duration(seconds: 30));
      expect(outcome.results.map((r) => r.text), contains(text));
      expect(outcome.width, greaterThan(0));
      expect(controller.value.previewSize, isNotNull);
      final frame = await controller.grabFrame();
      expect(frame!.sublist(0, 2), [0xff, 0xd8]);
      expect(await controller.hasTorch(), isFalse);
      // Paused decoding delivers nothing more.
      await controller.setScanning(false);
      var after = 0;
      final listening = controller.scans.listen((_) => after++);
      await Future<void>.delayed(const Duration(seconds: 1));
      expect(after, lessThanOrEqualTo(1));
      await listening.cancel();
      controller.dispose();
    });
  }, skip: skip);

  // With the default page transition, which takes a picture of the page: engines before Flutter
  // 3.47.2 crash on the camera texture unless the preview keeps them from it.
  testWidgets('pages with the preview come and go twenty times', (t) async {
    final navigator = GlobalKey<NavigatorState>();
    await t.pumpWidget(
      MaterialApp(navigatorKey: navigator, home: const Scaffold()),
    );
    Future<void> frames(int milliseconds) async {
      for (var i = 0; i < milliseconds ~/ 50; i++) {
        await t.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 20)),
        );
        await t.pump(const Duration(milliseconds: 50));
      }
    }

    for (var i = 0; i < 20; i++) {
      final controller = (await t.runAsync(open))!;
      navigator.currentState!.push<void>(
        MaterialPageRoute<void>(
          builder: (_) => Scaffold(body: WxScanPreview(controller: controller)),
        ),
      );
      await frames(500);
      expect(find.byType(WxScanPreview), findsOneWidget, reason: 'round $i');
      navigator.currentState!.pop();
      await frames(500);
      await t.runAsync(() async => controller.dispose());
    }
  }, skip: skip);

  testWidgets('the camera opens and closes fifty times', (t) async {
    await t.runAsync(() async {
      for (var i = 0; i < 50; i++) {
        final controller = await open();
        expect(controller.value.isInitialized, isTrue, reason: 'round $i');
        controller.dispose();
      }
      // The last close has run once the next camera delivers.
      final controller = await open();
      await controller.scans
          .firstWhere((o) => o.results.isNotEmpty)
          .timeout(const Duration(seconds: 30));
      controller.dispose();
    });
  }, skip: skip);
}
