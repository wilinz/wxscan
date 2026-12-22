// What the Windows and Linux camera says when it cannot be used. The situation is arranged
// outside the test and named in WXSCAN_EXPECT:
//   INIT_ERROR  no camera at all
//   BUSY        another program is streaming from it
//   CAMERA_LOST it is disconnected while open (the test creates the file WXSCAN_READY once the
//               camera runs, and waits for the disconnection)
import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:wxscan_live/wxscan_live.dart';

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();
  final expected = Platform.environment['WXSCAN_EXPECT'];

  testWidgets('the camera reports $expected', (t) async {
    await t.runAsync(() async {
      final controller = WxScanController();
      if (expected != 'CAMERA_LOST') {
        await expectLater(
          controller.initialize(),
          throwsA(
            isA<PlatformException>().having((e) => e.code, 'code', expected),
          ),
        );
        controller.dispose();
        return;
      }
      await controller.initialize();
      final lost = Completer<Object>();
      final listening = controller.scans.listen(
        (_) {},
        onError: (Object e) {
          if (!lost.isCompleted) lost.complete(e);
        },
      );
      File(Platform.environment['WXSCAN_READY']!).writeAsStringSync('ready');
      final error = await lost.future.timeout(const Duration(seconds: 60));
      expect((error as PlatformException).code, 'CAMERA_LOST');
      await listening.cancel();
      controller.dispose();
    });
  }, skip: expected == null);
}
