pub fn parse_packet(data: &[u8]) -> Option<&[u8]> {
    // 1. 检查协议头是否以 "MAGIC" 开头
    if !data.starts_with(b"MAGIC") {
        return None;
    }

    if data.len() < 6 {
        return None;
    }

    // 2. 获取第 6 个字节作为长度（隐患在这里！）
    let payload_len = data[5] as usize;

    // 3. 截取对应长度的数据返回（隐患也在这里！）
    Some(&data[6..6 + payload_len])
}
