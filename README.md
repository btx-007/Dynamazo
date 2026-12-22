# Dynamazo

Merges differently exposed photos of one scene into a single picture with the full brightness range, and turns it into a
natural-looking image. Sister app of [Silverazo](https://github.com/btx-007/Silverazo) and
[Colorazo](https://github.com/btx-007/Colorazo).

**Status:** early development. The merge engine, tone mapping, the editor with presets and local adjustments, the merge window
and the PhotoCraft link (Ctrl+Alt+D, `dynamazo-launch`) work, and so does a small filter plug-in for
PhotoCraft (single photos, weaker than the app); installers follow.

```
dynamazo-cli info  P1.RW2 P2.RW2 P3.RW2
dynamazo-cli merge P1.RW2 P2.RW2 P3.RW2 -o result.tif --depth strong --detail clear
dynamazo-cli merge P1.RW2 P2.RW2 P3.RW2 -o result.jpg --scene-out scene.exr
dynamazo-cli apply photo.jpg -o result.jpg --shadows 30
dynamazo-cli lite  photo.jpg -o result.jpg --params '{"look":"10 Heavy Sky"}'   # as the plug-in renders
```

Reads camera RAW files (standard Bayer sensors), JPEG, TIFF (8/16/32-bit), PNG and OpenEXR. The merged scene can be saved
as a 32-bit TIFF or EXR, and "Save and edit later" keeps the scene and all settings in one TIFF. Building needs a recent Rust toolchain and a checkout of
Silverazo next to this folder. Checks: `scripts/check.ps1`.

Licence: Apache-2.0. RAW files are read with [rawler](https://github.com/dnglab/dnglab) (LGPL-2.1).
