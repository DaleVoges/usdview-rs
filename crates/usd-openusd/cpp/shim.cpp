// OpenUSD side of usdview-rs. See shim.h for the contract.

#include "shim.h"
#include "internal.h"
#include "util.h"

#include <pxr/pxr.h>
#include <pxr/base/tf/enum.h>
#include <pxr/base/tf/errorMark.h>
#include <pxr/base/tf/stringUtils.h>
#include <pxr/base/plug/plugin.h>
#include <pxr/base/plug/registry.h>
#include <pxr/base/vt/value.h>
#include <pxr/usd/pcp/errors.h>
#include <pxr/usd/sdf/layer.h>
#include <pxr/usd/sdf/primSpec.h>
#include <pxr/usd/sdf/schema.h>
#include <pxr/usd/usd/attribute.h>
#include <pxr/usd/usd/modelAPI.h>
#include <pxr/usd/usd/prim.h>
#include <pxr/usd/usd/primCompositionQuery.h>
#include <pxr/usd/usd/primRange.h>
#include <pxr/usd/usd/relationship.h>
#include <pxr/usd/usd/resolveInfo.h>
#include <pxr/usd/usd/editContext.h>
#include <pxr/usd/usd/stage.h>
#include <pxr/usd/usdLux/domeLight.h>
#include <pxr/usd/usdLux/tokens.h>
#include <pxr/base/gf/rotation.h>
#include <pxr/usd/usd/variantSets.h>
#include <pxr/usd/usdGeom/bboxCache.h>
#include <pxr/usd/usdGeom/camera.h>
#include <pxr/usd/usdGeom/imageable.h>
#include <pxr/usd/usdGeom/pointInstancer.h>
#include <pxr/usd/usdGeom/gprim.h>
#include <pxr/usd/usdGeom/metrics.h>
#include <pxr/usd/usdGeom/tokens.h>
#include <pxr/usd/usdGeom/xformable.h>

#include <algorithm>
#include <cmath>
#include <limits>
#include <set>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <sstream>
#include <string>
#include <vector>

PXR_NAMESPACE_USING_DIRECTIVE
using namespace usdv;

