#![no_main]
use libfuzzer_sys::fuzz_target;
use my_project::parse_packet;

fuzz_target!(|data: &[u8]| {
    // 只要函数不 panic（崩溃），Fuzz 就认为这次运行通过
    let _ = parse_packet(data);
});