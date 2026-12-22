//! # Dynamazo: PhotoCraft filter plug-in (BUILD_PLAN §9)
//!
//! A WebAssembly module with **no imports** that PhotoCraft lists under Filter › Plug-ins. It tone-maps the
//! picture of one layer with a built-in look, the three method menus and a few sliders. All pixel maths is in
//! `dynamazo_core::lite`. Merging, masks and the full reach of the effects need the app (Ctrl+Alt+D).
//!
//! ABI v1 (see Silverazo's `docs/photocraft-api-findings.md`): `memory`, `pc_abi_version() -> 1`,
//! `pc_manifest() -> len << 32 | ptr`, `pc_alloc(size) -> ptr` and `pc_filter(buf, buf_len, width, height, channels,
//! format, params, params_len) -> 0 = done`, one tile in place. Every tile runs in a fresh instance.
//!
//! On the host (tests) the crate is an ordinary library with the same [`manifest`] and [`filter`].

use dynamazo_core::lite::{self, LiteError, LiteParams, Tile};
use dynamazo_core::settings::{LITE_ADJUST, LITE_STRENGTH};
use serde::Deserialize;

/// Plug-in id (1–64 of `A-Z a-z 0-9 . _ -`).
pub const ID: &str = "org.dynamazo.tone";
/// Menu name.
pub const NAME: &str = "Dynamazo";

/// `pc_filter` result: success.
pub const OK: i32 = 0;
/// `pc_filter` result: the parameters could not be read or name an unknown look / choice.
pub const ERR_PARAMS: i32 = 1;
/// `pc_filter` result: a colour mode other than RGB or Grayscale.
pub const ERR_MODE: i32 = 2;
/// `pc_filter` result: the pixel buffer does not match width × height × channels.
pub const ERR_BUFFER: i32 = 3;

/// PhotoCraft's colour modes in `format >> 16`.
const MODE_GRAY: i32 = 1;
const MODE_RGB: i32 = 3;

