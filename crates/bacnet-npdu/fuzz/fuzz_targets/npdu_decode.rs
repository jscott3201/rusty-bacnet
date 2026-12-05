#![no_main]

//! See `npdu_fuzz` for what this target checks.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| npdu_fuzz::check(input));
