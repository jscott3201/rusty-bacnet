#![no_main]

//! See `transport_fuzz::sc` for what this target checks.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| transport_fuzz::sc::check(input));
