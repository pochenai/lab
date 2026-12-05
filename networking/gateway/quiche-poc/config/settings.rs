pub const OPENSSL: &str = "/tmp/gateway-pqc-tools/apps/openssl";
pub const GROUP: &str = "X25519MLKEM768";
pub const SIGNATURES: &str = "mldsa44";
pub const GATEWAY_NAME: &str = "gateway.demo.test";
pub const CLIENT_NAME: &str = "client.demo.test";
pub const SERVICE_NAME: &str = "examole.com";
pub const MAX_HTTP: usize = 65536;
pub const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
pub const REQUEST: &[u8] = b"POST /poc?q=1 HTTP/1.1\r\nHost: examole.com\r\nX-Poc: inspect-me\r\nContent-Length: 8\r\nConnection: close\r\n\r\npqc-demo";
pub const RESPONSE: &[u8] =
    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello";
pub const LOOPBACK: &str = "127.0.0.1:0";
pub const AUTHORITY: &[u8] = b"examole.com:443";
pub const CLIENT_CID: [u8; 16] = [0x11; 16];
pub const SERVER_CID: [u8; 16] = [0x22; 16];
