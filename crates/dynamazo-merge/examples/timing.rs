//! Times a merge of small frames: `cargo run --release --example timing -- photo…`.
use dynamazo_merge::{MergeOptions, Series};
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let paths: Vec<std::path::PathBuf> = std::env::args().skip(1).map(Into::into).collect();
    let s = Series::open(&paths, None)?;
    let wb = s.white_balance()?;
    let t = Instant::now();
    let frames: Vec<_> = (0..s.shots.len())
        .map(|i| s.frame(i, wb).map(|f| f.shrink(1600)))
        .collect::<anyhow::Result<_>>()?;
    println!("develop+shrink {:.2} s", t.elapsed().as_secs_f32());
    for (align, ghosts) in [(true, true), (false, true), (true, false), (false, false)] {
        let t = Instant::now();
        let opt = MergeOptions {
            align,
            ghosts,
            ..Default::default()
        };
        let m = s.merge_with(&opt, |i| Ok(frames[i].clone()))?;
        println!(
            "align {align} ghosts {ghosts}: {:.2} s",
            t.elapsed().as_secs_f32()
        );
        let t = Instant::now();
        s.merge_placed(&opt, |i| Ok(frames[i].clone()), Some(&m.used))?;
        println!(
            "  again with known positions: {:.2} s",
            t.elapsed().as_secs_f32()
        );
    }
    Ok(())
}
