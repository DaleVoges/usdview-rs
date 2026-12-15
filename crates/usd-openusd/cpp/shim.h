// C ABI over OpenUSD for the Rust side. Every query returns a JSON string
// the caller frees with usdv_string_free. No C++ exception crosses this line.
#pragma once
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct UsdvStage UsdvStage;

enum {
    USDV_SHOW_INACTIVE = 1 << 0,
    USDV_SHOW_UNDEFINED = 1 << 1,
    USDV_SHOW_ABSTRACT = 1 << 2,
    USDV_SHOW_INSTANCE_PROXIES = 1 << 3,
};

char* usdv_version(void);
void usdv_string_free(char* s);
// Registers plugin folders (';'-separated, each holding a plugInfo.json).
// Returns a JSON array of the newly registered plugin names.
char* usdv_register_plugins(const char* paths);
// Sets an environment variable where USD (getenv) will see it.
int usdv_setenv(const char* name, const char* value);

// Returns NULL on failure and sets *error (free it with usdv_string_free).
UsdvStage* usdv_stage_open(const char* path, int load_payloads, char** error);
UsdvStage* usdv_stage_open_layers(const char* const* paths, int count, int load_payloads, char** error);
char* usdv_stage_export_root(UsdvStage* stage, const char* path);
void usdv_stage_free(UsdvStage* stage);
/* Another handle to the same stage, freed separately (for a render thread). */
UsdvStage* usdv_stage_share(UsdvStage* stage);

// These return a JSON document; on failure {"error": "..."}.
char* usdv_stage_info(UsdvStage* stage);
char* usdv_stage_reload(UsdvStage* stage);
char* usdv_children(UsdvStage* stage, const char* path, uint32_t flags);
char* usdv_prim(UsdvStage* stage, const char* path, int use_default_time, double time);
char* usdv_property_value(UsdvStage* stage, const char* prim, const char* property,
                          int use_default_time, double time);
char* usdv_find(UsdvStage* stage, const char* pattern, uint32_t flags, uint32_t limit);
char* usdv_layers(UsdvStage* stage);
char* usdv_load(UsdvStage* stage, const char* path, int load);
char* usdv_set_visibility(UsdvStage* stage, const char* path, int visible);
char* usdv_set_active(UsdvStage* stage, const char* path, int active);
char* usdv_clear_session(UsdvStage* stage);
char* usdv_set_viewer_dome(UsdvStage* stage, int enabled, const char* texture, float intensity, float rotation,
                           int camera_visible);
// {"empty": true} or {"empty": false, "min": [x,y,z], "max": [x,y,z]} in world space.
char* usdv_bounds(UsdvStage* stage, const char* path, int use_default_time, double time);
// {"found": bool}: whether any prim has this purpose authored (e.g. "proxy").
char* usdv_has_purpose(UsdvStage* stage, const char* purpose);
// JSON array of camera prim paths.
char* usdv_cameras(UsdvStage* stage);

// ---------------------------------------------------------------- viewport
// An off-screen Hydra renderer for one stage. Everything here runs on the
// caller's thread; the viewport makes its own GL context current and restores
// the caller's afterwards, so it can live next to a Qt or other GL UI.

typedef struct UsdvViewport UsdvViewport;
char* usdv_viewport_renderer_settings(UsdvViewport* viewport);
char* usdv_viewport_set_renderer_setting(UsdvViewport* viewport, const char* key, const char* type, const char* value);

enum {
    USDV_DRAW_SHADED_SMOOTH = 0,
    USDV_DRAW_SHADED_FLAT = 1,
    USDV_DRAW_WIREFRAME_ON_SURFACE = 2,
    USDV_DRAW_WIREFRAME = 3,
    USDV_DRAW_POINTS = 4,
    USDV_DRAW_GEOM_ONLY = 5,
};

typedef struct UsdvCamera {
    // Free camera, used when camera_path is NULL or empty.
    double eye[3];
    double target[3];
    double up[3];
    double fov_y_degrees;
    double near_clip;
    double far_clip;
    // A UsdGeomCamera prim to look through instead.
    const char* camera_path;
} UsdvCamera;

typedef struct UsdvRenderSettings {
    int32_t width;
    int32_t height;
    int32_t use_default_time;
    double time;
    int32_t draw_mode;
    float complexity;
    int32_t show_guides;
    int32_t show_proxy;
    int32_t show_render;
    int32_t enable_camera_light;
    int32_t enable_scene_lights;
    int32_t enable_scene_materials;
    float clear_color[4];
    float camera_light_intensity;
    int32_t dome_light;
    const char* dome_texture;     /* NULL or "" for the built-in studio HDRI */
    float dome_intensity;
    float dome_rotation;          /* degrees around the stage's up axis */
    int32_t dome_visible;
    int32_t color_mode;           /* 0 raw, 1 sRGB, 2 OpenColorIO */
    const char* ocio_display;
    const char* ocio_view;
    const char* ocio_colorspace;  /* "" for the config's scene_linear */
} UsdvRenderSettings;

// JSON array of {"id", "name"} for every Hydra renderer plugin found.
char* usdv_renderers(void);
UsdvViewport* usdv_viewport_new(UsdvStage* stage, char** error);
void usdv_viewport_free(UsdvViewport* viewport);
char* usdv_viewport_set_renderer(UsdvViewport* viewport, const char* renderer_id);
// Newline-separated prim paths to highlight; empty clears.
char* usdv_viewport_set_selection(UsdvViewport* viewport, const char* paths);
// Renders into out_rgba (width*height*4 bytes, top row first).
// Returns {"converged": bool, "renderer": id, "milliseconds": n}.
char* usdv_viewport_render(UsdvViewport* viewport, const UsdvCamera* camera,
                           const UsdvRenderSettings* settings, uint8_t* out_rgba,
                           size_t out_len);
// Prim under pixel (x, y), from the top-left. {"hit": false} or
// {"hit": true, "path", "instancer", "point": [x,y,z]}.
char* usdv_viewport_pick(UsdvViewport* viewport, const UsdvCamera* camera,
                         const UsdvRenderSettings* settings, double x, double y);

#ifdef __cplusplus
}
#endif
