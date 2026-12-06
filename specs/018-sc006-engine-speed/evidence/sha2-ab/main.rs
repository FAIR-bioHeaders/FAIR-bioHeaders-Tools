use sha2::{Digest, Sha512_256};
use std::time::Instant;
fn main() {
    let n = 512usize << 20;
    let data: Vec<u8> = (0..n).map(|i| (i * 7 + i / 13) as u8).collect();
    let mut rates = Vec::new();
    for _ in 0..5 {
        let s = Instant::now();
        let mut h = Sha512_256::new();
        for c in data.chunks(1 << 20) { h.update(c); }
        let out = h.finalize();
        std::hint::black_box(&out);
        rates.push(512.0 / s.elapsed().as_secs_f64());
    }
    rates.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("{} median {:.0} MiB/s (min {:.0}, max {:.0})", env!("CARGO_PKG_NAME"), rates[2], rates[0], rates[4]);
}
