#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| velark_kit::fuzzing::messages(data));
