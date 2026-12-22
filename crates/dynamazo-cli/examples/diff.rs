//! Largest and mean difference of two pictures in 8-bit steps: `diff A B`.

use azo_core::color::linear_to_srgb;
use std::path::Path;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    anyhow::ensure!(args.len() == 2, "diff A B");
    let a = azo_io::load(Path::new(&args[0]))?.image;
    let b = azo_io::load(Path::new(&args[1]))?.image;
    anyhow::ensure!((a.w, a.h) == (b.w, b.h), "sizes differ");
    let (mut max, mut sum) = (0.0f32, 0.0f64);
    for (p, q) in a.data.iter().flatten().zip(b.data.iter().flatten()) {
        let d = (linear_to_srgb(*p) - linear_to_srgb(*q)).abs() * 255.0;
        max = max.max(d);
        sum += d as f64;
    }
    println!(
        "largest {max:.2}, mean {:.3} of 255",
        sum / (a.data.len() * 3) as f64
    );
    Ok(())
}
