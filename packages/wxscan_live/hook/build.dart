/// Builds the desktop camera library (`rust/`) for Windows and Linux. The other platforms take
/// their camera from the plugin's own Swift and Kotlin and get nothing from here.
library;

import 'package:code_assets/code_assets.dart';
import 'package:hooks/hooks.dart';
import 'package:native_toolchain_rust/native_toolchain_rust.dart';
// The same "fetch rustup where the machine has none" that building `wxscan` relies on.
// ignore: implementation_imports
import 'package:wxscan/src/hook/rustup.dart';

void main(List<String> args) async {
  // Runs the hook again with a fetched rustup where there is none.
  if (!await ensureRustup(args)) return;
  await build(args, (input, output) async {
    if (!input.config.buildCodeAssets) return;
    final os = input.config.code.targetOS;
    if (os != OS.linux && os != OS.windows) return;
    await const RustBuilder(
      assetName: 'src/desktop/bindings.dart',
    ).run(input: input, output: output);
  });
}
