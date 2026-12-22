// The texture of the Linux camera preview. The camera itself is in the Rust library the Dart side
// drives; this only draws the pictures that library hands out.
#include "include/wxscan_live/wx_scan_live_plugin.h"

#include <flutter_linux/flutter_linux.h>

#include <cstring>
#include <map>
#include <vector>

namespace {

// `wxcam_picture` of the camera library.
typedef int32_t (*PictureFn)(void* camera, const uint8_t** data, uint32_t* width,
                             uint32_t* height);

}  // namespace

#define WXSCAN_TYPE_TEXTURE (wxscan_texture_get_type())
G_DECLARE_FINAL_TYPE(WxScanTexture, wxscan_texture, WXSCAN, TEXTURE,
                     FlPixelBufferTexture)

struct _WxScanTexture {
  FlPixelBufferTexture parent_instance;
  GMutex mutex;
  void* camera;
  PictureFn picture;
  FlTextureRegistrar* registrar;
  // The picture being drawn: a copy, so that the camera can be closed at any time.
  std::vector<uint8_t>* pixels;
  uint32_t width;
  uint32_t height;
};

G_DEFINE_TYPE(WxScanTexture, wxscan_texture, fl_pixel_buffer_texture_get_type())

static gboolean wxscan_texture_copy_pixels(FlPixelBufferTexture* texture,
                                           const uint8_t** out, uint32_t* width,
                                           uint32_t* height, GError** error) {
  WxScanTexture* self = WXSCAN_TEXTURE(texture);
  g_mutex_lock(&self->mutex);
  const uint8_t* data = nullptr;
  uint32_t w = 0, h = 0;
  if (self->camera != nullptr && self->picture(self->camera, &data, &w, &h)) {
    self->pixels->assign(data, data + static_cast<size_t>(w) * h * 4);
    self->width = w;
    self->height = h;
  }
  g_mutex_unlock(&self->mutex);
  if (self->pixels->empty()) {
    self->pixels->assign(4, 0);
    self->width = self->height = 1;
  }
  *out = self->pixels->data();
  *width = self->width;
  *height = self->height;
  return TRUE;
}

static void wxscan_texture_finalize(GObject* object) {
  WxScanTexture* self = WXSCAN_TEXTURE(object);
  delete self->pixels;
  g_mutex_clear(&self->mutex);
  G_OBJECT_CLASS(wxscan_texture_parent_class)->finalize(object);
}

static void wxscan_texture_class_init(WxScanTextureClass* klass) {
  FL_PIXEL_BUFFER_TEXTURE_CLASS(klass)->copy_pixels = wxscan_texture_copy_pixels;
  G_OBJECT_CLASS(klass)->finalize = wxscan_texture_finalize;
}

static void wxscan_texture_init(WxScanTexture* self) {
  g_mutex_init(&self->mutex);
  self->pixels = new std::vector<uint8_t>();
}

// Called by the camera library on its own thread when a new picture is there.
static void wxscan_frame_ready(void* user) {
  WxScanTexture* self = WXSCAN_TEXTURE(user);
  fl_texture_registrar_mark_texture_frame_available(self->registrar,
                                                    FL_TEXTURE(self));
}

struct _WxScanLivePlugin {
  GObject parent_instance;
  FlTextureRegistrar* registrar;
  FlMethodChannel* channel;
  std::map<int64_t, WxScanTexture*>* textures;
};

G_DECLARE_FINAL_TYPE(WxScanLivePlugin, wx_scan_live_plugin, WX_SCAN_LIVE, PLUGIN,
                     GObject)
G_DEFINE_TYPE(WxScanLivePlugin, wx_scan_live_plugin, g_object_get_type())

static int64_t integer(FlValue* args, const char* key) {
  FlValue* value = fl_value_lookup_string(args, key);
  return value != nullptr && fl_value_get_type(value) == FL_VALUE_TYPE_INT
             ? fl_value_get_int(value)
             : 0;
}

static void attach(WxScanTexture* texture, FlValue* args) {
  g_mutex_lock(&texture->mutex);
  texture->camera = reinterpret_cast<void*>(integer(args, "camera"));
  texture->picture = reinterpret_cast<PictureFn>(integer(args, "picture"));
  g_mutex_unlock(&texture->mutex);
}

