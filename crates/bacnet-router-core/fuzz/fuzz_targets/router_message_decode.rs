#![no_main]

//! See `router_core_fuzz::message` for what this target checks.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| router_core_fuzz::message::check(input));
