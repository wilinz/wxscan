/// The camera on Windows and Linux. Frames are taken, shown and read in the Rust library; this
/// side opens it, hands its picture to a texture of the (small) native plugin, and forwards what
/// it reports.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:ffi' as ffi;
import 'dart:io';
import 'dart:isolate';

import 'package:ffi/ffi.dart';
import 'package:flutter/services.dart';

import '../platform.dart';
import 'bindings.dart' as native;

/// Registered by Flutter as the implementation on Windows and Linux.
class WxScanDesktop extends WxScanPlatform {
  static void registerWith() => WxScanPlatform.instance = WxScanDesktop();

  static const _texture = MethodChannel('wxscan_live/texture');

  final _scans = StreamController<String>.broadcast();
  late final StreamController<Map<String, dynamic>>
  _sizes = StreamController<Map<String, dynamic>>.broadcast(
    // A controller subscribes after `initialize`, and needs the size it missed.
    onListen: () {
      if (_size case final size?) _sizes.add(size);
    },
  );
  Map<String, dynamic>? _size;

  /// Completed by the first frame's size, or by what went wrong before one.
  Completer<void>? _first;

  ffi.Pointer<native.Camera>? _camera;
  ffi.NativeCallable<native.EventFn>? _events;
  int _textureId = -1;
  int _session = 0;
  bool _scanning = true;
  int _shortSide = 720;
  int _scanner = 0;
  Uint8List? _detect;
  Uint8List? _sr;

  /// Serialises opening and closing, which both take time.
  Future<void> _queue = Future<void>.value();

  Future<T> _locked<T>(Future<T> Function() body) {
    final result = _queue.then((_) => body());
    _queue = result.then<void>((_) {}, onError: (_) {});
    return result;
  }

  @override
  Future<Map<String, dynamic>?> initialize({
    required int shortSide,
    Uint8List? detectModel,
    Uint8List? srModel,
    String? detectModelPath,
    String? srModelPath,
    int scannerHandle = 0,
  }) => _locked(() async {
    // One camera: whoever asks last has it.
    await _close();
    _shortSide = shortSide;
    _scanner = scannerHandle;
    _detect = detectModel ?? _read(detectModelPath);
    _sr = srModel ?? _read(srModelPath);
    _scanning = true;
    final loaded = await _open();
    return {
      'previewWidth': _size!['width'],
      'previewHeight': _size!['height'],
      'textureId': _textureId,
      'sessionId': ++_session,
      'displayRotation': 0,
      'nativeReady': true,
      'modelsLoaded': loaded,
    };
  });

  static Uint8List? _read(String? path) {
    if (path == null) return null;
    try {
      return File(path).readAsBytesSync();
    } on FileSystemException {
      // As on the other platforms, weights that will not read are not fatal.
      return null;
    }
  }

  /// Opens the camera and binds it to the texture, and waits for its first picture; returns
  /// whether the networks loaded.
  Future<bool> _open() async {
    final first = _first = Completer<void>();
    // Listened to below; an error before that must not go unhandled.
    first.future.ignore();
    final events = ffi.NativeCallable<native.EventFn>.listener(_onEvent);
    final ffi.Pointer<native.Camera> camera;
    try {
      camera = await _openCamera(
        events.nativeFunction.address,
        _shortSide,
        _scanner,
        _detect,
        _sr,
      );
    } catch (_) {
      events.close();
      rethrow;
    }
    _camera = camera;
    _events = events;
    native.cameraSetScanning(camera, _scanning ? 1 : 0);
    final arguments = {
      'camera': camera.address,
      'picture': ffi.Native.addressOf<ffi.NativeFunction<native.PictureFn>>(
        native.cameraPicture,
      ).address,
    };
    final Map<String, dynamic> made;
    if (_textureId < 0) {
      made = (await _texture.invokeMapMethod<String, dynamic>(
        'create',
        arguments,
      ))!;
      _textureId = made['textureId'] as int;
    } else {
      made = (await _texture.invokeMapMethod<String, dynamic>('attach', {
        ...arguments,
        'textureId': _textureId,
      }))!;
    }
    native.cameraSetFrameCallback(
      camera,
      ffi.Pointer.fromAddress(made['frameCallback'] as int),
      ffi.Pointer.fromAddress(made['frameUserData'] as int),
    );
    try {
      await first.future.timeout(
        const Duration(seconds: 15),
        onTimeout: () => throw PlatformException(
          code: 'INIT_ERROR',
          message: 'the camera delivered no picture',
        ),
      );
    } catch (_) {
      await _close();
      rethrow;
    }
    return native.cameraModelsLoaded(camera) != 0;
  }

