// Off-screen Hydra viewport. Owns a hidden OpenGL context, renders a stage
// with UsdImagingGLEngine into a framebuffer object and reads the pixels back,
// so any host (egui, Qt, a thumbnailer) can show the image.

#include "shim.h"
#include "internal.h"
#include "util.h"

// garch's loader must come before anything else that declares GL symbols.
#include <pxr/imaging/garch/glApi.h>

#if defined(_WIN32)
#include <windows.h>
#else
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <cstring>
#endif

#include <pxr/base/gf/camera.h>
#include <pxr/base/gf/frustum.h>
#include <pxr/base/gf/matrix4d.h>
#include <pxr/base/tf/fileUtils.h>
#include <pxr/base/tf/getenv.h>
#include <pxr/base/tf/stringUtils.h>
#include <pxr/imaging/cameraUtil/conformWindow.h>
#include <pxr/imaging/glf/simpleLight.h>
#include <pxr/imaging/glf/simpleMaterial.h>
#include <pxr/imaging/hd/tokens.h>
#include <pxr/base/plug/plugin.h>
#include <pxr/base/plug/registry.h>
#include <pxr/imaging/hdx/tokens.h>
#include <pxr/base/gf/rotation.h>
#include <pxr/usd/usdGeom/metrics.h>
#include <pxr/usd/usdGeom/camera.h>
#include <pxr/usdImaging/usdImagingGL/engine.h>
#include <pxr/usdImaging/usdImagingGL/renderParams.h>

#include <algorithm>
#include <chrono>
#include <cstring>
#include <memory>

PXR_NAMESPACE_USING_DIRECTIVE
using namespace usdv;

namespace {

// ---------------------------------------------------------------- GL context

#if defined(_WIN32)

class GlContext {
public:
    bool Create(std::string* error) {
        static const char* kClass = "usdv_offscreen_gl";
        HINSTANCE instance = GetModuleHandleA(nullptr);
        WNDCLASSA wc = {};
        wc.style = CS_OWNDC;
        wc.lpfnWndProc = DefWindowProcA;
        wc.hInstance = instance;
        wc.lpszClassName = kClass;
        RegisterClassA(&wc);  // fails harmlessly when already registered

        _hwnd = CreateWindowA(kClass, "usdv", WS_OVERLAPPEDWINDOW, 0, 0, 16, 16,
                              nullptr, nullptr, instance, nullptr);
        if (!_hwnd) return Fail(error, "CreateWindow failed");
        _dc = GetDC(_hwnd);

        PIXELFORMATDESCRIPTOR pfd = {};
        pfd.nSize = sizeof(pfd);
        pfd.nVersion = 1;
        pfd.dwFlags = PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER;
        pfd.iPixelType = PFD_TYPE_RGBA;
        pfd.cColorBits = 32;
        pfd.cDepthBits = 24;
        pfd.cStencilBits = 8;
        int format = ChoosePixelFormat(_dc, &pfd);
        if (!format || !SetPixelFormat(_dc, format, &pfd))
            return Fail(error, "no usable OpenGL pixel format");

        // A legacy context gives the driver's newest compatibility profile,
        // which is what Storm wants (GL 4.5 compatibility).
        _rc = wglCreateContext(_dc);
        if (!_rc) return Fail(error, "wglCreateContext failed");
        return true;
    }

    ~GlContext() {
        if (_rc) wglDeleteContext(_rc);
        if (_dc) ReleaseDC(_hwnd, _dc);
        if (_hwnd) DestroyWindow(_hwnd);
    }

