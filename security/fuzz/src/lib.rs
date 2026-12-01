pub fn parse_packet(data: &[u8]) -> Option<&[u8]> {
    // 1. 检查协议头是否以 "MAGIC" 开头
    if !data.starts_with(b"MAGIC") {
        return None;
    }

    if data.len() < 6 {
        return None;
    }

    // 2. 获取第 6 个字节作为长度
    let payload_len = data[5] as usize;

    // 3. 数据不足时返回 None，避免切片越界
    data.get(6..6 + payload_len)
}

#[cfg(test)]
mod tests {
    use super::parse_packet;

    #[test]
    fn rejects_truncated_payload() {
        assert_eq!(parse_packet(b"MAGIC;"), None);
        assert_eq!(parse_packet(b"MAGIC\x03ab"), None);
    }

    #[test]
    fn parses_complete_payload() {
        assert_eq!(parse_packet(b"MAGIC\x03abc"), Some(&b"abc"[..]));
        assert_eq!(parse_packet(b"MAGIC\x00"), Some(&b""[..]));
    }
}
