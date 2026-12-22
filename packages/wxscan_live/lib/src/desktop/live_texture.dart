import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';

/// [Texture] for the desktops, one that a snapshotting widget paints live instead.
///
/// Flutter engines before 3.47.2 crash when a picture of an external texture is taken on Linux
/// (flutter/flutter#190774), and the default page transition takes one. A layer that says it
/// cannot be rasterised makes [SnapshotWidget] in its permissive mode, which is what the
/// transitions use, draw the page as it is.
class LiveTexture extends LeafRenderObjectWidget {
  const LiveTexture({super.key, required this.textureId});

  final int textureId;

  @override
  RenderObject createRenderObject(BuildContext context) =>
      _RenderLiveTexture(textureId: textureId);

  @override
  void updateRenderObject(
    BuildContext context,
    covariant TextureBox renderObject,
  ) {
    renderObject.textureId = textureId;
  }
}

class _RenderLiveTexture extends TextureBox {
  _RenderLiveTexture({required super.textureId});

  @override
  void paint(PaintingContext context, Offset offset) {
    context.addLayer(
      _LiveTextureLayer(rect: offset & size, textureId: textureId),
    );
  }
}

class _LiveTextureLayer extends TextureLayer {
  _LiveTextureLayer({required super.rect, required super.textureId});

  @override
  bool supportsRasterization() => false;
}
