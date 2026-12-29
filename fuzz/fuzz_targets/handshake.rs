#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| velark_native::fuzzing::handshake(data));
