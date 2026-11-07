use gl_art::{GenParams, Generator, LevelGrid, Mask, Palette};
use std::time::Instant;

fn main() {
    // 1920x600 hero at scale 1 to 3.
    for scale in [1usize, 2, 3] {
        let (w, h) = (1920usize.div_ceil(scale), 600usize.div_ceil(scale));
        let p = GenParams::from_hash(7);
        let pal = Palette::dark(178.0, 0.45);
        let (mut g, mut grid) = (Generator::new(), LevelGrid::new(w, h));
        let mut rgba = vec![0u8; w * h * 4];
        let n = 200;
        let t0 = Instant::now();
        for i in 0..n {
            g.levels(&mut grid, w, h, &p, i as f32 / 30.0, Mask::Left, None, 0.0);
            grid.to_rgba(&pal, [11, 12, 15], &mut rgba);
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / n as f64;
        println!("scale {scale}: {w}x{h} = {} px, {ms:.3} ms/frame", w * h);
    }
}