    void MakeCurrent() const { wglMakeCurrent(_dc, _rc); }

private:
    static bool Fail(std::string* error, const char* message) {
        if (error) *error = message;
        return false;
    }
    HWND _hwnd = nullptr;
    HDC _dc = nullptr;
    HGLRC _rc = nullptr;
};

// Makes our context current and restores the host's (Qt, for one) afterwards.
class ScopedCurrent {
public:
    explicit ScopedCurrent(const GlContext& ctx)
        : _prevDc(wglGetCurrentDC()), _prevRc(wglGetCurrentContext()) {
        ctx.MakeCurrent();
    }
    ~ScopedCurrent() { wglMakeCurrent(_prevDc, _prevRc); }

private:
    HDC _prevDc;
    HGLRC _prevRc;
};

#else  // EGL: works with a desktop (X11, Wayland) and without one (servers, CI).

class GlContext {
public:
    bool Create(std::string* error) {
        // The platform's default display; with no display server, Mesa's
        // surfaceless platform or the first GPU device.
        _display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
        EGLint major = 0, minor = 0;
        if (_display == EGL_NO_DISPLAY || !eglInitialize(_display, &major, &minor)) {
            auto getPlatformDisplay = reinterpret_cast<PFNEGLGETPLATFORMDISPLAYEXTPROC>(
                eglGetProcAddress("eglGetPlatformDisplayEXT"));
            _display = EGL_NO_DISPLAY;
            if (getPlatformDisplay) {
                _display = getPlatformDisplay(EGL_PLATFORM_SURFACELESS_MESA, EGL_DEFAULT_DISPLAY, nullptr);
                if (_display != EGL_NO_DISPLAY && !eglInitialize(_display, &major, &minor)) {
                    _display = EGL_NO_DISPLAY;
                }
            }
            if (_display == EGL_NO_DISPLAY) return Fail(error, "no EGL display");
        }
        if (!eglBindAPI(EGL_OPENGL_API)) return Fail(error, "EGL has no desktop OpenGL");

        // Any surface type: drawing goes to our own framebuffer object, and a
        // display-less machine has no window configs (EGL's default ask).
        const EGLint full[] = {
            EGL_SURFACE_TYPE, 0, EGL_RENDERABLE_TYPE, EGL_OPENGL_BIT,
            EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8,
            EGL_DEPTH_SIZE, 24, EGL_STENCIL_SIZE, 8,
            EGL_NONE};
        const EGLint minimal[] = {EGL_SURFACE_TYPE, 0, EGL_RENDERABLE_TYPE, EGL_OPENGL_BIT, EGL_NONE};
        EGLConfig config = nullptr;
        EGLint count = 0;
        if (!eglChooseConfig(_display, full, &config, 1, &count) || count == 0) {
            if (!eglChooseConfig(_display, minimal, &config, 1, &count) || count == 0)
                return Fail(error, "no usable EGL config");
        }
        EGLint surfaceTypes = 0;
        eglGetConfigAttrib(_display, config, EGL_SURFACE_TYPE, &surfaceTypes);

        // Storm wants GL 4.5 with the compatibility profile; fall back to
        // whatever the driver gives.
        const EGLint compat[] = {
            EGL_CONTEXT_MAJOR_VERSION, 4, EGL_CONTEXT_MINOR_VERSION, 5,
            EGL_CONTEXT_OPENGL_PROFILE_MASK, EGL_CONTEXT_OPENGL_COMPATIBILITY_PROFILE_BIT,
            EGL_NONE};
        _context = eglCreateContext(_display, config, EGL_NO_CONTEXT, compat);
        if (_context == EGL_NO_CONTEXT)
            _context = eglCreateContext(_display, config, EGL_NO_CONTEXT, nullptr);
        if (_context == EGL_NO_CONTEXT) return Fail(error, "eglCreateContext failed");

        // Rendering goes to our own framebuffer object: no surface is needed
        // where the driver allows that, else a tiny pbuffer.
        const char* extensions = eglQueryString(_display, EGL_EXTENSIONS);
        if (!extensions || !strstr(extensions, "EGL_KHR_surfaceless_context")) {
            if (!(surfaceTypes & EGL_PBUFFER_BIT))
                return Fail(error, "EGL offers neither surfaceless contexts nor pbuffers");
            const EGLint pbufferAttribs[] = {EGL_WIDTH, 16, EGL_HEIGHT, 16, EGL_NONE};
            _surface = eglCreatePbufferSurface(_display, config, pbufferAttribs);
            if (_surface == EGL_NO_SURFACE) return Fail(error, "eglCreatePbufferSurface failed");
        }
        return true;
    }

    ~GlContext() {
        if (_display == EGL_NO_DISPLAY) return;
        if (_context != EGL_NO_CONTEXT) eglDestroyContext(_display, _context);
        if (_surface != EGL_NO_SURFACE) eglDestroySurface(_display, _surface);
    }

