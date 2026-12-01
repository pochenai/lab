#[macro_use]
extern crate afl;

fn main() {
    fuzz!(|data: &[u8]| {
        // 只要函数不 panic（崩溃），Fuzz 就认为这次运行通过
        let _ = parse_packet(data);
    });
}

pub fn parse_packet(data: &[u8]) -> Option<&[u8]> {
    // 1. 检查协议头是否以 "MAGIC" 开头
    if !data.starts_with(b"MAGIC") {
        return None;
    }

    // 2. 获取第 6 个字节作为长度
    let payload_len = data[5] as usize;

    // 3. 数据不足时返回 None，避免切片越界
    data.get(6..6 + payload_len)
}
