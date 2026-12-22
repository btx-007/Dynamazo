# Tuning and decisions

Where the code differs from the first design, or a constant was chosen by looking at real photos.

## RAW files
- **Own unpacking of Panasonic RW2 pixels** (`dynamazo-raw/src/rw2.rs`). `rawler` 0.8.0 reads one byte from the wrong
  16 KB block where a packet wraps around, which damages 2500 to 4000 pixels per photo (blue and black dots). Our
  result is used only if at most 0.2 % of the pixels differ from `rawler`'s.
- **Defective pixels** are stored as 0 by the camera and are filled in from neighbours of the same colour.
- **Demosaic limit:** estimated colours stay between half the lowest and twice the highest neighbour of that colour.
  Without it, edges beside very bright spots turn black or coloured.
- Pixels that touched the sensor's limit fade to white, because their colour ratios are meaningless.
- No lens corrections: wide-angle photos show the lens's natural distortion and darker corners.

## Merge
- **Measured exposure:** the brightness ratio between photos is measured and replaces the camera's value when they differ
  by at most 0.35 EV. On 16 real series the two differed by up to about 0.1 EV.
- **Photos that do not match the view are left out** with a message, instead of being blended in as they are.
- **No aperture in the file** (manual lenses): accepted when it is missing in the whole series.
- Photo data comes from the files through `kamadak-exif` in `dynamazo-merge`; the shared crates are unchanged.

- **Open:** now and then a single coloured dot of about 2 px remains in a smooth, bright sky. Searching for weak pixels
  in single photos is no cure: it mostly finds real details such as grass tips against the sky.

## Alignment
- The coarse step finds shift and rotation; `refine.rs` then fits eight values (shift, rotation, tilt) at up to 2600 px and
  reaches about a third of a pixel. It is kept only if the photos then agree at least as well as before.
- A result within 0.12 px of a whole-pixel shift is rounded to it, so tripod series are never softened by resampling.
- Things at very different distances cannot all line up when the camera itself moved; ghost removal hides part of that.

## Ghosts
- The limit is the larger of 0.25 EV and 2.5 times the normal difference at that brightness, **measured from the series**
  instead of a fixed noise formula. Certainty is reached at twice the limit. A lower strength raises the limit.
- Each pixel is compared with the range of its neighbours, which forgives tiny shifts of edges.
- The reference decides; where it is clipped, the nearest darker photo that fits takes over.
- The mask is widened by 12 px with a soft rim; 6 px left thin outlines around moving leaves.
- Nearly clipped pixels are judged too, but only for being too bright.

## Developed photos (JPEG)
- The camera's tone curve is measured from the series when it spans at least 1 EV (the first design said 2; series with
  2.6 EV in total worked well). It is described as a smooth deviation from sRGB with 64 points.
- When RAW and JPEG of the same shot are given, only the RAW is used.

## Tone mapping
- **Two kinds of input.** Scene light (RAW, merges) gets automatic brightness and a display curve; a finished photo
  (JPEG/TIFF opened alone) keeps its tones unless a setting changes them. The plan's "unchanged" rule applies to the second.
- **Brightness:** the scene's average moves 65 % of the way to middle grey, so dusk stays darker than noon.
- **Range** that fits: 6.2 EV of base (the plan said 7.5; skies turned white too early).
- **Display curve** for scene light: contrast 1.3 at middle grey (up to 1.55 for low-contrast scenes so that white is
  reached); the brightest base tone gets at least 80 % of white, the rest is left for small highlights.
- **Tonality sliders and Drama work on the base**, inside the compression curve, not on the finished picture. That keeps
  local detail. The curve is checked to rise everywhere, so tones never swap places.
- **Depth** also strengthens large structures (Off weakens them), otherwise it barely showed on pictures that fit anyway.
- **Tone Compression** also works on pictures that fit: +100 compresses by a further 30 %, -100 expands by 15 %.
- Method tables were widened after contact sheets on three series; the plan's values were hard to tell apart.
- Colour follows contrast with exponent 0.4 (plan: 0.6) and starts 10 % stronger for scene light.
- Extra detail is soft-limited at 0.5 EV and fades out in the deepest shadows to keep noise down.

## Merge window and Find series
- **Find series** groups photos taken one after another: at most 2 s plus 1.5 × the shutter time of the previous
  photo (never more than 10 s), same camera and focal length, and at least 1 EV between darkest and brightest.
  The plan's plain "within 10 s" joined brackets taken right after each other (7–9 s apart) and listed ordinary
  photos with slightly different auto exposure. The aperture is not compared: some lenses report a different one
  for every photo of a bracket. Photos with an unset camera clock (0000:00:00) count as having no time.
  Result on the user's five folders: all 166 known series found, 2 extra pairs (manual lens), about 1 s per folder.
- **Preview** merges photos shrunk to 1600 px. Alignment takes most of the time (about 2 s for five photos), so
  the positions are kept until the choice of photos changes; other options then update in about 0.3 s.
- The manual exposure step is offered for the whole series only, not per photo; files are then sorted by name.

## Presets and finishing (phase 6)
- **Finishing steps** run on the finished picture, in the order graduated filter, vignette, levels, curves. The
  graduated filter changes brightness by up to ±2 EV; brightening eases into white (`v·g / (1 + (g−1)·v)`) instead of
  clipping, darkening is a plain factor. Vignette, levels and the RGB curve work on the sRGB-encoded brightness, the
  R, G and B curves on the encoded channels. Brightness changes keep the hue. Cost at 1600 px: about 10 ms on top of
  25 ms (`cargo run --release -p dynamazo-core --example finish_time`).