    void MakeCurrent() const { eglMakeCurrent(_display, _surface, _surface, _context); }

private:
    static bool Fail(std::string* error, const char* message) {
        if (error) *error = message;
        return false;
    }
    EGLDisplay _display = EGL_NO_DISPLAY;
    EGLContext _context = EGL_NO_CONTEXT;
    EGLSurface _surface = EGL_NO_SURFACE;
};

// Makes our context current and restores the host's afterwards.
class ScopedCurrent {
public:
    explicit ScopedCurrent(const GlContext& ctx)
        : _display(eglGetCurrentDisplay()),
          _draw(eglGetCurrentSurface(EGL_DRAW)),
          _read(eglGetCurrentSurface(EGL_READ)),
          _context(eglGetCurrentContext()) {
        ctx.MakeCurrent();
    }
    ~ScopedCurrent() {
        if (_display != EGL_NO_DISPLAY) {
            eglMakeCurrent(_display, _draw, _read, _context);
        }
    }

private:
    EGLDisplay _display;
    EGLSurface _draw;
    EGLSurface _read;
    EGLContext _context;
};

#endif

UsdTimeCode Time(int useDefault, double time) {
    return useDefault ? UsdTimeCode::Default() : UsdTimeCode(time);
}

UsdImagingGLDrawMode DrawMode(int mode) {
    switch (mode) {
        case USDV_DRAW_WIREFRAME: return UsdImagingGLDrawMode::DRAW_WIREFRAME;
        case USDV_DRAW_WIREFRAME_ON_SURFACE: return UsdImagingGLDrawMode::DRAW_WIREFRAME_ON_SURFACE;
        case USDV_DRAW_SHADED_FLAT: return UsdImagingGLDrawMode::DRAW_SHADED_FLAT;
        case USDV_DRAW_POINTS: return UsdImagingGLDrawMode::DRAW_POINTS;
        case USDV_DRAW_GEOM_ONLY: return UsdImagingGLDrawMode::DRAW_GEOM_ONLY;
        default: return UsdImagingGLDrawMode::DRAW_SHADED_SMOOTH;
    }
}

}  // namespace

// The default dome image: the review light rig's HDRI, shipped with the app
// (USDVIEW_RS_DEFAULT_HDRI, set at startup), else Hydra's studio HDRI.
std::string DefaultDomeTexture() {
    static const std::string path = [] {
        const std::string ours = TfGetenv("USDVIEW_RS_DEFAULT_HDRI");
        if (!ours.empty() && TfIsFile(ours)) return ours;
        PlugPluginPtr hdx = PlugRegistry::GetInstance().GetPluginWithName("hdx");
        return hdx ? hdx->FindPluginResource("textures/StinsonBeach.hdr", true) : std::string();
    }();
    return path;
}

struct UsdvViewport {
    UsdStageRefPtr stage;
    GlContext gl;
    std::unique_ptr<UsdImagingGLEngine> engine;
    GLuint fbo = 0, color = 0, depth = 0;
    int width = 0, height = 0;
    std::vector<uint8_t> scratch;
    int domeVisible = -1;  // last value sent to the renderer

    ~UsdvViewport() {
        ScopedCurrent current(gl);
        engine.reset();  // Hydra must be torn down with its context current
        FreeTargets();
    }

    void FreeTargets() {
        if (fbo) glDeleteFramebuffers(1, &fbo);
        if (color) glDeleteRenderbuffers(1, &color);
        if (depth) glDeleteRenderbuffers(1, &depth);
        fbo = color = depth = 0;
        width = height = 0;
    }

