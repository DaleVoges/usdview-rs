# usdview-rs

A USD stage viewer written in Rust, modelled on Pixar's usdview. It browses
the prim tree and properties, and shows the stage through any Hydra render
delegate: Storm, Arnold, Karma, or others you configure. It's built for big
production scenes: opening, framing and texture loading run off the UI thread,
so the window stays responsive.

Runs on Windows and Linux (x64). On Linux it has Storm for now; see [Linux](#linux).

## Run

```powershell
.\run.ps1 asset.usd
.\run.ps1 shot.usd --unloaded --select /shot/chars
.\run.ps1 chair.usd --viewer --renderer Arnold --title "Chair"
.\run.ps1 cam.usd animation.usd set.usd   # a scene, strongest first
```

| Flag | What |
|---|---|
| `--viewer` | Viewport only, no tree or inspector (View menu brings them back). For quick looks and for embedding in other apps. |
| `--renderer <id or name>` | Start with a renderer, e.g. `Arnold`, `"Karma XPU"`, `HdStormRendererPlugin` |
| `--camera <prim path>` | Look through a scene camera |
| `--select <prim path>` | Select (and reveal) a prim |
| `--unloaded` | Don't load payloads |
| `--usd houdini\|bundled` | Which USD build to run on (see [Which USD it runs on](#which-usd-it-runs-on)) |
| `--renderers <file>` | Renderer config to use instead of the default lookup |
| `--title <text>` | Window title |

`usdview-rs.exe` is a small launcher. It puts the USD libraries on `PATH`,
then runs the viewer itself (`usdview-rs-app.exe`) from the same folder, so
ship the two together. `USDVIEW_RS_USD_PATH` (folders separated by `;`) points
it at another copy of the libraries. The viewer logs to `%TEMP%\usdview-rs.log`.

## Build

Needs Rust and the Visual Studio 2022 C++ build tools. It builds against one
OpenUSD install, and the build and the run must use the same one:

- **Houdini's USD** (default): `HFS` picks the Houdini install (default
  22.0.508, Python 3.13).
- **A stock OpenUSD build**: set `USD_ROOT` to it (`include/`, `lib/`, `usd_*`
  libraries), plus `PYTHON_ROOT` if that build has Python. This is the build
  that runs on machines without Houdini.

### Without Houdini: your own OpenUSD

1. **Build OpenUSD 26.05** (once, about 30 minutes; the version Houdini 22 ships):
   ```powershell
   git clone --depth 1 --branch v26.05 https://github.com/PixarAnimationStudios/OpenUSD C:\dev\usd\src26
   cmd /c "\"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat\" && python C:\dev\usd\src26\build_scripts\build_usd.py --no-python --no-tests --no-examples --no-tutorials --no-docs --materialx --opencolorio --src C:\dev\usd\deps26 --build C:\dev\usd\build26 C:\dev\usd\26.05"
   ```
2. **Build Arnold's Hydra plugin** (arnold-usd, tag `Arnold-7.5.3.0`) against
   it and your Arnold SDK. HtoA's plugin can't be used here, because it is
   linked to Houdini's USD.
   ```powershell
   git clone --depth 1 --branch Arnold-7.5.3.0 https://github.com/Autodesk/arnold-usd C:\dev\usd\arnold-usd
   cmake -S C:\dev\usd\arnold-usd -B C:\dev\usd\arnold-usd-build-26 -G "Visual Studio 17 2022" -A x64 -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DCMAKE_PREFIX_PATH=C:/dev/usd/26.05 -DOpenSubdiv_DIR=C:/dev/usd/26.05/lib/cmake/OpenSubdiv -DMaterialX_DIR=C:/dev/usd/26.05/lib/cmake/MaterialX -DARNOLD_LOCATION=<Arnold SDK> -DUSD_LOCATION=C:/dev/usd/26.05 -DTBB_LOCATION=C:/dev/usd/26.05 -DBUILD_SCHEMAS=OFF -DBUILD_PROCEDURAL=OFF -DBUILD_USD_IMAGING_PLUGIN=OFF -DBUILD_RENDER_DELEGATE=ON -DBUILD_NDR_PLUGIN=ON -DCMAKE_INSTALL_PREFIX=C:/dev/usd/arnold-usd-install-26
   cmake --build C:\dev\usd\arnold-usd-build-26 --config Release --parallel --target install
   ```
3. **Package:** `.\package.ps1` builds into `target-usd\` (the Houdini build in
   `target\` is untouched) and fills `dist\usdview-rs\`. That folder holds the
   exes, a `usd\` folder, `arnold-usd\`, `resources\` and a `renderers.json`, and
   runs from anywhere: copy it to a share and double-click `usdview-rs.exe`.
   Arnold still needs its SDK (`ARNOLD_SDK`) and a licence.

## Linux

The Linux build is made by GitHub Actions (`.github/workflows/linux.yml`) on
every push: it builds OpenUSD 26.05 (cached), the viewer, renders
`testdata/shapes.usda` in Storm with no display (Mesa, EGL), runs the window
under Xvfb, and uploads `usdview-rs-linux-x64.tar.gz`. Tagged releases get the
tarball attached.

```bash
tar xzf usdview-rs-linux-x64.tar.gz
usdview-rs/usdview-rs asset.usd
```

The package carries OpenUSD in `usd/`, found through the app's rpath, so it
needs no environment. Building it yourself: install OpenUSD as in step 1 above
(`build_usd.py` works the same on Linux), then
`USD_ROOT=/path/to/openusd ./package.sh`. The system needs OpenGL 4.5 (Mesa
or a GPU driver), and X11 or Wayland.

Differences from Windows:
- Only Storm so far. Arnold needs arnold-usd built for Linux, and Karma a
  Linux Houdini (`HFS`, default `/opt/hfs22.0.508`); the code supports both
  but neither has been tried.
- Settings live in `~/.config/usdview-rs/`; the log is `/tmp/usdview-rs.log`.
- The viewport renders through EGL, so it also works on machines without a
  display (thumbnails, render farms).

## Which USD it runs on

The package holds the viewer twice: built on the bundled OpenUSD
(`usdview-rs-app.exe`) and on Houdini's (`usdview-rs-app-houdini.exe`).
`usdview-rs.exe` starts the Houdini one when it finds a Houdini whose USD
matches the one that build was made for (checked against its headers). `HFS`
from the environment or from `usdview-rs config` is where it looks. On
Houdini's USD you get Karma, and Arnold through HtoA. Otherwise, or with
`--usd bundled` or `usdview-rs config set USD=bundled`, it runs on the bundled
OpenUSD. Picking Karma there restarts the viewer on Houdini's USD.

## Renderers

Storm is always there. Other Hydra delegates come from `config/renderers.json`
(or `$USDVIEW_RS_RENDERERS`, or `renderers.json` next to the exe). Each entry
names plugin folders, folders to add to `PATH` for the plugin's DLLs, and
environment variables. `${NAME}` and `%NAME%` expand from the environment
first, then from the file's `vars`. Entries whose folders don't exist are
skipped. An entry says which USD it needs (`"usd": "houdini"` / `"bundled"`);
the other build's renderers show in the menu as "(restarts)".

A delegate must be built against the same OpenUSD as the app: HtoA's hdArnold
for Houdini's USD, or arnold-usd built as above for a stock OpenUSD.

**File > Settings** (Ctrl+,) edits all this: named install folders (`HFS`,
`HTOA_ROOT`, `ARNOLD_SDK`...) and, for each renderer, its plugin folders, DLL
folders and environment variables. Each path shows whether it was found. "Add"
starts from a template for Arnold (arnold-usd or HtoA), Karma or another
renderer. Settings are saved per user to `%APPDATA%\usdview-rs\renderers.json`,
which wins over the shared one next to the exe. Plugins only register at start,
so "Save and restart" reopens the viewer on the same files.

The same install folders can be set from a console:

```powershell
usdview-rs config                                   # list them, found / MISSING
usdview-rs config set HFS="C:/Program Files/Side Effects Software/Houdini 22.0.508"
usdview-rs config set ARNOLD_SDK=D:/Arnold-7.5.3.0
usdview-rs config unset HTOA_ROOT
usdview-rs config path
```

Environment variables of the same names still work and win over the config.

Headless render, also usable for thumbnails:

```powershell
cargo run --release -p usd-openusd --example render -- file.usd out.png [renderer-id] [max-passes]
```

## Features

**Browsing**
- Open with Ctrl+O, drag and drop or the command line. Reload with Ctrl+R / F5. Open without payloads.
- Prim tree: lazy loading, type/kind/visibility columns, styling for inactive /
  over / class / instance prims, payload markers. Shift-click or the context
  menu expands everything below a prim. Show menu filters.
- Find prims by name (Ctrl+F).
- Properties at the current frame or at default time, with their value source,
  time sample counts and a full value pane. Relationship targets and
  connections are clickable.
- Prim header: kind, API schemas, instancing, payload state, variant
  selections, and the computed world transform, bounds, purpose and visibility.
- Metadata, composition (prim stack and arcs), the layer stack and every used layer.

**Viewport**
- Hydra (`UsdImagingGLEngine`) with switchable delegates.
- Orbit camera: drag to tumble, middle-drag to pan, right-drag or wheel to
  dolly. F frames the selection, A frames everything. Scene cameras are in the
  camera menu.
- Click to select (highlighted in the tree and, in Storm, the viewport).
- Draw modes, complexity, and proxy / render / guide purposes. Files open on
  proxy geometry, like usdview, or on render when nothing has proxy geometry.
- Progressive renderers refine in place. A heads-up display shows the
  renderer, size and time.
- Timeline: start/end, scrub, step and play, frame field, fps. Space plays and
  stops; Left/Right step one frame. When a shot file sets no frame range, the
  range comes from its layers, or else from the first and last keys.
- Render settings menu: the running renderer's own settings as it lists them
  (Arnold: AA samples, ray depths, GPU...), kept per renderer for the session.

**Lights**
- Dome light (on by default) with the bundled HDRI in `resources/`, or your
  own `.hdr/.exr/.tx`, with intensity, rotation and "show as background". A
  camera light, and the scene's lights.
- Arnold and Karma ignore the HDRI on Hydra's built-in dome light, so for them
  the dome is written as a real `UsdLuxDomeLight` in the session layer, hidden
  from the tree.

**Colour**
- Display > Colour picks the display transform: any display and view of an
  OpenColorIO config (e.g. ACES 1.0 - SDR Video), plain sRGB, or raw linear.
- The config is the `color` section of `renderers.json`, edited under Colour in
  File > Settings. It's also set as `OCIO` for the whole process, so renderers
  read textures in the same colour spaces. Changing the config needs a
  restart; display and view change live.
- OCIO needs an OpenUSD built with OpenColorIO (`--opencolorio` above; Houdini's has it).

**Scenes and view edits**
- Drop USD files on an open stage and choose **Add on top**, **Add
  underneath** or **Open instead**. The scene is an in-memory root layer with
  the files as sublayers. The **Scene layers** window reorders and removes
  them, and **Save scene as** writes a `.usda` that sublayers the files.
- Hide and show prims (the eye column, or H), unload payloads, or deactivate
  any prim to drop it and free its memory. These are edits in the session
  layer: the files are never touched. View > Reset undoes them.
- The View menu switches each bar and panel on or off. **F11** hides them all.

## Viewer mode

`--viewer` opens with no bars at all. **Right-click** the view for renderer,
shading, camera, complexity, lights, render settings, display, framing and a
Show menu for the bars. F11 brings the whole app back and maximizes the window.

An animated stage (a shot) opens with the timeline showing, through its camera
(the first with "cam" in its name, else the first camera), ready to scrub.
`--camera` overrides it, and F11 comes back to this. Still assets open on the
free, framed view.

**Embedding:** a host app can make the viewer's window a child of one of its
own. The viewer then exits when that window is destroyed, so a host that
closes or crashes doesn't leave invisible viewers holding video memory.

## Big scenes

The time on large sets goes to composing layers, working out the scene bounds
(done while the file opens, not on the UI thread) and reading textures. In
Storm, the first frame of a scene is drawn **without materials** (a few
seconds after opening) with "Loading textures..." showing, and the textured
frame follows.

`USDVIEW_RS_BACKGROUND_TEXTURES=1` keeps the untextured view interactive while
a second Storm viewport loads textures on another thread, then hands over. It
needs room for the scene twice on the GPU, so it's off by default.

## Known issues

- **Karma needs a free licence.** Without one, Karma ends the whole process.
  So before switching to Karma, the viewer tries it in a child process; if that
  fails, it stays on the current renderer and shows Karma's message. With a
  single-seat licence held by an open Houdini, Karma XPU runs without the dome
  light, which is what needs the licence, and says so.
- **Karma CPU** is hidden from the renderer menu (`hide` in `renderers.json`):
  outside Houdini it can't find its VEX default shader and crashes.
- **No viewport denoise for Arnold:** its Hydra plugin lists no denoise setting.
  Karma has OptiX denoise.
- Storm shows Arnold-only materials (`arnold:surface`) grey; Arnold renders
  them with their textures.
- Only Storm draws the selection highlight.

## Layout

| Crate | What |
|---|---|
| `crates/usd-core` | Backend-neutral `StageBackend` / `Stage` traits and data types. The app only sees these. |
| `crates/usd-openusd` | Backend over OpenUSD: a C ABI shim (`cpp/shim.cpp`) returning JSON. |
| `crates/usd-openusd/cpp/viewport.cpp` | Off-screen Hydra viewport: its own hidden GL context, renders to an FBO, returns RGBA pixels. Not tied to any UI toolkit. |
| `crates/app` | The egui app (`usdview-rs-app.exe`): prim tree, inspector, viewport, timeline. Stages open on a background thread; a render thread owns the viewport (`render_worker.rs`). |
| `crates/launcher` | `usdview-rs.exe`: picks the build, sets `PATH` and starts the app (no USD dependency). |

To use another USD implementation, write a crate that implements
`usd_core::StageBackend` and construct it in `App::new`.

```powershell
cargo run -p usd-openusd --example inspect -- file.usd /prim/path   # headless check of the backend
```

## Next

- Linux: Arnold and Karma, and a test on a Linux desktop with a GPU.
- Karma through `husk` out of process (would bring Karma CPU back).
- Cycles: needs Cycles built from source with its Hydra delegate (hdCycles)
  against the same OpenUSD. It only understands UsdPreviewSurface / MaterialX
  shading.
- A Python module over `usd-openusd`, so a Qt app can draw the viewport's
  pixels into its own widget.

## Licence

Apache License 2.0: see [LICENSE](LICENSE).