  /// Opening a device can take seconds, so it happens on another isolate.
  static Future<ffi.Pointer<native.Camera>> _openCamera(
    int events,
    int shortSide,
    int scanner,
    Uint8List? detect,
    Uint8List? sr,
  ) async {
    final (address, error) = await Isolate.run(() {
      return using((arena) {
        ffi.Pointer<ffi.Uint8> copy(Uint8List? bytes) {
          if (bytes == null || bytes.isEmpty) return ffi.nullptr;
          final out = arena<ffi.Uint8>(bytes.length);
          out.asTypedList(bytes.length).setAll(0, bytes);
          return out;
        }

        final message = arena<ffi.Pointer<Utf8>>();
        final camera = native.cameraOpen(
          ffi.nullptr,
          shortSide,
          scanner,
          copy(detect),
          detect?.length ?? 0,
          copy(sr),
          sr?.length ?? 0,
          ffi.Pointer.fromAddress(events),
          message,
        );
        String? said;
        if (camera == ffi.nullptr && message.value != ffi.nullptr) {
          said = message.value.toDartString();
          native.stringFree(message.value);
        }
        return (camera.address, said);
      });
    });
    if (address == 0) throw _exception(error);
    return ffi.Pointer.fromAddress(address);
  }

  static PlatformException _exception(String? json) {
    final map = json == null ? null : jsonDecode(json) as Map<String, dynamic>;
    return PlatformException(
      code: map?['code'] as String? ?? 'INIT_ERROR',
      message: map?['message'] as String? ?? 'the camera could not be opened',
    );
  }

  void _onEvent(int kind, ffi.Pointer<Utf8> pointer) {
    final json = pointer.toDartString();
    native.stringFree(pointer);
    switch (kind) {
      case 1:
        // Results are posted from the recogniser's thread; one posted just before a pause
        // arrives after it.
        if (_scanning) _scans.add(json);
      case 2:
        final size = jsonDecode(json) as Map<String, dynamic>;
        _size = size;
        _sizes.add(size);
        if (_first case final first? when !first.isCompleted) first.complete();
      case 3:
        if (_first case final first? when !first.isCompleted) {
          first.completeError(_exception(json));
        } else {
          _scans.addError(_exception(json));
        }
    }
  }

  /// Stops the stream; the texture stays for the next camera.
  Future<void> _close() async {
    final camera = _camera;
    if (camera == null) return;
    _camera = null;
    _size = null;
    native.cameraSetFrameCallback(camera, ffi.nullptr, ffi.nullptr);
    // The texture lets go of the camera before it is freed.
    await _texture.invokeMethod<void>('detach', {'textureId': _textureId});
    final address = camera.address;
    await Isolate.run(
      () => native.cameraClose(ffi.Pointer.fromAddress(address)),
    );
    _events?.close();
    _events = null;
  }

  @override
  Stream<String> get scanEvents => _scans.stream;

  @override
  Stream<Map<String, dynamic>> get previewSizeEvents => _sizes.stream;

  @override
  Future<void> setResolution(int shortSide) => _locked(() async {
    if (_camera == null || shortSide == _shortSide) {
      _shortSide = shortSide;
      return;
    }
    await _close();
    _shortSide = shortSide;
    await _open();
  });

  @override
  Future<void> setScanning(bool value) async {
    _scanning = value;
    if (_camera case final camera?) {
      native.cameraSetScanning(camera, value ? 1 : 0);
    }
  }

  // Desktop cameras have neither a torch nor a zoom or focus to drive from here.
  @override
  Future<void> setTorch(bool value) async {}

  @override
  Future<bool> hasTorch() async => false;

  @override
  Future<double> setZoom(double ratio) async => 1.0;

  @override
  Future<Map<String, dynamic>?> zoomRange() async => {
    'min': 1.0,
    'max': 1.0,
    'current': 1.0,
  };

  @override
  Future<bool> focusAt(double x, double y) async => false;

  @override
  Future<Uint8List?> grabFrame() async {
    final camera = _camera;
    if (camera == null) return null;
    return using((arena) {
      final length = arena<ffi.Size>();
      final data = native.cameraJpeg(camera, length);
      if (data == ffi.nullptr) return null;
      final out = Uint8List.fromList(data.asTypedList(length.value));
      native.bytesFree(data, length.value);
      return out;
    });
  }

  @override
  Future<void> dispose({int sessionId = 0}) => _locked(() async {
    // A controller that lost the camera to a later one closes nothing.
    if (sessionId != 0 && sessionId != _session) return;
    await _close();
    if (_textureId >= 0) {
      await _texture.invokeMethod<void>('release', {'textureId': _textureId});
      _textureId = -1;
    }
  });

  @override
  Future<String?> selfTestNative({
    required Uint8List gray,
    required int width,
    required int height,
    required int rotation,
  }) async => null;
}