- **Graduated filter geometry:** Shift ±100 moves the edge to the top or bottom edge of the picture; Blend 100 makes
  the soft part as tall as the picture; Rotation turns it around the middle.
- **Vignette centre** stays in the middle of the picture: there is no control to move it yet.
- **32 presets** were judged on four of the user's series (city sunset, mill with waterfall, church against a grey
  sky, a G80 landscape), side by side with `examples/sheet.rs`. Six were softened after the first look: Gentle
  Contrast and Stormy got lighter shadows; Golden Hour, Night Shade and Ember a weaker vignette or graduated filter;
  Split Light a much weaker blue curve (it turned dark buildings purple).
- **My Presets** has no personal categories (the sister apps have them); favourites, recently used, import and
  export, update, rename and delete are there. Preset files end in `.dynpreset` (JSON).
- **Last Edits** are recorded when a picture is exported and show the exported file name and the date (UTC).
- "01 Balanced" is applied to every new merge; a single photo opens with the default settings.


## Local adjustments (phase 7)
- **Where masks are measured:** on the default rendering of the preview (default settings with the picture's
  white balance, no local adjustments). Masks therefore stay put while any slider moves; they are measured again
  only when an adjustment is placed, moved, reshaped, or its selection or white balance changes. Reference colours
  of control points are measured once on the preview and reused for sharp parts and the export, so all three agree.
- **Combination:** where adjustments overlap, their changes are averaged by mask weight, `Δ = Σ w·v / max(1, Σ w)`,
  as in the sister apps. A neutral adjustment (Alt-click, all changes 0) therefore protects its area.
- **How each local slider acts** (−100..100, added to the global value):
  - Exposure shifts the input of the tone curve by up to ±4 EV, like the global slider.
  - Method Strength (±100 points of the 0–100 % slider) and Structure change the local share and the detail
    strength per pixel. The middle-tone contrast and shadow change of the method stay global (they live in the
    curve).
  - Saturation scales the colour, Temperature and Tint change the channel gains, both per pixel.
  - Contrast, Blacks and Whites work on the encoded brightness after the display curve *(tune)*: contrast is an
    S-curve with slope `1 + 0.5·c` in the middle; Blacks and Whites move the ends by up to `0.25·(1−v)⁴` and
    `0.25·v⁴`. Black and white stay in place and tones keep their order.
- **Speed at 1600 px** (`cargo run --release -p dynamazo-core --example local_time`): 28 ms without local
  adjustments; with four adjustments measuring the masks takes about 50 ms once, each slider move about 49 ms.
- **Presets and Last Edits** never store local adjustments and leave the picture's own in place when applied;
  snapshots and the history restore them.
- **AI masks** (object, area, depth) use the models shared by all azo apps in `<data dir>/azo/models`; they are
  downloaded only after the user agrees. The models look at the default rendering of the preview.

## Plug-in (phase 9)
- **What it does:** tone compression, method and looks on one finished photo, inside PhotoCraft
  (`plugins/dynamazo-filter`, engine in `dynamazo-core/src/lite.rs`). No merging, no local adjustments.
- **Weaker than the app:** PhotoCraft hands over tiles with at most 256 px of border, so the large smoothing size is
  limited to 256 / 2.75 = 93 px (the app uses 8 % of the short side, 276 px on a 16-megapixel photo) and the medium
  one follows at a smaller size *(tune)*. The brightness range of the whole photo cannot be measured, so contrasty
  photos are not compressed automatically. Seen on three photos (city sunset, church against a grey sky, park): "01
  Balanced" and "15 Wide Valley" leave the sky brighter than the app does; "26 Full Force" is close to the app.
- **Same result as our renderer:** PhotoCraft's own output and `dynamazo-cli lite` differ by at most 0.5/255
  (rounding), so tiles show no seams.
- **Speed:** 16 megapixels take 26 to 28 s in PhotoCraft 0.24.6 on a 6-core laptop (48 s before only the inside of a
  tile was toned). PhotoCraft stops plug-ins after 60 s; by proportion that is reached at about 35 megapixels.
- **Quick log2 and power:** `tone.rs` has its own versions, for the app as well (errors below 3e-6 EV and 1e-6).
- **Occasional failure in PhotoCraft** ("exceeded its instruction budget"): seen once with this plug-in. It comes from
  PhotoCraft, see `photocraft-api-findings.md` in Silverazo.

## Installers and release (phase 10)
- **Fine alignment fixed:** photos that already lined up exactly (tripod) were marked "Only roughly aligned", because the
  fine step counts as successful only when it improves the rough one. A fine result within 0.5 px of the rough one now
  confirms it.
- **RAW library licence:** rawler is LGPL-2.1 and is linked into the programs. Dynamazo's full source and build steps are
  public, the licence texts are in `packaging/THIRD-PARTY-NOTICES.txt` (made by `scripts/make-notices.py`), and the
  installer, the About window, the README and the guide name it.
- **Not signed yet:** `package.yml` has no signing step; the sister apps' step can be copied once a certificate exists.
- **Guide pictures:** screenshot mode ignores the mouse and the remembered window layout.
