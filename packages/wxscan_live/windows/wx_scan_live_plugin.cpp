// The texture of the Windows camera preview. The camera itself is in the Rust library the Dart
// side drives; this only draws the pictures that library hands out.
#include "include/wxscan_live/wx_scan_live_plugin_c_api.h"

#include <flutter/method_channel.h>
#include <flutter/plugin_registrar_windows.h>
#include <flutter/standard_method_codec.h>
#include <flutter/texture_registrar.h>

#include <cstdint>
#include <map>
#include <memory>
#include <mutex>
#include <string>
#include <vector>

namespace {

using flutter::EncodableMap;
using flutter::EncodableValue;

// `wxcam_picture` of the camera library.
typedef int32_t (*PictureFn)(void* camera, const uint8_t** data, uint32_t* width,
                             uint32_t* height);

class Texture {
 public:
  explicit Texture(flutter::TextureRegistrar* registrar)
      : registrar_(registrar),
        variant_(std::make_unique<flutter::TextureVariant>(
            flutter::PixelBufferTexture(
                [this](size_t, size_t) { return Copy(); }))) {
    id_ = registrar_->RegisterTexture(variant_.get());
  }

  int64_t id() const { return id_; }

  void Attach(int64_t camera, int64_t picture) {
    std::lock_guard<std::mutex> lock(mutex_);
    camera_ = reinterpret_cast<void*>(camera);
    picture_ = reinterpret_cast<PictureFn>(picture);
  }

  // Called by the camera library on its own thread when a new picture is there.
  static void FrameReady(void* user) {
    auto* self = static_cast<Texture*>(user);
    self->registrar_->MarkTextureFrameAvailable(self->id_);
  }

 private:
  const FlutterDesktopPixelBuffer* Copy() {
    std::lock_guard<std::mutex> lock(mutex_);
    const uint8_t* data = nullptr;
    uint32_t width = 0, height = 0;
    // A copy, so that the camera can be closed at any time.
    if (camera_ != nullptr && picture_(camera_, &data, &width, &height)) {
      pixels_.assign(data, data + static_cast<size_t>(width) * height * 4);
      buffer_.width = width;
      buffer_.height = height;
    }
    if (pixels_.empty()) {
      return nullptr;
    }
    buffer_.buffer = pixels_.data();
    return &buffer_;
  }

  flutter::TextureRegistrar* registrar_;
  std::unique_ptr<flutter::TextureVariant> variant_;
  int64_t id_ = -1;
  std::mutex mutex_;
  void* camera_ = nullptr;
  PictureFn picture_ = nullptr;
  std::vector<uint8_t> pixels_;
  FlutterDesktopPixelBuffer buffer_ = {};
};

int64_t Integer(const EncodableMap& arguments, const char* key) {
  auto found = arguments.find(EncodableValue(std::string(key)));
  return found == arguments.end() ? 0 : found->second.LongValue();
}

EncodableValue Bound(Texture* texture) {
  EncodableMap map;
  map[EncodableValue("textureId")] = EncodableValue(texture->id());
  map[EncodableValue("frameCallback")] =
      EncodableValue(reinterpret_cast<int64_t>(&Texture::FrameReady));
  map[EncodableValue("frameUserData")] =
      EncodableValue(reinterpret_cast<int64_t>(texture));
  return EncodableValue(map);
}

class WxScanLivePlugin : public flutter::Plugin {
 public:
  explicit WxScanLivePlugin(flutter::PluginRegistrarWindows* registrar)
      : textures_registrar_(registrar->texture_registrar()),
        channel_(registrar->messenger(), "wxscan_live/texture",
                 &flutter::StandardMethodCodec::GetInstance()) {
    channel_.SetMethodCallHandler(
        [this](const auto& call, auto result) { Handle(call, std::move(result)); });
  }

 private:
  void Handle(const flutter::MethodCall<EncodableValue>& call,
              std::unique_ptr<flutter::MethodResult<EncodableValue>> result) {
    const auto* arguments = std::get_if<EncodableMap>(call.arguments());
    if (arguments == nullptr) {
      result->Error("BAD_ARGS", "missing arguments");
      return;
    }
    const std::string& method = call.method_name();
    auto found = textures_.find(Integer(*arguments, "textureId"));
    Texture* texture = found == textures_.end() ? nullptr : found->second.get();
    if (method == "create") {
      auto made = std::make_unique<Texture>(textures_registrar_);
      made->Attach(Integer(*arguments, "camera"), Integer(*arguments, "picture"));
      EncodableValue reply = Bound(made.get());
      textures_[made->id()] = std::move(made);
      result->Success(reply);
    } else if (method == "attach" && texture != nullptr) {
      texture->Attach(Integer(*arguments, "camera"),
                      Integer(*arguments, "picture"));
      result->Success(Bound(texture));
    } else if (method == "detach" && texture != nullptr) {
      texture->Attach(0, 0);
      result->Success();
    } else if (method == "release" && texture != nullptr) {
      texture->Attach(0, 0);
      // The engine may still be drawing: the object goes once it has let go.
      std::shared_ptr<Texture> kept = std::move(found->second);
      textures_.erase(found);
      textures_registrar_->UnregisterTexture(kept->id(), [kept]() {});
      result->Success();
    } else {
      result->NotImplemented();
    }
  }

  flutter::TextureRegistrar* textures_registrar_;
  flutter::MethodChannel<EncodableValue> channel_;
  std::map<int64_t, std::unique_ptr<Texture>> textures_;
};

}  // namespace

void WxScanLivePluginCApiRegisterWithRegistrar(
    FlutterDesktopPluginRegistrarRef registrar) {
  auto* windows =
      flutter::PluginRegistrarManager::GetInstance()
          ->GetRegistrar<flutter::PluginRegistrarWindows>(registrar);
  windows->AddPlugin(std::make_unique<WxScanLivePlugin>(windows));
}
