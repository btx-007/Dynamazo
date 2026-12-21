# Dynamazo

Merges differently exposed photos of one scene into a single picture with the full brightness range, and turns it into a
natural-looking image. Sister app of [Silverazo](https://github.com/btx-007/Silverazo) and
[Colorazo](https://github.com/btx-007/Colorazo).

**Status:** early development. The merge engine, tone mapping, the editor with presets and local adjustments and the merge window work; the PhotoCraft link and installers follow.

```
dynamazo-cli info  P1.RW2 P2.RW2 P3.RW2
dynamazo-cli merge P1.RW2 P2.RW2 P3.RW2 -o result.tif --depth strong --detail clear
dynamazo-cli apply photo.jpg -o result.jpg --shadows 30
```

Reads camera RAW files (standard Bayer sensors), JPEG, TIFF and PNG. Building needs a recent Rust toolchain and a checkout of
Silverazo next to this folder. Checks: `scripts/check.ps1`.

Licence: Apache-2.0. RAW files are read with [rawler](https://github.com/dnglab/dnglab) (LGPL-2.1).
