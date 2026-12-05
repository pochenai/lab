pub const OPENSSL: &str = "/tmp/gateway-pqc-tools/apps/openssl";
// Fixed PoC settings. Private keys are supplied only through environment variables.
pub const GATEWAY: &str = "127.0.0.1:18443";
pub const SERVICE: &str = "127.0.0.1:19443";
pub const GATEWAY_NAME: &str = "gateway.demo.test";
pub const BUSINESS_NAME: &str = "examole.com";
pub const SERVICE_NAME: &str = "service.demo.test";
pub const AUTHORITY: &[u8] = b"examole.com:443";
pub const GROUP: &str = "X25519MLKEM768";
pub const SIGNATURE: &str = "mldsa44";
pub const MAX_HTTP: usize = 65536;
pub const REQUEST: &[u8] = b"POST /inspect?pqc=1 HTTP/1.1\r\nHost: examole.com\r\nX-PoC: inspect-me\r\nContent-Length: 9\r\nConnection: close\r\n\r\nhello-pqc";
pub const RESPONSE: &[u8] =
    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello";
