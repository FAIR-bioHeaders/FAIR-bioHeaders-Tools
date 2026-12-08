#![no_main]
//! SeqCol (W6 slice A): reading the input in chunks of any size gives the
//! same collection, warnings or error as reading it whole, both through the
//! engine (strip stage, gzip) and through the digester alone.
use fair_bioheaders_tools::{Engine, SeqColDigester, SeqColError};
use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;

struct Chunks<'a> {
    data: &'a [u8],
    size: usize,
}

impl std::io::Read for Chunks<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let n = self.data.len().min(self.size).min(buffer.len());
        buffer[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

fn key(outcome: Result<fair_bioheaders_tools::SeqCol, SeqColError>) -> String {
    match outcome {
        Ok(c) => format!("ok {c:?}"),
        Err(SeqColError::Data(m)) => format!("data {m}"),
        Err(SeqColError::Framing(d)) => format!("framing {}", d.code),
        Err(SeqColError::Limit(d)) => format!("limit {}", d.code),
        Err(SeqColError::OutOfMemory(m)) => format!("out of memory {m}"),
        Err(SeqColError::Engine(e)) => format!("engine {e}"),
    }
}

fuzz_target!(|input: &[u8]| {
    let Some((&first, data)) = input.split_first() else {
        return;
    };
    let size = usize::from(first % 64) + 1;
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    let engine = ENGINE.get_or_init(|| Engine::new().expect("engine"));
    let whole = key(engine.seqcol_bytes(data));
    let chunked = key(engine.seqcol_reader(Chunks { data, size }));
    assert_eq!(whole, chunked, "engine, chunk size {size}");
    let mut one = SeqColDigester::new();
    let one = one.feed(data).and_then(|()| one.finish());
    let mut many = SeqColDigester::new();
    let many = data
        .chunks(size)
        .try_for_each(|chunk| many.feed(chunk))
        .and_then(|()| many.finish());
    assert_eq!(key(one), key(many), "digester, chunk size {size}");
});
