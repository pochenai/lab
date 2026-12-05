# tokio-quiche-poc：PQC mTLS 与 HTTPS 解密转发

```mermaid
flowchart LR
    C["client<br/>验证网关身份<br/>发起内层业务 HTTPS"]
    G["gateway<br/>验证客户端身份、校验目标<br/>终止内层 TLS，读取 HTTP<br/>新建出站连接转发"]
    S["service<br/>验证 gateway 身份<br/>处理 HTTP，返回 hello"]
    C <-->|"① 外层 PQC mTLS<br/>QUIC / HTTP/3 CONNECT / UDP"| G
    C -.->|"② 内层业务 PQC TLS<br/>封装于①的 CONNECT body"| G
    G <-->|"③ 独立 PQC mTLS HTTPS<br/>TCP"| S
```

①是 client 与 gateway 的外层 PQC mTLS 隧道；②是封装在 CONNECT body 内、同样终止于 gateway 的业务 PQC TLS；③是网关解密 HTTP 后新建的后端 PQC mTLS 连接。三条会话都使用 `X25519MLKEM768` 密钥交换与双向 `mldsa44` 身份认证。客户端源 IP 绑定仍待实现。

固定使用 `tokio-quiche 0.23.0 + quiche 0.30.1 + boring 5.6.1`，版本已由 Cargo.lock 锁定。入口自动启动 service、gateway、client 三个独立进程，完成后清理服务进程。

## 运行

在本目录执行：

```sh
cargo run
```

Rust 入口自动调用 OpenSSL 生成一次性 ML-DSA 证书并启动演示，无需 Python、手工设置私钥或单独启动其他角色。binary 在 `target/debug/`。

需要 Rust ≥1.88、C/C++ 编译器、libclang、CMake 和支持 ML-DSA seed-only PKCS#8 编码的 OpenSSL。当前 OpenSSL 4.1.1 路径固定在 `config/mod.rs` 的 `OPENSSL`，换环境时修改该值。当前环境已有构建缓存；若清空 target 重新构建，可将 `/tmp/gateway-pqc-tools/cmake/cmake/data/bin` 加入 PATH。

## 文件

| 文件 | 职责 |
| --- | --- |
| `src/main.rs` | 启动入口 |
| `src/client.rs` | 发起 HTTPS 请求、接收响应 |
| `src/gateway.rs` | 解密内层 TLS，读取 HTTP 并转发 |
| `src/service.rs` | 接收转发请求，返回 hello |
| `src/common/transport.rs` | QUIC / HTTP/3 CONNECT 隧道 |
| `src/common/tls.rs` | PQC mTLS 配置、证书验证与握手 |
| `src/common/http.rs` | 最小 HTTP 报文处理 |
| `src/common/credentials.rs` | 调用 OpenSSL 准备临时证书和内存中的私钥 |
| `src/common/demo.rs` | 启动三个角色进程，等待就绪并清理 |
| `config/` | 固定地址、域名、算法、测试请求和证书扩展 |

## 实测结果与范围

三条 TLS 会话均使用 TLS 1.3、`X25519MLKEM768`、双向 `mldsa44`；根 CA 与端点证书均使用 ML-DSA-44，并开启 CA 链、证书用途和服务端 SAN 校验。私钥只经过内存、匿名管道和显式注入的进程环境变量，不输出、不写文件；临时目录只包含公开证书和 CSR，生成完成后删除。

网关使用包含 `examole.com` SAN 的测试证书终止业务 TLS，读取 POST 的 URL、Header 和正文，再通过独立 PQC mTLS HTTPS 连接转发 service。service 确认请求完整一致，client 收到 `200 / hello`。happy path 已用 `cargo run` 实际跑通。

只处理固定目标和一条有 Content-Length 的 HTTP/1.1 请求，采用 **CONNECT 字节流**。尚未实现 CONNECT-IP、TUN、客户端源 IP 地址池、DNS 或任意域名动态证书签发。

`QuicSettings.verify_peer = false` 用于保留自定义 BoringSSL context 中已开启的 `PEER | FAIL_IF_NO_PEER_CERT` 和 CA 验证回调；设为 true 会覆盖该验证模式。见[上游配置实现](https://github.com/cloudflare/quiche/blob/b364fdfee3799d8c469d5cd8f5693fafb420a466/tokio-quiche/src/settings/config.rs)和[自定义 TLS hook](https://github.com/cloudflare/quiche/blob/b364fdfee3799d8c469d5cd8f5693fafb420a466/tokio-quiche/src/quic/hooks.rs)。
