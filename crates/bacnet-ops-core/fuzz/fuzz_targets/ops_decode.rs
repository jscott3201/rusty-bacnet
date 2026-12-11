#![no_main]

//! See `ops_core_fuzz` for what this target checks.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| ops_core_fuzz::check(input));
