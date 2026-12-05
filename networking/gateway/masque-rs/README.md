# masque-rs：最小 CONNECT-IP crate

本仓库自写的单客户端 IPv4 CONNECT-IP PoC，固定 `quiche = "=0.30.1"`、`boring = "=5.6.1"`，由 [quiche-poc](../quiche-poc/README.md) 通过 path 依赖接入。

参考 [Kotodian/masque-rs](https://github.com/Kotodian/masque-rs) 的协议模块划分和 [RFC 9484](https://www.rfc-editor.org/rfc/rfc9484.html)，没有引入其 CLI、配置框架、动态地址池或 TUN 服务端。

## API 与分工

`pair(client_tls, gateway_tls, config)` 创建两端真实 loopback UDP socket、驱动 QUIC/HTTP3，并在完成 CONNECT-IP 地址及路由协商后返回 `Pair`：

- `client`、`gateway`：`IpTunnel`，每个 channel item 是一整个 IPv4 包。
- `stop`、`worker`：演示程序使用的停止标记及驱动线程。

调用方提供已经配置好 CA 验证、客户端证书必需和 PQC 算法的 TLS context；crate 不签发证书或读写私钥文件。只有 QUIC mTLS 握手完成后才创建 HTTP/3，只有 CONNECT-IP 成功后才收发 IP 数据。

这是便于单进程 PoC 的两端工厂 API，尚不是可独立部署、接受多个远端客户端的通用服务器。

| 文件 | 内容 |
| --- | --- |
| `src/lib.rs` | Extended CONNECT、SETTINGS、Capsule 控制流、HTTP Datagram 封装、完整 IP 包收发和地址检查 |
| `src/capsule.rs` | 单个 IPv4 /32 ADDRESS_ASSIGN 和多个静态 TCP host ROUTE_ADVERTISEMENT 的增量编解码 |

## 线上格式

```text
可靠 HTTP/3 stream DATA：ADDRESS_ASSIGN、ROUTE_ADVERTISEMENT Capsules
QUIC DATAGRAM payload：Quarter Stream ID (0) | Context ID (0) | 完整 IPv4/TCP 包
```

固定 URI 及地址由调用方配置。收到的控制 Capsule 会检查分配地址及路由是否符合预期；IP 包检查长度、IPv4/TCP、源/目标地址和无 IP 分片。不支持的 Context ID 丢弃。DATA 只传控制 Capsule，不传 TLS 字节。

PoC 仅支持一条 stream、一个静态客户端地址、静态 TCP 目标列表和 MTU 576–1100。IPv6、UDP、动态租约、ADDRESS_REQUEST、路由更新/撤销、DATAGRAM capsule 回退及生产级错误处理不在实现范围内。

crate 本身不依赖 TUN 或 TCP/IP 栈；quiche-poc 在其 IP 路由层按目标分流：L3 分支经真实 TUN 和内核路由转发到独立网络空间中的 Service，L7 分支送入 Gateway 的 smoltcp 栈终止 TCP/TLS；两条路径共用同一隧道。该集成演示需要 sudo 创建隔离网络与 TUN，crate 本身不要求特权。当前配置固定，尚未进行第三方互通或完整 RFC 一致性验证。

在 `quiche-poc/` 中运行 `cargo run` 验证完整链路，`cargo test -p masque-rs` 验证 RFC 黄金字节和逐字节 Capsule 接收。
