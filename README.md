# Dynamazo

Merges differently exposed photos of one scene into a single picture with the full brightness range, and turns it into a
natural or dramatic image. Written in Rust, with a link to the [PhotoCraft](https://github.com/storytold/photocraft) image
editor. Sister app of [Silverazo](https://github.com/btx-007/Silverazo) (black and white) and
[Colorazo](https://github.com/btx-007/Colorazo) (colour effects).

![The Dynamazo editor](docs/guide-img/editor.jpg)

## Download

From the **[Releases page](https://github.com/btx-007/Dynamazo/releases/latest)**:

- **Windows:** `Dynamazo-<version>-x64.msi` installs for your user only, without administrator rights. The installer is not
  signed, so Windows may say the publisher is unknown: choose **More info › Run anyway**.
- **macOS / Linux:** the packages are built automatically and have not been tried yet.

## Features

- **Merge** 2 to 9 photos, RAW or developed: automatic alignment, ghost removal, colour fringe correction, and a search for
  exposure series in a folder.
- **Tone mapping** that keeps hard edges free of halos: compression, depth, detail and drama, 32 presets.
- **Finishing:** graduated filter, vignette, levels and curves; history and snapshots.
- **Local adjustments:** control points, lines, polygons, brightness and colour masks, AI selections.
- **Files:** reads camera RAW (standard Bayer sensors), JPEG, PNG, TIFF (8/16/32 bit) and OpenEXR; writes TIFF, JPEG, PNG,
  the merged scene as 32-bit TIFF or EXR, and a TIFF to continue editing later.
- **PhotoCraft:** Ctrl+Alt+D edits the current picture and returns it as a layer. A small filter plug-in works on single
  photos inside PhotoCraft; it is weaker than the app.
- **Languages:** English, German, Spanish.

The [user guide](docs/user-guide.src.html) is also in the app under Help › User guide.

## Privacy

Dynamazo sends no photo and no other data of yours anywhere. The AI selections ask before they download their model files
(41 MB and 99 MB, Apache-2.0) from [Hugging Face](https://huggingface.co); the sister apps share them. The PhotoCraft link
stays on your own computer (127.0.0.1) and is protected by a token.

## Building

Needs a recent Rust toolchain and a checkout of Silverazo next to this folder (the shared `azo-*` crates).

```
rustup target add wasm32-unknown-unknown
cargo build --release
pwsh scripts/check.ps1      # or: sh scripts/check.sh
```

| Program | What it does |
|---|---|
| `dynamazo` | The editor |
| `dynamazo-launch` | Starts PhotoCraft linked, with every installed azo app |
| `dynamazo-cli` | Works from the command line, see below |

```
dynamazo-cli info  P1.RW2 P2.RW2 P3.RW2
dynamazo-cli find  FOLDER
dynamazo-cli merge P1.RW2 P2.RW2 P3.RW2 -o result.tif --depth strong --detail clear
dynamazo-cli merge P1.RW2 P2.RW2 P3.RW2 -o result.jpg --scene-out scene.exr
dynamazo-cli apply photo.jpg -o result.jpg --shadows 30
dynamazo-cli lite  photo.jpg -o result.jpg --params '{"look":"10 Heavy Sky"}'   # as the plug-in renders
```

Installers: `scripts/package-windows.ps1` (needs WiX Toolset 3), `scripts/package-macos.sh` (needs `cargo-bundle`),
`scripts/package-linux.sh`. GitHub Actions builds all three on every push to `main`. After editing
`docs/user-guide.src.html` run `scripts/make-user-guide.ps1`; after changing dependencies run `scripts/make-notices.py`.

The pictures in the guide show the milestone photo from Silverazo's samples, with a synthetic exposure series made from it
(`cargo run --release -p dynamazo-cli --example make_series`).

## Licence

[Apache License 2.0](LICENSE). Camera RAW files are read with [rawler](https://github.com/dnglab/dnglab) (LGPL-2.1), used
unchanged; you can build Dynamazo with your own version of it as described above. The licences of all libraries are in
[THIRD-PARTY-NOTICES.txt](packaging/THIRD-PARTY-NOTICES.txt).

Dynamazo is an independent project, not affiliated with any maker of photo-editing software.
