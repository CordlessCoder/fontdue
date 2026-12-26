// Copyright 2015 The Rust Project Developers. See the COPYRIGHT
// file at the top-level directory of this distribution and at
// http://rust-lang.org/COPYRIGHT.
//
// Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
// http://www.apache.org/licenses/LICENSE-2.0> or the MIT license
// <LICENSE-MIT or http://opensource.org/licenses/MIT>, at your
// option. This file may not be copied, modified, or distributed
// except according to those terms.

//! # Fx Hash
//!
//! This hashing algorithm was extracted from the Rustc compiler.  This is the same hashing
//! algorithm used for some internal operations in Firefox.  The strength of this algorithm
//! is in hashing 8 bytes at a time on 64-bit platforms, where the FNV algorithm works on one
//! byte at a time.
//!
//! ## Disclaimer
//!
//! It is **not a cryptographically secure** hash, so it is strongly recommended that you do
//! not use this hash for cryptographic purproses.  Furthermore, this hashing algorithm was
//! not designed to prevent any attacks for determining collisions which could be used to
//! potentially cause quadratic behavior in `HashMap`s.  So it is not recommended to expose
//! this hash in places where collissions or DDOS attacks may be a concern.

const SEED: usize = 0x517cc1b727220a95_u64 as usize;

pub fn hash(bytes: &[u8]) -> usize {
    let mix = |hash: usize, word: usize| (hash.rotate_left(5) ^ word).wrapping_mul(SEED);
    let (words, rest) = bytes.as_chunks();
    let hash = words.iter().fold(0, |hash, &word| mix(hash, usize::from_ne_bytes(word)));
    // On a 64-bit target, up to seven bytes are left.
    let (halves, rest) = rest.as_chunks();
    let hash = halves.iter().fold(hash, |hash, &half| mix(hash, u32::from_ne_bytes(half) as usize));
    rest.iter().fold(hash, |hash, &byte| mix(hash, usize::from(byte)))
}
