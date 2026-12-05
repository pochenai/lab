# quiche-poc：PQC CONNECT-IP 隧道 + L3 转发 / 按目标 IP 解析 HTTPS

```text
client 10.200.0.11
  │ 完整 IPv4/TCP 包，同一条 CONNECT-IP / QUIC DATAGRAM 隧道
  │ 外层 ML-DSA-44 mTLS + X25519MLKEM768
  ▼
gateway 按目标 IP 分流
  ├─ 10.10.1.20:443 → IP 转发 → service TCP/TLS → HTTP
  │                   不终止内部 TCP/TLS，保留 Client 源 IP
  └─ 10.10.1.21:443 → gateway TCP/TLS → HTTP 明文
                                         → 新建 TCP/PQC TLS → service
```

client、gateway、service 是同一 demo 进程中的三个逻辑角色，Gateway 与 Service 的线程运行在不同 Linux network namespace。外层隧道使用真实 loopback UDP socket。L3 解封装后的原始 IP 包写入真实 TUN，由 Gateway 内核经 veth 路由到 Service；Service 使用 Linux TCP 栈，Gateway 不生成内部 TCP ACK、不改写 TCP 段、不解密业务 TLS，符合 [protocol.md §2.3](../protocol.md) 的端到端 TCP 语义。Client 及 L7 Gateway 的 TCP endpoint 使用 smoltcp。

## 运行

在本目录执行：

```sh
cargo run
```

入口自动通过 `sudo -n unshare --net <当前 binary>` 创建隔离测试网络，再生成临时 ML-DSA 证书并运行两条 happy path。需要 Linux、iproute2 和该命令的免密 sudo；TUN/路由配置需要 CAP_NET_ADMIN，创建网络空间需要 CAP_SYS_ADMIN。无需 Python，binary 在本目录 `target/debug/`。

如果没有配置免密 sudo，先以普通用户构建，再手工执行：

```sh
cargo build
sudo unshare --net "$PWD/target/debug/quiche-pqc-gateway-poc"
```

程序自动启用新网络空间的 lo，创建 TUN、veth、Service 网络空间及静态回程路由，并只在该空间开启 IP forwarding。退出时网络空间与非持久 TUN 自动释放；不配置宿主机接口、路由或 NAT。程序会拒绝直接在主机默认网络空间中配置网络。

需要 Rust ≥1.88、C/C++ 编译器、libclang、CMake，以及支持 ML-DSA seed-only PKCS#8 的 OpenSSL。OpenSSL 路径固定在 `config/settings.rs`；当前环境清空 target 重新构建时，将 `/tmp/gateway-pqc-tools/cmake/cmake/data/bin` 加入 PATH。

## 文件与配置

本地 `masque-rs = { path = "../masque-rs" }` 固定使用 `quiche = "=0.30.1"`、`boring = "=5.6.1"`，负责 CONNECT-IP 协议，不包含业务 TCP 终止逻辑。

| 文件 | 职责 |
| --- | --- |
| `src/main.rs` | 准备证书、连接三个角色，运行两条路径并回收线程 |
| `src/client.rs` | 分别访问两个目标，检查响应及实际对端证书 |
| `src/gateway.rs` | 按目的 IP 分流：L3 写入 TUN；L7 终止 TCP/TLS 并转发 HTTP |
| `src/service.rs` | L3 直接接收 Client HTTPS；L7 接收 Gateway HTTPS |
| `src/common/ip.rs` | Client 的双目标 IP 包复用/解复用及内部包链路 |
| `src/common/tun.rs` | 隔离网络、TUN、veth、内核转发与回程路由配置 |
| `src/common/netstack.rs` | smoltcp TCP endpoint：Client 和 L7 Gateway |
| `src/common/transport.rs` | 将配置及 PQC mTLS context 交给本地 masque-rs |
| `src/common/tls.rs` | TLS 1.3、PQC 算法、CA / SAN / 双向身份验证 |
| `src/common/http.rs` | 最小 Content-Length HTTP 报文读取 |
| `src/common/credentials.rs` | 调用 OpenSSL 准备证书，私钥不落盘 |
| `config/` | 固定 IP 分流规则、端口、MTU、算法、域名、测试报文和证书扩展 |

`DIRECT_IP=10.10.1.20`，`INSPECT_IP=10.10.1.21`。两条路由在建立 TCP 前已固定，同一连接全程保持该选择；目标 IP 不经 NAT 改写。

## 握手与转发

