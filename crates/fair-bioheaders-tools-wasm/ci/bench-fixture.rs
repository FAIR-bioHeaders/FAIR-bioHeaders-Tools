// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::env;
use std::fs::File;
use std::io::{self, BufWriter, Write};

const MIB: usize = 1024 * 1024;
const MOTIF: &[u8; 10] = b"ACGTTGCAAC";

fn main() -> io::Result<()> {
    let paths: Vec<_> = env::args_os().skip(1).collect();
    let [input, output] = paths.as_slice() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: wasm-bench-fixture INPUT OUTPUT",
        ));
    };
    let mut input = File::open(input)?;
    let mut output = BufWriter::new(File::options().write(true).create_new(true).open(output)?);
    let mut line = [b'\n'; 81];
    for chunk in line[..80].chunks_exact_mut(MOTIF.len()) {
        chunk.copy_from_slice(MOTIF);
    }
    io::copy(&mut input, &mut output)?;
    for _ in 0..(64 * MIB / line.len()) {
        output.write_all(&line)?;
    }
    output.flush()
}