static FlMethodResponse* bound(WxScanTexture* texture) {
  g_autoptr(FlValue) map = fl_value_new_map();
  fl_value_set_string_take(map, "textureId",
                           fl_value_new_int(fl_texture_get_id(FL_TEXTURE(texture))));
  fl_value_set_string_take(
      map, "frameCallback",
      fl_value_new_int(reinterpret_cast<int64_t>(&wxscan_frame_ready)));
  fl_value_set_string_take(
      map, "frameUserData",
      fl_value_new_int(reinterpret_cast<int64_t>(texture)));
  return FL_METHOD_RESPONSE(fl_method_success_response_new(map));
}

static void method_call(FlMethodChannel* channel, FlMethodCall* call,
                        gpointer user_data) {
  WxScanLivePlugin* self = WX_SCAN_LIVE_PLUGIN(user_data);
  const gchar* method = fl_method_call_get_name(call);
  FlValue* args = fl_method_call_get_args(call);
  g_autoptr(FlMethodResponse) response = nullptr;
  auto found = self->textures->find(integer(args, "textureId"));
  WxScanTexture* texture =
      found == self->textures->end() ? nullptr : found->second;
  if (strcmp(method, "create") == 0) {
    texture = WXSCAN_TEXTURE(g_object_new(WXSCAN_TYPE_TEXTURE, nullptr));
    texture->registrar = self->registrar;
    fl_texture_registrar_register_texture(self->registrar, FL_TEXTURE(texture));
    (*self->textures)[fl_texture_get_id(FL_TEXTURE(texture))] = texture;
    attach(texture, args);
    response = bound(texture);
  } else if (strcmp(method, "attach") == 0 && texture != nullptr) {
    attach(texture, args);
    response = bound(texture);
  } else if ((strcmp(method, "detach") == 0 || strcmp(method, "release") == 0) &&
             texture != nullptr) {
    g_mutex_lock(&texture->mutex);
    texture->camera = nullptr;
    g_mutex_unlock(&texture->mutex);
    if (strcmp(method, "release") == 0) {
      fl_texture_registrar_unregister_texture(self->registrar,
                                              FL_TEXTURE(texture));
      self->textures->erase(found);
      g_object_unref(texture);
    }
    response = FL_METHOD_RESPONSE(fl_method_success_response_new(nullptr));
  } else {
    response = FL_METHOD_RESPONSE(fl_method_not_implemented_response_new());
  }
  fl_method_call_respond(call, response, nullptr);
}

static void wx_scan_live_plugin_dispose(GObject* object) {
  WxScanLivePlugin* self = WX_SCAN_LIVE_PLUGIN(object);
  if (self->textures != nullptr) {
    for (auto& entry : *self->textures) {
      fl_texture_registrar_unregister_texture(self->registrar,
                                              FL_TEXTURE(entry.second));
      g_object_unref(entry.second);
    }
    delete self->textures;
    self->textures = nullptr;
  }
  g_clear_object(&self->channel);
  g_clear_object(&self->registrar);
  G_OBJECT_CLASS(wx_scan_live_plugin_parent_class)->dispose(object);
}

static void wx_scan_live_plugin_class_init(WxScanLivePluginClass* klass) {
  G_OBJECT_CLASS(klass)->dispose = wx_scan_live_plugin_dispose;
}

static void wx_scan_live_plugin_init(WxScanLivePlugin* self) {
  self->textures = new std::map<int64_t, WxScanTexture*>();
}

void wx_scan_live_plugin_register_with_registrar(FlPluginRegistrar* registrar) {
  WxScanLivePlugin* plugin = WX_SCAN_LIVE_PLUGIN(
      g_object_new(wx_scan_live_plugin_get_type(), nullptr));
  plugin->registrar = FL_TEXTURE_REGISTRAR(
      g_object_ref(fl_plugin_registrar_get_texture_registrar(registrar)));
  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  plugin->channel = fl_method_channel_new(
      fl_plugin_registrar_get_messenger(registrar), "wxscan_live/texture",
      FL_METHOD_CODEC(codec));
  fl_method_channel_set_method_call_handler(plugin->channel, method_call,
                                            g_object_ref(plugin), g_object_unref);
  g_object_unref(plugin);
}