/// A JSON string literal (the texts here never need more than `"` and `\` escaped).
fn q(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn number(r: dynamazo_core::settings::Range) -> String {
    format!(
        r#"{{"type":"number","min":{},"max":{},"default":{},"unit":"%"}}"#,
        r.min, r.max, r.default
    )
}

fn choice(options: &[String], default: &str) -> String {
    let list: Vec<String> = options.iter().map(|o| q(o)).collect();
    format!(
        r#"{{"type":"choice","options":[{}],"default":{}}}"#,
        list.join(","),
        q(default)
    )
}

/// The manifest JSON. Parameters are written in the order the dialog should show them.
pub fn manifest() -> String {
    let looks = lite::look_choices();
    let adjust = || number(LITE_ADJUST);
    let params = [
        ("look", choice(&looks, &LiteParams::default().look)),
        ("strength", number(LITE_STRENGTH)),
        ("depth", choice(&lite::depth_choices(), lite::FROM_LOOK)),
        ("detail", choice(&lite::detail_choices(), lite::FROM_LOOK)),
        ("drama", choice(&lite::drama_choices(), lite::FROM_LOOK)),
        ("tone_compression", adjust()),
        ("exposure", adjust()),
        ("shadows", adjust()),
        ("highlights", adjust()),
        ("contrast", adjust()),
        ("structure", adjust()),
        ("saturation", adjust()),
    ];
    let params: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{}:{}", q(k), v))
        .collect();
    format!(
        concat!(
            r#"{{"id":{},"name":{},"version":{},"kind":"filter","author":"Dynamazo","#,
            r#""description":{},"overlap":{},"area":"content","params":{{{}}}}}"#
        ),
        q(ID),
        q(NAME),
        q(env!("CARGO_PKG_VERSION")),
        q(
            "Tone mapping for a single photo. Large photos get a more local effect than in the \
           Dynamazo app. To merge photos or use masks, press Ctrl+Alt+D."
        ),
        lite::OVERLAP,
        params.join(",")
    )
}

/// The `_image` part of the parameters.
#[derive(Deserialize)]
struct ImageInfo {
    #[serde(rename = "_image")]
    image: Tile,
}

/// One `pc_filter` call: `buf` holds `width × height × channels` floats (at least).
pub fn filter(
    buf: &mut [f32],
    width: u32,
    height: u32,
    channels: u32,
    format: i32,
    params: &[u8],
) -> i32 {
    let color = match (format >> 16) & 0xff {
        MODE_RGB => true,
        MODE_GRAY => false,
        _ => return ERR_MODE,
    };
    let Ok(p) = serde_json::from_slice::<LiteParams>(params) else {
        return ERR_PARAMS;
    };
    let Ok(info) = serde_json::from_slice::<ImageInfo>(params) else {
        return ERR_PARAMS;
    };
    // The call's own size wins over `_image` (they agree in PhotoCraft 0.24.6).
    let tile = Tile {
        width,
        height,
        ..info.image
    };
    match lite::render_tile(buf, channels as usize, color, &tile, &p) {
        Ok(()) => OK,
        Err(LiteError::Buffer) => ERR_BUFFER,
        Err(_) => ERR_PARAMS,
    }
}

/// The exports PhotoCraft calls. Only in the wasm build.
#[cfg(target_arch = "wasm32")]
mod wasm {
    use std::alloc::{alloc, Layout};

    // A panic aborts (wasm32-unknown-unknown), which PhotoCraft reports as "plug-in trapped".

    #[no_mangle]
    pub extern "C" fn pc_abi_version() -> i32 {
        1
    }

    #[no_mangle]
    pub extern "C" fn pc_manifest() -> i64 {
        // Leaked on purpose: the instance lives for one call.
        let m: &'static mut [u8] = super::manifest().into_bytes().leak();
        ((m.len() as i64) << 32) | (m.as_ptr() as usize as i64)
    }

    #[no_mangle]
    pub extern "C" fn pc_alloc(size: i32) -> i32 {
        let Ok(layout) = Layout::from_size_align(size.max(1) as usize, 16) else {
            return 0;
        };
        // SAFETY: the layout has a non-zero size. Freed when PhotoCraft drops the instance.
        unsafe { alloc(layout) as usize as i32 }
    }

    /// # Safety
    /// `buf` must point to `buf_len` bytes and `params` to `params_len` bytes in this module's memory
    /// (PhotoCraft passes blocks it got from `pc_alloc`).
    #[no_mangle]
    #[allow(clippy::too_many_arguments)]
    pub unsafe extern "C" fn pc_filter(
        buf: *mut f32,
        buf_len: i32,
        width: i32,
        height: i32,
        channels: i32,
        format: i32,
        params: *const u8,
        params_len: i32,
    ) -> i32 {
        if buf.is_null()
            || params.is_null()
            || buf_len < 0
            || params_len < 0
            || width < 0
            || height < 0
            || channels < 0
        {
            return super::ERR_BUFFER;
        }
        let pixels = std::slice::from_raw_parts_mut(buf, buf_len as usize / 4);
        let params = std::slice::from_raw_parts(params, params_len as usize);
        super::filter(
            pixels,
            width as u32,
            height as u32,
            channels as u32,
            format,
            params,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_follows_photocrafts_rules() {
        let m = manifest();
        assert!(m.len() < 64 * 1024);
        let v: serde_json::Value = serde_json::from_str(&m).unwrap();
        assert_eq!(v["id"], ID);
        assert_eq!(v["overlap"], 256, "PhotoCraft's maximum");
        assert_eq!(v["params"]["look"]["default"], "01 Balanced");
        assert_eq!(v["params"]["look"]["options"].as_array().unwrap().len(), 33);
        for (_, spec) in v["params"].as_object().unwrap() {
            if let Some(opts) = spec["options"].as_array() {
                assert!((1..=64).contains(&opts.len()) && opts.contains(&spec["default"]));
                for o in opts {
                    let s = o.as_str().unwrap();
                    assert!(!s.is_empty() && !s.contains(['"', '\n']), "{s}");
                }
            }
        }
    }

    #[test]
    fn unsupported_mode_and_bad_params() {
        let mut px = [0.5f32; 4];
        let p =
            br#"{"_image":{"x":0,"y":0,"width":1,"height":1,"canvasWidth":1,"canvasHeight":1}}"#;
        assert_eq!(filter(&mut px, 1, 1, 4, 8 | 1 << 8 | 3 << 16, p), OK);
        assert_eq!(filter(&mut px, 1, 1, 4, 8 | 5 << 16, p), ERR_MODE, "Lab");
        assert_eq!(filter(&mut px, 1, 1, 4, 3 << 16, b"{}"), ERR_PARAMS);
        let bad = br#"{"look":"nope","_image":{"x":0,"y":0,"width":1,"height":1,"canvasWidth":1,"canvasHeight":1}}"#;
        assert_eq!(filter(&mut px, 1, 1, 4, 3 << 16, bad), ERR_PARAMS);
        assert_eq!(filter(&mut px, 2, 1, 4, 3 << 16, p), ERR_BUFFER);
    }
}
