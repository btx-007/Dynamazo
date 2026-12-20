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

## Tone compression (first version, phase 3 replaces it)
- One edge-preserving base layer, 4 % of the short side, edge strength 0.15 EV², target range 7.5 EV.
