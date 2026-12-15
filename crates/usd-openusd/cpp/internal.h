// Shared between the shim's translation units. Not part of the C ABI.
#pragma once

#include <pxr/pxr.h>
#include <pxr/usd/usd/stage.h>

#include <string>

// The viewer's own prims (its dome light) live here, in the session layer,
// and are left out of the prim tree and search.
inline const char* const kViewerPrims = "/__usdviewrs";

// The default dome image (see viewport.cpp).
std::string DefaultDomeTexture();

struct UsdvStage {
    PXR_NS::UsdStageRefPtr stage;
};
