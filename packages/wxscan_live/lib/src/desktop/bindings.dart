/// The C interface of the desktop camera library (`rust/src/lib.rs`), which the build hook
/// bundles for Windows and Linux.
@ffi.DefaultAsset('package:wxscan_live/src/desktop/bindings.dart')
library;

import 'dart:ffi' as ffi;

import 'package:ffi/ffi.dart';

/// Stands for the camera object of the library.
final class Camera extends ffi.Opaque {}

typedef EventFn = ffi.Void Function(ffi.Int32 kind, ffi.Pointer<Utf8> json);
typedef FrameFn = ffi.Void Function(ffi.Pointer<ffi.Void> user);
typedef PictureFn =
    ffi.Int32 Function(
      ffi.Pointer<ffi.Void> camera,
      ffi.Pointer<ffi.Pointer<ffi.Uint8>> data,
      ffi.Pointer<ffi.Uint32> width,
      ffi.Pointer<ffi.Uint32> height,
    );

@ffi.Native<
  ffi.Pointer<Camera> Function(
    ffi.Pointer<Utf8>,
    ffi.Uint32,
    ffi.UintPtr,
    ffi.Pointer<ffi.Uint8>,
    ffi.Size,
    ffi.Pointer<ffi.Uint8>,
    ffi.Size,
    ffi.Pointer<ffi.NativeFunction<EventFn>>,
    ffi.Pointer<ffi.Pointer<Utf8>>,
  )
>(symbol: 'wxcam_open')
external ffi.Pointer<Camera> cameraOpen(
  ffi.Pointer<Utf8> spec,
  int shortSide,
  int scanner,
  ffi.Pointer<ffi.Uint8> detect,
  int detectLength,
  ffi.Pointer<ffi.Uint8> sr,
  int srLength,
  ffi.Pointer<ffi.NativeFunction<EventFn>> event,
  ffi.Pointer<ffi.Pointer<Utf8>> error,
);

@ffi.Native<ffi.Int32 Function(ffi.Pointer<Camera>)>(
  symbol: 'wxcam_models_loaded',
)
external int cameraModelsLoaded(ffi.Pointer<Camera> camera);

@ffi.Native<ffi.Void Function(ffi.Pointer<Camera>, ffi.Int32)>(
  symbol: 'wxcam_set_scanning',
)
external void cameraSetScanning(ffi.Pointer<Camera> camera, int on);

@ffi.Native<
  ffi.Void Function(
    ffi.Pointer<Camera>,
    ffi.Pointer<ffi.NativeFunction<FrameFn>>,
    ffi.Pointer<ffi.Void>,
  )
>(symbol: 'wxcam_set_frame_callback')
external void cameraSetFrameCallback(
  ffi.Pointer<Camera> camera,
  ffi.Pointer<ffi.NativeFunction<FrameFn>> callback,
  ffi.Pointer<ffi.Void> user,
);

/// Only its address is used: the texture plugin calls it.
@ffi.Native<PictureFn>(symbol: 'wxcam_picture')
external int cameraPicture(
  ffi.Pointer<ffi.Void> camera,
  ffi.Pointer<ffi.Pointer<ffi.Uint8>> data,
  ffi.Pointer<ffi.Uint32> width,
  ffi.Pointer<ffi.Uint32> height,
);

@ffi.Native<
  ffi.Pointer<ffi.Uint8> Function(ffi.Pointer<Camera>, ffi.Pointer<ffi.Size>)
>(symbol: 'wxcam_jpeg')
external ffi.Pointer<ffi.Uint8> cameraJpeg(
  ffi.Pointer<Camera> camera,
  ffi.Pointer<ffi.Size> length,
);

@ffi.Native<ffi.Void Function(ffi.Pointer<ffi.Uint8>, ffi.Size)>(
  symbol: 'wxcam_bytes_free',
)
external void bytesFree(ffi.Pointer<ffi.Uint8> data, int length);

@ffi.Native<ffi.Void Function(ffi.Pointer<Camera>)>(symbol: 'wxcam_close')
external void cameraClose(ffi.Pointer<Camera> camera);

@ffi.Native<ffi.Void Function(ffi.Pointer<Utf8>)>(symbol: 'wxcam_string_free')
external void stringFree(ffi.Pointer<Utf8> text);