1. Client 与 Gateway 完成外层 QUIC PQC mTLS，双方验证 CA 链、证书用途、SAN 和 ML-DSA 身份签名；成功后才处理 HTTP/3，不启用 0-RTT / 会话恢复。
2. 在一条 Extended CONNECT stream 上协商 `:protocol=connect-ip`，Gateway 发送 `ADDRESS_ASSIGN 10.200.0.11/32` 及两个 TCP host `ROUTE_ADVERTISEMENT` Capsule。Client 验证所有路由后开始传包。
3. 两条业务连接共用此隧道。HTTP Datagram 编码为 Quarter Stream ID 0、Context ID 0、完整 IP 包，经 QUIC DATAGRAM 双向传输。
4. **L3**：`10.200.0.11:40000 → 10.10.1.20:443`，Gateway 将 IP 包写入 TUN，内核经 veth 转给独立网络空间中的 Service。TCP 握手、ACK、重传、窗口仅由 Client 和 Service 的 TCP 栈维护；业务 TLS 也直接在二者之间建立。
5. **L7**：`10.200.0.11:40000 → 10.10.1.21:443`，Gateway 作为内部 TCP/TLS endpoint，使用包含 `examole.com` 的证书接收 HTTPS，输出固定测试 URL、Header、正文，再新建到 Service 的 TCP/PQC mTLS 连接转发。
6. 两次请求均验证返回 `200 / hello`。Client 额外比对业务对端证书：L3 必须为 Service，L7 必须为 Gateway；Service 分别要求 Client / Gateway 的身份。

所有演示 TLS 会话都固定 `X25519MLKEM768` 和 `mldsa44`，根 CA 和叶证书均使用 ML-DSA-44。业务 TLS 的 PQC 是此 PoC 端点配置，CONNECT-IP 转发本身不要求或协商内层 TLS 算法。Client 预置信任公开 CA 证书，Gateway 私钥不会交给 Client；演示凭据只经内存、匿名管道和显式进程环境传递。

## 验证与边界

```sh
cargo test -p masque-rs
```

2026-12-05 已在本机临时容器中实测完整链路，容器关闭外网、只读挂载代码与所需工具，以特权创建隔离测试网络，退出后自动删除。验证的是上述同一 binary 的真实 TUN / veth / Linux TCP 路径。两次 HTTPS 请求、实际证书与双向身份、L3 Client 源 IP、双向 TUN / IP DATAGRAM 收发均通过，关键输出：

```text
SERVICE L3 end-to-end: TCP local=10.10.1.20:443 peer=10.200.0.11:40000
SERVICE L3 end-to-end: received HTTP request and body; authenticated client.demo.test
CLIENT L3 direct: received 200 / hello; verified TLS endpoint=SERVICE
SERVICE L7 backend: TCP local=10.10.1.20:8443 peer=10.10.1.1:<ephemeral>
SERVICE L7 backend: received HTTP request and body; authenticated gateway.demo.test
CLIENT L7 inspect: received 200 / hello; verified TLS endpoint=GATEWAY
PASS one PQC mTLS CONNECT-IP tunnel: L3 end-to-end TCP/TLS + selective L7 HTTPS inspection
```

四条独立 TLS 会话（外层、L3 业务、L7 业务、L7 后端）的双方日志均显示 `group=Some("X25519MLKEM768")`、`peer_signature=Some("mldsa44")`、`local_signature=Some("mldsa44")`。双目标 Capsule 黄金字节与逐字节接收测试、Clippy（`-D warnings`）均通过。

宿主机免密 sudo 尚未配置，普通用户直接 `cargo run` 的自动提权步骤仍会报需要密码；可使用前述手工 `sudo unshare --net ...` 命令运行，功能链路已通过容器内验证。

PoC 仅支持一个客户端、一条 CONNECT-IP stream、两个固定 IPv4/TCP 目标和带 Content-Length 的 HTTP/1.1 测试报文；MTU 1100。当前不是可部署的系统 VPN，不实现 Client 主机透明接管、IPv6、UDP、动态地址池、ADDRESS_REQUEST、PMTU 自适应、路由变更或动态域名证书签发，未进行第三方互通验证。

L3 Service 的 TCP 对端是 `10.200.0.11`，源 IP 保留。L7 Gateway→Service 是通过 veth 新建的真实 TCP 连接，Service 看到 Gateway 源 IP `10.10.1.1`，尚未实现绑定 Client 内网 IP。各角色仍在同一进程，尚未验证跨主机部署。
