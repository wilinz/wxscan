import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:wxscan_live/src/desktop/live_texture.dart';

void main() {
  testWidgets('the desktop preview keeps its page from being snapshotted', (
    tester,
  ) async {
    final boundary = GlobalKey();
    await tester.pumpWidget(
      RepaintBoundary(key: boundary, child: const LiveTexture(textureId: 7)),
    );
    final render =
        boundary.currentContext!.findRenderObject()! as RenderRepaintBoundary;
    final layer = render.debugLayer!;
    expect(layer.supportsRasterization(), isFalse);
    // The texture's own repaint boundary sits between the two.
    final own = layer.firstChild! as ContainerLayer;
    expect((own.firstChild! as TextureLayer).textureId, 7);
  });
}