    void EnsureTargets(int w, int h) {
        if (fbo && w == width && h == height) return;
        FreeTargets();
        glGenRenderbuffers(1, &color);
        glBindRenderbuffer(GL_RENDERBUFFER, color);
        glRenderbufferStorage(GL_RENDERBUFFER, GL_RGBA8, w, h);
        glGenRenderbuffers(1, &depth);
        glBindRenderbuffer(GL_RENDERBUFFER, depth);
        glRenderbufferStorage(GL_RENDERBUFFER, GL_DEPTH24_STENCIL8, w, h);
        glGenFramebuffers(1, &fbo);
        glBindFramebuffer(GL_FRAMEBUFFER, fbo);
        glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, color);
        glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_DEPTH_STENCIL_ATTACHMENT, GL_RENDERBUFFER, depth);
        glBindRenderbuffer(GL_RENDERBUFFER, 0);
        if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE)
            throw std::runtime_error("offscreen framebuffer is incomplete");
        width = w;
        height = h;
    }

    // The frustum for the free camera or a scene camera, conformed to the image.
    GfFrustum Frustum(const UsdvCamera& cam, const UsdvRenderSettings& rs) const {
        const double aspect = double(rs.width) / double(std::max(rs.height, 1));
        if (cam.camera_path && cam.camera_path[0]) {
            UsdGeomCamera camera(stage->GetPrimAtPath(SdfPath(cam.camera_path)));
            if (!camera) throw std::runtime_error(std::string("not a camera: ") + cam.camera_path);
            GfCamera gfCam = camera.GetCamera(Time(rs.use_default_time, rs.time));
            GfFrustum f = gfCam.GetFrustum();
            CameraUtilConformWindow(&f, CameraUtilFit, aspect);
            return f;
        }
        GfVec3d eye(cam.eye[0], cam.eye[1], cam.eye[2]);
        GfVec3d target(cam.target[0], cam.target[1], cam.target[2]);
        GfVec3d up(cam.up[0], cam.up[1], cam.up[2]);
        GfFrustum f;
        f.SetPerspective(cam.fov_y_degrees, aspect, cam.near_clip, cam.far_clip);
        f.SetPositionAndRotationFromMatrix(GfMatrix4d().SetLookAt(eye, target, up).GetInverse());
        return f;
    }

    UsdImagingGLRenderParams Params(const UsdvRenderSettings& rs) const {
        UsdImagingGLRenderParams p;
        p.frame = Time(rs.use_default_time, rs.time);
        p.complexity = rs.complexity;
        p.drawMode = DrawMode(rs.draw_mode);
        p.showGuides = rs.show_guides != 0;
        p.showProxy = rs.show_proxy != 0;
        p.showRender = rs.show_render != 0;
        p.enableLighting = true;
        p.enableSceneMaterials = rs.enable_scene_materials != 0;
        p.enableSceneLights = rs.enable_scene_lights != 0;
        p.highlight = true;
        p.cullStyle = UsdImagingGLCullStyle::CULL_STYLE_BACK_UNLESS_DOUBLE_SIDED;
        // Transparent, so the framebuffer's clear colour (set before the
        // render) shows behind the image: in the AOV it would go through the
        // display transform too, and ACES turns the grey nearly black.
        p.clearColor = GfVec4f(0.0f);
        switch (rs.color_mode) {
        case 0: p.colorCorrectionMode = HdxColorCorrectionTokens->disabled; break;
        case 2:
            p.colorCorrectionMode = HdxColorCorrectionTokens->openColorIO;
            p.ocioDisplay = TfToken(rs.ocio_display ? rs.ocio_display : "");
            p.ocioView = TfToken(rs.ocio_view ? rs.ocio_view : "");
            p.ocioColorSpace = TfToken(rs.ocio_colorspace ? rs.ocio_colorspace : "");
            break;
        default: p.colorCorrectionMode = HdxColorCorrectionTokens->sRGB; break;
        }
        return p;
    }

    void SetLights(const UsdvRenderSettings& rs) {
        GlfSimpleLightVector lights;
        if (rs.enable_camera_light) {
            const float i = rs.camera_light_intensity;
            GlfSimpleLight light;
            light.SetID(SdfPath("/__usdviewrs/cameraLight"));
            light.SetIsCameraSpaceLight(true);
            light.SetPosition(GfVec4f(0, 0, 0, 1));  // at the eye
            light.SetDiffuse(GfVec4f(i, i, i, 1));
            light.SetSpecular(GfVec4f(0.2f * i, 0.2f * i, 0.2f * i, 1));
            lights.push_back(light);
        }
        // Storm draws Hydra's built-in dome; other renderers get a UsdLux dome
        // prim from the app instead (usdv_set_viewer_dome), since e.g. Arnold
        // ignores the built-in one's HDRI.
        const bool storm = engine->GetCurrentRendererId() == TfToken("HdStormRendererPlugin");
        if (rs.dome_light && storm) {
            const float i = rs.dome_intensity;
            std::string texture = rs.dome_texture ? rs.dome_texture : "";
            if (texture.empty()) texture = DefaultDomeTexture();
            // Latlong images are Y-up; turn the dome for Z-up stages.
            const bool zUp = UsdGeomGetStageUpAxis(stage) == UsdGeomTokens->z;
            const GfVec3d up = zUp ? GfVec3d::ZAxis() : GfVec3d::YAxis();
            GfMatrix4d xf(1.0);
            if (zUp) xf.SetRotate(GfRotation(GfVec3d::XAxis(), 90.0));
            xf = xf * GfMatrix4d().SetRotate(GfRotation(up, rs.dome_rotation));
            GlfSimpleLight dome;
            dome.SetID(SdfPath("/__usdviewrs/domeLight"));
            dome.SetIsDomeLight(true);
            dome.SetDomeLightTextureFile(SdfAssetPath(texture, texture));
            dome.SetTransform(xf);
            dome.SetDiffuse(GfVec4f(i, i, i, 1));
            dome.SetSpecular(GfVec4f(i, i, i, 1));
            lights.push_back(dome);
        }
        const int visible = rs.dome_light && rs.dome_visible ? 1 : 0;
        if (visible != domeVisible) {
            engine->SetRendererSetting(HdRenderSettingsTokens->domeLightCameraVisibility, VtValue(visible == 1));
            domeVisible = visible;
        }
        GlfSimpleMaterial material;
        material.SetAmbient(GfVec4f(0.2f, 0.2f, 0.2f, 1));
        material.SetSpecular(GfVec4f(0.1f, 0.1f, 0.1f, 1));
        material.SetShininess(32.0);
        engine->SetLightingState(lights, material, GfVec4f(0.02f, 0.02f, 0.02f, 1));
    }
};