namespace {


// ---------------------------------------------------------------- helpers

UsdTimeCode Time(int useDefault, double time) {
    return useDefault ? UsdTimeCode::Default() : UsdTimeCode(time);
}

const size_t kMaxArrayToPrint = 2000;

std::string ValueToString(const VtValue& v, size_t maxLen) {
    if (v.IsEmpty()) return "";
    const bool isArray = v.IsArrayValued();
    const size_t n = isArray ? v.GetArraySize() : 0;
    if (maxLen && isArray && n > kMaxArrayToPrint)
        return "[" + std::to_string(n) + " items]";
    std::ostringstream os;
    os << v;
    std::string r = os.str();
    if (maxLen && r.size() > maxLen) {
        r.resize(maxLen);
        r += "...";
        if (isArray) r += " (" + std::to_string(n) + " items)";
    }
    return r;
}

std::string Join(const SdfPathVector& paths, size_t maxLen) {
    std::string r;
    for (const SdfPath& p : paths) {
        if (!r.empty()) r += ", ";
        r += p.GetString();
        if (maxLen && r.size() > maxLen) { r += "..."; break; }
    }
    return r;
}

const char* SpecifierName(SdfSpecifier s) {
    switch (s) {
        case SdfSpecifierDef: return "def";
        case SdfSpecifierOver: return "over";
        case SdfSpecifierClass: return "class";
        default: return "";
    }
}

const char* SourceName(UsdResolveInfoSource s) {
    switch (s) {
        case UsdResolveInfoSourceNone: return "none";
        case UsdResolveInfoSourceFallback: return "fallback";
        case UsdResolveInfoSourceDefault: return "default";
        case UsdResolveInfoSourceTimeSamples: return "timeSamples";
        case UsdResolveInfoSourceValueClips: return "valueClips";
        case UsdResolveInfoSourceSpline: return "spline";
        default: return "";
    }
}

bool Passes(const UsdPrim& p, uint32_t flags) {
    if (p.GetPath() == SdfPath(kViewerPrims)) return false;
    if (!(flags & USDV_SHOW_INACTIVE) && !p.IsActive()) return false;
    if (!(flags & USDV_SHOW_UNDEFINED) && !p.IsDefined()) return false;
    if (!(flags & USDV_SHOW_ABSTRACT) && p.IsAbstract()) return false;
    return true;
}

Usd_PrimFlagsPredicate Predicate(uint32_t flags) {
    return (flags & USDV_SHOW_INSTANCE_PROXIES)
        ? UsdTraverseInstanceProxies(UsdPrimAllPrimsPredicate)
        : Usd_PrimFlagsPredicate(UsdPrimAllPrimsPredicate);
}

bool HasVisibleChild(const UsdPrim& p, uint32_t flags) {
    for (const UsdPrim& c : p.GetFilteredChildren(Predicate(flags)))
        if (Passes(c, flags)) return true;
    return false;
}

std::string Kind(const UsdPrim& p) {
    TfToken kind;
    if (p.IsPseudoRoot()) return "";
    UsdModelAPI(p).GetKind(&kind);
    return kind.GetString();
}

UsdPrim GetPrim(UsdvStage* s, const char* path) {
    SdfPath sdfPath(path ? path : "");
    if (sdfPath.IsEmpty()) throw QueryError(std::string("not a prim path: ") + (path ? path : ""));
    UsdPrim p = s->stage->GetPrimAtPath(sdfPath);
    if (!p) throw QueryError(std::string("no prim at ") + path);
    return p;
}

void WritePrimSummary(Json& j, const UsdPrim& p, uint32_t flags) {
    std::string visibility;
    if (p.IsA<UsdGeomImageable>()) {
        TfToken vis;
        UsdGeomImageable(p).GetVisibilityAttr().Get(&vis, UsdTimeCode::Default());
        visibility = vis.IsEmpty() ? "inherited" : vis.GetString();
    }
    j.BeginObject()
        .KV("path", p.GetPath().GetString())
        .KV("name", p.GetName().GetString())
        .KV("type_name", p.GetTypeName().GetString())
        .KV("kind", Kind(p))
        .KV("active", p.IsActive())
        .KV("defined", p.IsDefined())
        .KV("is_abstract", p.IsAbstract())
        .KV("is_instance", p.IsInstance())
        .KV("is_instance_proxy", p.IsInstanceProxy())
        .KV("has_payload", p.HasAuthoredPayloads())
        .KV("loaded", p.IsLoaded())
        .KV("has_children", HasVisibleChild(p, flags))
        .KV("visibility", visibility)
        .KV("hidden_by_parent", visibility == "inherited" &&
                                    UsdGeomImageable(p).ComputeVisibility(UsdTimeCode::Default()) == UsdGeomTokens->invisible)
        .EndObject();
}

void WriteLayer(Json& j, const SdfLayerHandle& layer, const UsdStageRefPtr& stage) {
    j.BeginObject()
        .KV("identifier", layer->GetIdentifier())
        .KV("real_path", layer->GetRealPath())
        .KV("anonymous", layer->IsAnonymous())
        .KV("dirty", layer->IsDirty())
        .KV("session", layer == stage->GetSessionLayer())
        .KV("muted", stage->IsLayerMuted(layer->GetIdentifier()))
        .EndObject();
}

}  // namespace

// ---------------------------------------------------------------- C ABI

