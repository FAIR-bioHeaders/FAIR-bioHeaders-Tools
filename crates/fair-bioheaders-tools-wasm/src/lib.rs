// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! WebAssembly build of the FAIR-bioHeaders engine (Tools#249,
//! specs/017-wasm-core): one `wasm32-wasip1` module, for JavaScript (Node,
//! browsers) and the JVM (Chicory). It needs no WASI runtime: the hosts
//! supply its 15 preview1 imports, which give randomness (hash seeds), the
//! clock and captured standard output and error, and nothing else (no
//! files, no environment).
//!
//! Bytes in, JSON out. The module reads no files: the host passes whole
//! inputs or feeds a stream in chunks. [`api`] holds the projections and is
//! compiled natively as well, so the parity cases compare the Wasm module
//! with the native engine through the same code.

pub mod api;

#[cfg(target_arch = "wasm32")]
mod abi;

// After `abi`, so that no item before it moves (the release module is
// byte-identical without the `room-oracle` feature).
mod oracle;