extern "C" {

char* usdv_renderers(void) {
    return Guard([&] {
        Json j;
        j.BeginArray();
        for (const TfToken& id : UsdImagingGLEngine::GetRendererPlugins()) {
            j.BeginObject()
                .KV("id", id.GetString())
                .KV("name", UsdImagingGLEngine::GetRendererDisplayName(id))
                .EndObject();
        }
        j.EndArray();
        return j.str();
    });
}

UsdvViewport* usdv_viewport_new(UsdvStage* s, char** error) {
    TfErrorMark mark;
    try {
        auto vp = std::make_unique<UsdvViewport>();
        vp->stage = s->stage;
        std::string glError;
        if (!vp->gl.Create(&glError)) throw std::runtime_error(glError);
        ScopedCurrent current(vp->gl);
        if (!GarchGLApiLoad()) throw std::runtime_error("could not load OpenGL functions");
        UsdImagingGLEngine::Parameters params;
        params.displayUnloadedPrimsWithBounds = true;
        // Otherwise Hydra picks the highest-priority plugin, which may be a
        // slow CPU renderer. Callers switch with usdv_viewport_set_renderer.
        params.rendererPluginId = TfToken("HdStormRendererPlugin");
        vp->engine = std::make_unique<UsdImagingGLEngine>(params);
        // Into a colour AOV, like usdview: Hydra only colour-corrects (sRGB,
        // OpenColorIO) an AOV. Without one Storm draws straight to the
        // framebuffer, uncorrected.
        vp->engine->SetRendererAov(HdAovTokens->color);
        // Half transparent like usdview: other renderers get it painted over
        // their image, where an opaque colour hides the shading.
        vp->engine->SetSelectionColor(GfVec4f(1.0f, 0.85f, 0.1f, 0.5f));
        mark.Clear();
        return vp.release();
    } catch (const std::exception& e) {
        std::string errors = CollectErrors(mark);
        if (error) *error = Dup(errors.empty() ? e.what() : std::string(e.what()) + "\n" + errors);
    } catch (...) {
        if (error) *error = Dup("unknown C++ exception");
    }
    return nullptr;
}

void usdv_viewport_free(UsdvViewport* vp) { delete vp; }

// Settings the viewer manages itself, kept out of the list.
static bool ViewerOwned(const TfToken& key) { return key == HdRenderSettingsTokens->domeLightCameraVisibility; }

// The current renderer's own settings (samples, denoise...), as listed by
// its render delegate: [{key, name, type, value, default}], values as text.
char* usdv_viewport_renderer_settings(UsdvViewport* vp) {
    return Guard([&] {
        auto text = [](const VtValue& v, std::string& type) -> std::string {
            if (v.IsHolding<bool>()) return type = "bool", v.UncheckedGet<bool>() ? "1" : "0";
            if (v.IsHolding<int>()) return type = "int", std::to_string(v.UncheckedGet<int>());
            if (v.IsHolding<unsigned int>()) return type = "int", std::to_string(v.UncheckedGet<unsigned int>());
            if (v.IsHolding<int64_t>()) return type = "int", std::to_string(v.UncheckedGet<int64_t>());
            if (v.IsHolding<float>()) return type = "float", TfStringify(v.UncheckedGet<float>());
            if (v.IsHolding<double>()) return type = "float", TfStringify(v.UncheckedGet<double>());
            if (v.IsHolding<std::string>()) return type = "string", v.UncheckedGet<std::string>();
            if (v.IsHolding<TfToken>()) return type = "string", v.UncheckedGet<TfToken>().GetString();
            type = "";
            return std::string();
        };
        Json j;
        j.BeginArray();
        for (const UsdImagingGLRendererSetting& d : vp->engine->GetRendererSettingsList()) {
            if (ViewerOwned(d.key)) continue;
            std::string type, defType;
            const std::string def = text(d.defValue, defType);
            VtValue current = vp->engine->GetRendererSetting(d.key);
            std::string value = current.IsEmpty() ? def : text(current, type);
            if (defType.empty()) continue;  // arrays and other types: not editable here
            j.BeginObject()
                .KV("key", d.key.GetString())
                .KV("name", d.name)
                .KV("type", defType)
                .KV("value", value)
                .KV("default", def)
                .EndObject();
        }
        j.EndArray();
        return j.str();
    });
}

// `type` ("bool", "int", "float", "string") is used for settings the renderer
// doesn't list (they come from the app's config); listed ones keep their type.
char* usdv_viewport_set_renderer_setting(UsdvViewport* vp, const char* key, const char* type, const char* value) {
    return Guard([&] {
        const TfToken k(key ? key : "");
        const std::string v = value ? value : "";
        const std::string t = type ? type : "";
        for (const UsdImagingGLRendererSetting& d : vp->engine->GetRendererSettingsList()) {
            if (d.key != k) continue;
            const VtValue& def = d.defValue;  // set it as the type it was declared with
            VtValue out;
            if (def.IsHolding<bool>()) out = VtValue(v == "1" || v == "true");
            else if (def.IsHolding<int>()) out = VtValue(std::stoi(v));
            else if (def.IsHolding<unsigned int>()) out = VtValue(static_cast<unsigned int>(std::stoul(v)));
            else if (def.IsHolding<int64_t>()) out = VtValue(static_cast<int64_t>(std::stoll(v)));
            else if (def.IsHolding<float>()) out = VtValue(std::stof(v));
            else if (def.IsHolding<double>()) out = VtValue(std::stod(v));
            else if (def.IsHolding<std::string>()) out = VtValue(v);
            else if (def.IsHolding<TfToken>()) out = VtValue(TfToken(v));
            else throw std::runtime_error("can't set " + k.GetString() + ": unsupported type");
            vp->engine->SetRendererSetting(k, out);
            return std::string("{}");
        }
        VtValue out;
        if (t == "bool") out = VtValue(v == "1" || v == "true");
        else if (t == "int") out = VtValue(std::stoi(v));
        else if (t == "float") out = VtValue(std::stof(v));
        else out = VtValue(v);
        vp->engine->SetRendererSetting(k, out);
        return std::string("{}");
    });
}

char* usdv_viewport_set_renderer(UsdvViewport* vp, const char* id) {
    return Guard([&] {
        ScopedCurrent current(vp->gl);
        if (!vp->engine->SetRendererPlugin(TfToken(id ? id : "")))
            throw std::runtime_error(std::string("renderer failed to start: ") + (id ? id : ""));
        vp->engine->SetRendererAov(HdAovTokens->color);
        vp->domeVisible = -1;  // a new render delegate starts with default settings
        return std::string("{}");
    });
}

char* usdv_viewport_set_selection(UsdvViewport* vp, const char* paths) {
    return Guard([&] {
        SdfPathVector selected;
        for (const std::string& p : TfStringSplit(paths ? paths : "", "\n"))
            if (!p.empty()) selected.push_back(SdfPath(p));
        ScopedCurrent current(vp->gl);
        if (selected.empty()) vp->engine->ClearSelected();
        else vp->engine->SetSelected(selected);
        return std::string("{}");
    });
}

char* usdv_viewport_render(UsdvViewport* vp, const UsdvCamera* cam, const UsdvRenderSettings* rs,
                           uint8_t* out_rgba, size_t out_len) {
    return Guard([&] {
        const int w = std::max(rs->width, 1), h = std::max(rs->height, 1);
        if (out_len < size_t(w) * size_t(h) * 4) throw std::runtime_error("pixel buffer too small");
        const auto start = std::chrono::steady_clock::now();

        ScopedCurrent current(vp->gl);
        vp->EnsureTargets(w, h);
        glBindFramebuffer(GL_FRAMEBUFFER, vp->fbo);
        glViewport(0, 0, w, h);
        glClearColor(rs->clear_color[0], rs->clear_color[1], rs->clear_color[2], rs->clear_color[3]);
        glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT | GL_STENCIL_BUFFER_BIT);
        glEnable(GL_DEPTH_TEST);

        GfFrustum frustum = vp->Frustum(*cam, *rs);
        UsdImagingGLEngine& engine = *vp->engine;
        engine.SetRenderBufferSize(GfVec2i(w, h));
        engine.SetRenderViewport(GfVec4d(0, 0, w, h));
        engine.SetCameraState(frustum.ComputeViewMatrix(), frustum.ComputeProjectionMatrix());
        vp->SetLights(*rs);
        engine.Render(vp->stage->GetPseudoRoot(), vp->Params(*rs));

        // Hydra presents into the bound framebuffer; read it back top-down.
        glBindFramebuffer(GL_FRAMEBUFFER, vp->fbo);
        glPixelStorei(GL_PACK_ALIGNMENT, 1);
        vp->scratch.resize(size_t(w) * h * 4);
        glReadPixels(0, 0, w, h, GL_RGBA, GL_UNSIGNED_BYTE, vp->scratch.data());
        glBindFramebuffer(GL_FRAMEBUFFER, 0);
        const size_t row = size_t(w) * 4;
        for (int y = 0; y < h; ++y)
            std::memcpy(out_rgba + size_t(y) * row, vp->scratch.data() + size_t(h - 1 - y) * row, row);

        const double ms = std::chrono::duration<double, std::milli>(
            std::chrono::steady_clock::now() - start).count();
        Json j;
        j.BeginObject()
            .KV("converged", engine.IsConverged())
            .KV("renderer", engine.GetCurrentRendererId().GetString())
            .KV("milliseconds", ms)
            .EndObject();
        return j.str();
    });
}