extern "C" {

char* usdv_version(void) {
    char buf[32];
    std::snprintf(buf, sizeof buf, "%d.%02d.%d", PXR_MAJOR_VERSION, PXR_MINOR_VERSION,
                  PXR_PATCH_VERSION);
    return Dup(buf);
}

void usdv_string_free(char* s) { std::free(s); }

char* usdv_register_plugins(const char* paths) {
    return Guard([&] {
        std::vector<std::string> dirs;
        for (const std::string& p : TfStringSplit(paths ? paths : "", ";"))
            if (!p.empty()) dirs.push_back(p);
        Json j;
        j.BeginArray();
        for (const PlugPluginPtr& plugin : PlugRegistry::GetInstance().RegisterPlugins(dirs))
            j.Value(plugin->GetName());
        j.EndArray();
        return j.str();
    });
}

int usdv_setenv(const char* name, const char* value) {
    // USD reads the C runtime's environment (getenv), which SetEnvironmentVariable
    // (Rust's set_var) does not update. Both use the shared UCRT, so this does.
#if defined(_WIN32)
    return _putenv_s(name, value ? value : "") == 0;
#else
    return setenv(name, value ? value : "", 1) == 0;
#endif
}

UsdvStage* usdv_stage_open(const char* path, int load_payloads, char** error) {
    TfErrorMark mark;
    try {
        UsdStageRefPtr stage =
            UsdStage::Open(path, load_payloads ? UsdStage::LoadAll : UsdStage::LoadNone);
        std::string errors = CollectErrors(mark);
        if (!stage) {
            if (error) *error = Dup(errors.empty() ? std::string("could not open ") + path : errors);
            return nullptr;
        }
        return new UsdvStage{stage};
    } catch (const std::exception& e) {
        if (error) *error = Dup(e.what());
    } catch (...) {
        if (error) *error = Dup("unknown C++ exception");
    }
    mark.Clear();
    return nullptr;
}

// A scene: an in-memory root layer whose sublayers are the given files,
// strongest first. Stage metadata (fps, up axis, units) comes from the
// first file that authors it, since USD only reads it from the root layer.
UsdvStage* usdv_stage_open_layers(const char* const* paths, int count, int load_payloads, char** error) {
    TfErrorMark mark;
    try {
        SdfLayerRefPtr root = SdfLayer::CreateAnonymous("scene.usda");
        const SdfPath top = SdfPath::AbsoluteRootPath();
        const TfToken keys[] = {SdfFieldKeys->FramesPerSecond, SdfFieldKeys->TimeCodesPerSecond,
                                UsdGeomTokens->upAxis, UsdGeomTokens->metersPerUnit};
        std::vector<std::string> subs;
        std::vector<SdfLayerRefPtr> held;  // keep them open until the stage holds them
        for (int i = 0; i < count; ++i) {
            SdfLayerRefPtr layer = SdfLayer::FindOrOpen(paths[i]);
            if (!layer) {
                std::string errors = CollectErrors(mark);
                if (error) *error = Dup(std::string("could not open ") + paths[i] + (errors.empty() ? "" : ":\n" + errors));
                return nullptr;
            }
            for (const TfToken& key : keys)
                if (!root->HasField(top, key) && layer->HasField(top, key))
                    root->SetField(top, key, layer->GetField(top, key));
            subs.push_back(paths[i]);
            held.push_back(layer);
        }
        root->SetSubLayerPaths(subs);
        UsdStageRefPtr stage = UsdStage::Open(root, load_payloads ? UsdStage::LoadAll : UsdStage::LoadNone);
        std::string errors = CollectErrors(mark);
        if (!stage) {
            if (error) *error = Dup(errors.empty() ? std::string("could not build the scene") : errors);
            return nullptr;
        }
        return new UsdvStage{stage};
    } catch (const std::exception& e) {
        if (error) *error = Dup(e.what());
    } catch (...) {
        if (error) *error = Dup("unknown C++ exception");
    }
    mark.Clear();
    return nullptr;
}

char* usdv_stage_export_root(UsdvStage* s, const char* path) {
    return Guard([&] {
        if (!s->stage->GetRootLayer()->Export(path))
            throw std::runtime_error(std::string("could not write ") + path);
        return std::string("{}");
    });
}

// The playback range. Shot files often author none (or 0-0) on the file you
// open, and only on the layers they pull in: then use the widest range
// authored on any used layer, else the first and last time samples.
// Layer offsets (retimes) on references are not applied.
static void FindRange(const UsdStageRefPtr& stage, double& start, double& end, std::string& source) {
    start = stage->GetStartTimeCode();
    end = stage->GetEndTimeCode();
    if (end > start) {
        source = "stage";
        return;
    }
    const double inf = std::numeric_limits<double>::infinity();
    double lo = inf, hi = -inf;
    const SdfLayerHandleVector layers = stage->GetUsedLayers();
    for (const SdfLayerHandle& l : layers) {
        if (l->HasStartTimeCode() && l->HasEndTimeCode() && l->GetEndTimeCode() > l->GetStartTimeCode()) {
            lo = std::min(lo, l->GetStartTimeCode());
            hi = std::max(hi, l->GetEndTimeCode());
        }
    }
    if (hi > lo) {
        start = lo, end = hi, source = "layers";
        return;
    }
    for (const SdfLayerHandle& l : layers) {
        const std::set<double> t = l->ListAllTimeSamples();
        if (!t.empty()) {
            lo = std::min(lo, *t.begin());
            hi = std::max(hi, *t.rbegin());
        }
    }
    if (hi > lo) {
        start = std::floor(lo), end = std::ceil(hi), source = "samples";
        return;
    }
    source = "none";
}

void usdv_stage_free(UsdvStage* stage) { delete stage; }

UsdvStage* usdv_stage_share(UsdvStage* stage) { return stage ? new UsdvStage{stage->stage} : nullptr; }

char* usdv_stage_info(UsdvStage* s) {
    return Guard([&] {
        const UsdStageRefPtr& stage = s->stage;
        const SdfLayerHandle root = stage->GetRootLayer();
        double start = 0, end = 0;
        std::string range_source;
        FindRange(stage, start, end, range_source);
        Json j;
        j.BeginObject()
            .KV("root_layer", root->GetIdentifier())
            .KV("default_prim", root->GetDefaultPrim().GetString())
            .KV("start_time", start)
            .KV("end_time", end)
            .KV("range_source", range_source)
            .KV("time_codes_per_second", stage->GetTimeCodesPerSecond())
            .KV("frames_per_second", stage->GetFramesPerSecond())
            .KV("up_axis", UsdGeomGetStageUpAxis(stage).GetString())
            .KV("meters_per_unit", UsdGeomGetStageMetersPerUnit(stage))
            .KV("documentation", root->GetDocumentation());
        j.Key("composition_errors").BeginArray();
        for (const PcpErrorBasePtr& e : stage->GetCompositionErrors()) j.Value(e->ToString());
        j.EndArray().EndObject();
        return j.str();
    });
}

char* usdv_stage_reload(UsdvStage* s) {
    return Guard([&] {
        // A scene's root is in memory: reloading it would empty it. Reload
        // the files it pulls in instead.
        if (s->stage->GetRootLayer()->IsAnonymous()) {
            std::set<SdfLayerHandle> files;
            for (const SdfLayerHandle& l : s->stage->GetUsedLayers())
                if (!l->IsAnonymous()) files.insert(l);
            SdfLayer::ReloadLayers(files);
        } else {
            s->stage->Reload();
        }
        return std::string("{}");
    });
}

char* usdv_children(UsdvStage* s, const char* path, uint32_t flags) {
    return Guard([&] {
        UsdPrim parent = GetPrim(s, path);
        Json j;
        j.BeginArray();
        for (const UsdPrim& c : parent.GetFilteredChildren(Predicate(flags)))
            if (Passes(c, flags)) WritePrimSummary(j, c, flags);
        j.EndArray();
        return j.str();
    });
}

char* usdv_prim(UsdvStage* s, const char* path, int use_default_time, double time) {
    return Guard([&] {
        UsdPrim p = GetPrim(s, path);
        const UsdTimeCode t = Time(use_default_time, time);
        const size_t kMaxLen = 400;

        Json j;
        j.BeginObject()
            .KV("path", p.GetPath().GetString())
            .KV("type_name", p.GetTypeName().GetString())
            .KV("specifier", SpecifierName(p.GetSpecifier()))
            .KV("kind", Kind(p))
            .KV("active", p.IsActive())
            .KV("instanceable", p.IsInstanceable())
            .KV("is_instance", p.IsInstance())
            .KV("prototype", p.IsInstance() ? p.GetPrototype().GetPath().GetString() : "")
            .KV("has_payload", p.HasAuthoredPayloads())
            .KV("loaded", p.IsLoaded());

        j.Key("applied_schemas").BeginArray();
        for (const TfToken& name : p.GetAppliedSchemas()) j.Value(name.GetString());
        j.EndArray();

        j.Key("properties").BeginArray();
        for (const UsdProperty& prop : p.GetProperties()) {
            j.BeginObject().KV("name", prop.GetName().GetString()).KV("custom", prop.IsCustom());
            if (UsdAttribute a = prop.As<UsdAttribute>()) {
                VtValue v;
                a.Get(&v, t);
                SdfPathVector connections;
                a.GetConnections(&connections);
                j.KV("kind", "attribute")
                    .KV("type_name", a.GetTypeName().GetAsToken().GetString())
                    .KV("value", ValueToString(v, kMaxLen))
                    .KV("source", SourceName(a.GetResolveInfo(t).GetSource()))
                    .KV("num_time_samples", a.GetNumTimeSamples())
                    .KV("authored", a.HasAuthoredValue());
                j.Key("targets").BeginArray();
                for (const SdfPath& c : connections) j.Value(c.GetString());
                j.EndArray();
            } else if (UsdRelationship r = prop.As<UsdRelationship>()) {
                SdfPathVector targets;
                r.GetTargets(&targets);
                j.KV("kind", "relationship")
                    .KV("type_name", "rel")
                    .KV("value", Join(targets, kMaxLen))
                    .KV("source", r.HasAuthoredTargets() ? "default" : "none")
                    .KV("num_time_samples", size_t(0))
                    .KV("authored", r.HasAuthoredTargets());
                j.Key("targets").BeginArray();
                for (const SdfPath& c : targets) j.Value(c.GetString());
                j.EndArray();
            }
            j.EndObject();
        }
        j.EndArray();

        j.Key("metadata").BeginArray();
        for (const auto& [key, value] : p.GetAllMetadata())
            j.BeginObject().KV("name", key.GetString()).KV("value", ValueToString(value, 4000)).EndObject();
        j.EndArray();

        j.Key("variant_sets").BeginArray();
        UsdVariantSets sets = p.GetVariantSets();
        for (const std::string& name : sets.GetNames()) {
            UsdVariantSet set = sets.GetVariantSet(name);
            j.BeginObject().KV("name", name).KV("selection", set.GetVariantSelection());
            j.Key("variants").BeginArray();
            for (const std::string& v : set.GetVariantNames()) j.Value(v);
            j.EndArray().EndObject();
        }
        j.EndArray();

        j.Key("prim_stack").BeginArray();
        for (const SdfPrimSpecHandle& spec : p.GetPrimStack()) {
            j.BeginObject()
                .KV("layer", spec->GetLayer()->GetIdentifier())
                .KV("path", spec->GetPath().GetString())
                .KV("specifier", SpecifierName(spec->GetSpecifier()))
                .EndObject();
        }
        j.EndArray();

        j.Key("arcs").BeginArray();
        if (!p.IsPseudoRoot()) {
            UsdPrimCompositionQuery query(p);
            for (const UsdPrimCompositionQueryArc& arc : query.GetCompositionArcs()) {
                SdfLayerHandle target = arc.GetTargetLayer();
                SdfLayerHandle intro = arc.GetIntroducingLayer();
                j.BeginObject()
                    .KV("arc_type", TfEnum::GetDisplayName(TfEnum(arc.GetArcType())))
                    .KV("target_layer", target ? target->GetIdentifier() : std::string())
                    .KV("target_path", arc.GetTargetPrimPath().GetString())
                    .KV("introducing_layer", intro ? intro->GetIdentifier() : std::string())
                    .KV("introducing_path", arc.GetIntroducingPrimPath().GetString())
                    .KV("has_specs", arc.HasSpecs())
                    .KV("is_implicit", arc.IsImplicit())
                    .KV("is_ancestral", arc.IsAncestral())
                    .EndObject();
            }
        }
        j.EndArray();

        j.Key("computed").BeginArray();
        if (p.IsA<UsdGeomXformable>()) {
            GfMatrix4d m = UsdGeomXformable(p).ComputeLocalToWorldTransform(t);
            j.BeginObject().KV("name", "Local to world transform").KV("value", ValueToString(VtValue(m), 0)).EndObject();
        }
        if (p.IsA<UsdGeomImageable>()) {
            UsdGeomBBoxCache cache(t, {UsdGeomTokens->default_, UsdGeomTokens->render}, true);
            GfRange3d r = cache.ComputeWorldBound(p).ComputeAlignedRange();
            j.BeginObject().KV("name", "World bounds (default, render)").KV("value", ValueToString(VtValue(r), 0)).EndObject();
            TfToken purpose = UsdGeomImageable(p).ComputePurpose();
            j.BeginObject().KV("name", "Computed purpose").KV("value", purpose.GetString()).EndObject();
            TfToken vis = UsdGeomImageable(p).ComputeVisibility(t);
            j.BeginObject().KV("name", "Computed visibility").KV("value", vis.GetString()).EndObject();
        }
        j.EndArray();

        j.EndObject();
        return j.str();
    });
}

char* usdv_property_value(UsdvStage* s, const char* prim, const char* property,
                          int use_default_time, double time) {
    return Guard([&] {
        UsdPrim p = GetPrim(s, prim);
        UsdProperty prop = p.GetProperty(TfToken(property ? property : ""));
        if (!prop) throw QueryError(std::string("no property ") + (property ? property : ""));
        std::string value;
        if (UsdAttribute a = prop.As<UsdAttribute>()) {
            VtValue v;
            a.Get(&v, Time(use_default_time, time));
            value = ValueToString(v, 0);
        } else if (UsdRelationship r = prop.As<UsdRelationship>()) {
            SdfPathVector targets;
            r.GetTargets(&targets);
            for (const SdfPath& t : targets) value += t.GetString() + "\n";
        }
        Json j;
        j.BeginObject().KV("value", value).EndObject();
        return j.str();
    });
}

char* usdv_find(UsdvStage* s, const char* pattern, uint32_t flags, uint32_t limit) {
    return Guard([&] {
        const std::string needle = TfStringToLower(pattern ? pattern : "");
        Json j;
        j.BeginArray();
        uint32_t found = 0;
        UsdPrimRange range(s->stage->GetPseudoRoot(), Predicate(flags));
        for (auto it = range.begin(); it != range.end(); ++it) {
            const UsdPrim& p = *it;
            if (p.IsPseudoRoot()) continue;
            if (!Passes(p, flags)) { it.PruneChildren(); continue; }
            if (TfStringToLower(p.GetName().GetString()).find(needle) != std::string::npos) {
                j.Value(p.GetPath().GetString());
                if (++found >= limit) break;
            }
        }
        j.EndArray();
        return j.str();
    });
}

char* usdv_layers(UsdvStage* s) {
    return Guard([&] {
        Json j;
        j.BeginObject().Key("stack").BeginArray();
        for (const SdfLayerHandle& l : s->stage->GetLayerStack(true)) WriteLayer(j, l, s->stage);
        j.EndArray().Key("used").BeginArray();
        for (const SdfLayerHandle& l : s->stage->GetUsedLayers(true)) WriteLayer(j, l, s->stage);
        j.EndArray().EndObject();
        return j.str();
    });
}

char* usdv_bounds(UsdvStage* s, const char* path, int use_default_time, double time) {
    return Guard([&] {
        UsdPrim p = GetPrim(s, path);
        // No extentsHint: published assets carry one from the rest pose, which
        // is wrong once the asset is animated in a shot.
        UsdGeomBBoxCache cache(Time(use_default_time, time),
                               {UsdGeomTokens->default_, UsdGeomTokens->render, UsdGeomTokens->proxy},
                               false);
        GfRange3d r = cache.ComputeWorldBound(p).ComputeAlignedRange();
        Json j;
        j.BeginObject().KV("empty", r.IsEmpty());
        if (!r.IsEmpty()) {
            j.Key("min").BeginArray();
            for (int i = 0; i < 3; ++i) j.Value(r.GetMin()[i]);
            j.EndArray().Key("max").BeginArray();
            for (int i = 0; i < 3; ++i) j.Value(r.GetMax()[i]);
            j.EndArray();
        }
        j.EndObject();
        return j.str();
    });
}

char* usdv_has_purpose(UsdvStage* s, const char* purpose) {
    return Guard([&] {
        const TfToken wanted(purpose ? purpose : "");
        bool found = false;
        TfToken value;
        // Instance proxies too: published assets are often instanced in sets.
        // Only counts with geometry under it: assets often have an empty
        // proxy scope.
        const auto pred = UsdTraverseInstanceProxies(UsdPrimDefaultPredicate);
        UsdPrimRange range = s->stage->Traverse(pred);
        for (auto it = range.begin(); it != range.end() && !found; ++it) {
            const UsdAttribute a = UsdGeomImageable(*it).GetPurposeAttr();
            if (!a || !a.HasAuthoredValue() || !a.Get(&value) || value != wanted) continue;
            for (const UsdPrim& d : UsdPrimRange(*it, pred)) {
                if (d.IsA<UsdGeomGprim>() || d.IsA<UsdGeomPointInstancer>()) {
                    found = true;
                    break;
                }
            }
            it.PruneChildren();
        }
        Json j;
        j.BeginObject().KV("found", found).EndObject();
        return j.str();
    });
}

char* usdv_cameras(UsdvStage* s) {
    return Guard([&] {
        Json j;
        j.BeginArray();
        for (const UsdPrim& p : s->stage->Traverse(UsdTraverseInstanceProxies(UsdPrimDefaultPredicate)))
            if (p.IsA<UsdGeomCamera>()) j.Value(p.GetPath().GetString());
        j.EndArray();
        return j.str();
    });
}

// Hide / show and deactivate / activate are viewing edits: they go in the
// session layer, which is never saved, so the files are untouched.
static bool ClearSessionOpinion(const UsdStageRefPtr& stage, const SdfPath& path, const TfToken& field,
                                const TfToken& attr = TfToken()) {
    SdfLayerHandle session = stage->GetSessionLayer();
    SdfPath spec = attr.IsEmpty() ? path : path.AppendProperty(attr);
    if (!session->HasField(spec, field)) return false;
    session->EraseField(spec, field);
    return true;
}

char* usdv_set_visibility(UsdvStage* s, const char* path, int visible) {
    return Guard([&] {
        UsdPrim p = GetPrim(s, path);
        if (!p.IsA<UsdGeomImageable>()) throw QueryError(std::string(path) + " has no visibility");
        UsdGeomImageable img(p);
        UsdEditContext session(s->stage, s->stage->GetSessionLayer());
        if (visible) {
            ClearSessionOpinion(s->stage, p.GetPath(), SdfFieldKeys->Default, UsdGeomTokens->visibility);
            TfToken now;
            img.GetVisibilityAttr().Get(&now, UsdTimeCode::Default());
            if (now == UsdGeomTokens->invisible)  // hidden in the file itself
                img.GetVisibilityAttr().Set(UsdGeomTokens->inherited);
        } else {
            img.GetVisibilityAttr().Set(UsdGeomTokens->invisible);
        }
        return std::string("{}");
    });
}

char* usdv_set_active(UsdvStage* s, const char* path, int active) {
    return Guard([&] {
        UsdPrim p = GetPrim(s, path);
        UsdEditContext session(s->stage, s->stage->GetSessionLayer());
        if (active) {
            ClearSessionOpinion(s->stage, p.GetPath(), SdfFieldKeys->Active);
            if (!s->stage->GetPrimAtPath(p.GetPath()).IsActive())  // deactivated in the file
                s->stage->GetPrimAtPath(p.GetPath()).SetActive(true);
        } else {
            p.SetActive(false);
        }
        return std::string("{}");
    });
}

char* usdv_clear_session(UsdvStage* s) {
    return Guard([&] {
        // Everything but the viewer's own prims (its dome light).
        SdfLayerHandle session = s->stage->GetSessionLayer();
        SdfChangeBlock block;
        for (const SdfPrimSpecHandle& root : session->GetRootPrims())
            if (root->GetPath() != SdfPath(kViewerPrims)) session->RemoveRootPrim(root);
        session->ClearDefaultPrim();
        return std::string("{}");
    });
}

// The viewer's dome light as a real UsdLux prim in the session layer.
// Renderers such as Arnold ignore the HDRI and background of Hydra's
// built-in dome light, but honour a DomeLight prim. Storm keeps the built-in
// one, so this is only called for other renderers (enabled = 0 hides it).
char* usdv_set_viewer_dome(UsdvStage* s, int enabled, const char* texture, float intensity, float rotation,
                           int camera_visible) {
    return Guard([&] {
        const UsdStageRefPtr& stage = s->stage;
        const SdfPath path = SdfPath(kViewerPrims).AppendChild(TfToken("domeLight"));
        UsdEditContext session(stage, stage->GetSessionLayer());
        if (!enabled) {
            if (UsdPrim p = stage->GetPrimAtPath(path)) UsdGeomImageable(p).MakeInvisible();
            return std::string("{}");
        }
        std::string file = texture ? texture : "";
        if (file.empty()) file = DefaultDomeTexture();
        // Latlong images are Y-up; turn the dome for Z-up stages.
        const bool zUp = UsdGeomGetStageUpAxis(stage) == UsdGeomTokens->z;
        GfMatrix4d xf(1.0);
        if (zUp) xf.SetRotate(GfRotation(GfVec3d::XAxis(), 90.0));
        xf = xf * GfMatrix4d().SetRotate(GfRotation(zUp ? GfVec3d::ZAxis() : GfVec3d::YAxis(), rotation));

        UsdLuxDomeLight dome = UsdLuxDomeLight::Define(stage, path);
        dome.CreateTextureFileAttr().Set(SdfAssetPath(file));
        dome.CreateTextureFormatAttr().Set(UsdLuxTokens->latlong);
        dome.CreateIntensityAttr().Set(intensity);
        dome.MakeMatrixXform().Set(xf);
        dome.GetVisibilityAttr().Set(UsdGeomTokens->inherited);
        // Whether the HDRI is the background: Arnold reads its skydome's camera
        // visibility from this primvar (inputs:arnold:camera has no effect);
        // Karma uses the domeLightCameraVisibility render setting instead.
        dome.GetPrim()
            .CreateAttribute(TfToken("primvars:arnold:camera"), SdfValueTypeNames->Float)
            .Set(camera_visible ? 1.0f : 0.0f);
        return std::string("{}");
    });
}

char* usdv_load(UsdvStage* s, const char* path, int load) {
    return Guard([&] {
        SdfPath p(path ? path : "");
        if (load) s->stage->Load(p);
        else s->stage->Unload(p);
        return std::string("{}");
    });
}

}  // extern "C"
