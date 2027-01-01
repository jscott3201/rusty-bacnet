#![no_main]

//! See `objects_fuzz::sc_port` for what this target checks.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    objects_fuzz::sc_port::check(input);
});