char* usdv_viewport_pick(UsdvViewport* vp, const UsdvCamera* cam, const UsdvRenderSettings* rs,
                         double x, double y) {
    return Guard([&] {
        const int w = std::max(rs->width, 1), h = std::max(rs->height, 1);
        ScopedCurrent current(vp->gl);
        GfFrustum frustum = vp->Frustum(*cam, *rs);
        // A few pixels around the cursor, in normalized window coordinates.
        const GfVec2d center(2.0 * x / w - 1.0, 1.0 - 2.0 * y / h);
        const GfVec2d size(4.0 / w, 4.0 / h);
        GfFrustum pick = frustum.ComputeNarrowedFrustum(center, size);

        GfVec3d point, normal;
        SdfPath primPath, instancerPath;
        int instanceIndex = -1;
        UsdImagingGLRenderParams params = vp->Params(*rs);
        params.drawMode = UsdImagingGLDrawMode::DRAW_GEOM_ONLY;
        const bool hit = vp->engine->TestIntersection(
            pick.ComputeViewMatrix(), pick.ComputeProjectionMatrix(), vp->stage->GetPseudoRoot(),
            params, &point, &normal, &primPath, &instancerPath, &instanceIndex);

        Json j;
        j.BeginObject().KV("hit", hit);
        if (hit) {
            j.KV("path", primPath.GetString()).KV("instancer", instancerPath.GetString());
            j.Key("point").BeginArray();
            for (int i = 0; i < 3; ++i) j.Value(point[i]);
            j.EndArray();
        }
        j.EndObject();
        return j.str();
    });
}

}  // extern "C"
