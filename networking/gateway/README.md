# 核心机制

以 Firezone 的 WireGuard L3 路径为例，Gateway 先作为外层 UDP 的接收端，在用户态解密并检查内部 IP 包，再通过 Linux TUN 将其交回内核转发。下文 PoC 使用 QUIC / CONNECT-IP 承载隧道，其 L3 分支也采用“用户态解封装 → TUN → 内核转发”的方式。

```text
公网报文到达物理网卡
    ↓
Linux 内核处理外层 IP，查路由判断目标是否为本机
    ├─ 非本机 → IP 转发路径（需开启 forwarding 且规则允许）
    │              → 防火墙 / 必要的 NAT → 出口网卡
    │
    └─ 是本机（隧道报文走此分支）
    ↓
本地协议栈处理 UDP，按地址和端口匹配 UDP socket
    ↓
交给用户态 Gateway
    ↓
WireGuard 校验、解密，得到内部 IP 包
    ↓
Gateway 检查资源授权、协议/端口，必要时做地址转换
    ↓
写入 TUN fd
    ↓
Linux 将其视为从 tun-firezone 收到的 IP 包
    ↓
内核查路由，判断内部目标 IP 是否为本机地址
    ├─ 是本机 → 本地协议栈 → 本地 socket
    │
    └─ 非本机 → IP 转发路径（需开启 forwarding 且规则允许）
                    ↓
               防火墙 / 必要的 NAT
                    ↓
               出口网卡 → Service
```

关键是区分两次内核处理：**外层包的目标是 Gateway 本机，走本地投递；解密后的内部包经 TUN 注入后，内核按内部目标 IP 再决定本地投递还是转发。** 目标为远端 Service 时走转发路径；目标为 Gateway 本机地址时走本地协议栈，仍需通过 Gateway 的授权检查和内核相关规则。内核不会自动解开 UDP 载荷并继续转发，读取 socket 后如何处理由 Gateway 决定。

TUN 是 Linux 原生的虚拟三层网卡机制：用户态写 TUN fd，相当于向内核注入收到的 IP 包；用户态读 TUN fd，则取得内核从该网卡发出的 IP 包。回包经路由和反向 NAT（如有）进入 TUN，由 Gateway 读出、加密，再通过 UDP socket 发回 Client。

此 L3 路径只终止外层加密隧道，业务 TCP/TLS 仍由 Client 与 Service 维护；解密 WireGuard 不等于解密内部 HTTPS。下文 PoC 的 L7 分支则另行终止业务 TCP/TLS。

# 数据网关设计与 PQC PoC

## 1. 目标与范围

实现由 client、gateway、service 组成的数据访问系统。client 必须先通过 gateway 的 PQC mTLS 双向身份认证，才能使用代理隧道。gateway 按目标 IP 分流：普通流量保持 Client↔Service 端到端 TCP/TLS、直接转发 IP 包；指定目标的流量终止业务 HTTPS，读取 URL、Header 和正文，再通过独立的 PQC HTTPS 连接访问 service。

当前实现为 [quiche-poc](quiche-poc/README.md)，接入本地 `masque-rs` CONNECT-IP crate，提供 L3 转发和按目标 IP 解析 HTTPS 两条路径。

也可以用 [tokio-quiche](https://github.com/cloudflare/quiche/tree/master/tokio-quiche) 替换底层 quiche 驱动，但需适配其异步 API，并接入现有 CONNECT-IP 控制面、PQC mTLS 与 IP 分流逻辑。

| 功能 | 当前状态 |
| --- | --- |
| client ↔ gateway 外层 PQC mTLS | 已实现：TLS 1.3、ML-DSA-44 双向认证、X25519MLKEM768 混合密钥交换 |
| 内层业务 TLS 承载 | CONNECT-IP / DATAGRAM 中的 IPv4/TCP |
| gateway 解密业务 HTTPS 后转发 service | 已实现：网关可读取 HTTP，出站新建 PQC mTLS HTTPS 连接 |
| 地址分配与后端源 IP | quiche 静态分配隧道 IP；L3 路径保留该源 IP，L7 新连接的 Client 源 IP bind 仍待实现 |
| UDP / DNS 代理 | 目标设计，尚未实现 |
| CONNECT-IP | quiche-poc 已实现最小静态 IPv4/TCP 子集；L3 经 TUN / 内核路由，L7 接入 smoltcp；无 Client 主机透明接管 |

PoC 只处理固定目标和带 Content-Length 的 HTTP/1.1 测试请求。地址、域名、算法和测试报文固定在 `quiche-poc/config/`。当前没有系统透明接管、Fake-IP、动态证书签发或多网关高可用。

## 2. 总体架构

```mermaid
flowchart LR
    C("Client<br/>10.200.0.11"):::endpoint
    G("Gateway<br/>Verify PQC mTLS · Decapsulate IP<br/>Route by destination IP"):::tunnel
    L3("L3 · 10.10.1.20<br/>TUN → Kernel IP forwarding<br/>Preserve end-to-end TCP/TLS"):::l3
    L7("L7 · 10.10.1.21<br/>Terminate TCP/TLS · Read HTTP<br/>URL · Headers · Body"):::l7
    S("Service<br/>Separate network namespace<br/>Linux TCP + PQC mTLS"):::endpoint

    C <-->|"Outer PQC mTLS<br/>CONNECT-IP / HTTP/3 / QUIC / UDP<br/>Complete IPv4/TCP packets"| G
    G <--> L3
    G <--> L7
    L3 <-->|"veth · Original application TCP/TLS<br/>Client ↔ Service"| S
    L7 <-->|"veth · New PQC mTLS HTTPS connection<br/>Gateway ↔ Service"| S

    classDef endpoint fill:#EFF4FF,stroke:#2563EB,stroke-width:2px,color:#1E3A8A,rx:14,ry:14
    classDef tunnel fill:#EAF1FF,stroke:#2563EB,stroke-width:2px,color:#1D4ED8,rx:14,ry:14
    classDef l3 fill:#E8F6F3,stroke:#0D9488,stroke-width:2px,color:#115E59,rx:14,ry:14
    classDef l7 fill:#FFF3E6,stroke:#D97706,stroke-width:2px,color:#92400E,rx:14,ry:14
    linkStyle 0 stroke:#2563EB,stroke-width:2px
    linkStyle 1,3 stroke:#0D9488,stroke-width:2px
    linkStyle 2,4 stroke:#D97706,stroke-width:2px
```

上图为 quiche-poc。两个目标共享一条 CONNECT-IP 隧道，分流规则在建连前固定。L3 分支的 TCP 握手、ACK、窗口与重传由 Client 和 Service 维护，Gateway 仅转发完整 IP 包；L7 分支则由 Gateway 维护内部 TCP 状态并解密业务 TLS。Client 及 L7 Gateway 使用 smoltcp，Service 使用独立网络空间中的 Linux TCP 栈。

| 会话 | 两端与作用 | 认证及算法 |
| --- | --- | --- |
| 外层隧道，两条路径共用 | client ↔ gateway；QUIC / CONNECT-IP | TLS 1.3、双向 ML-DSA-44 证书及握手签名、X25519MLKEM768 |
| L3 内层业务 HTTPS | client ↔ service；Gateway 不参与业务 TLS | 此 PoC 同样强制上述 PQC mTLS |
| L7 内层业务 HTTPS | client ↔ gateway；Gateway 出示业务域名证书 | 同上 |
| L7 后端 HTTPS | gateway ↔ service；新建 TCP/TLS 连接 | 独立的上述 PQC mTLS 会话 |

ML-KEM 用于密钥建立，ML-DSA 用于身份认证签名；数据由 TLS/QUIC 协商的对称 AEAD 算法加密。QUIC 使用 TLS 1.3 握手派生密钥，外层数据由 QUIC 包保护机制加密。

### 2.1 三个组件的职责

| 组件 | 当前职责 |
| --- | --- |
| client | 验证 gateway 证书、提供自身证书；建立 CONNECT-IP，在隧道内发起 HTTPS，读取响应 |
| gateway | 验证 client 身份，分配地址、通告路由；按目标 IP 将完整 IP 包送入 TUN 或 L7 TCP/TLS 终止路径 |
| service | L3 直接认证 client，L7 认证 gateway；检查 HTTP 请求并返回 200 / hello |

CA 是证书签发与信任基础设施，不是常驻的第四个组件。`cargo run` 入口调用 OpenSSL 生成临时 CA 和端点证书，将私钥通过进程环境注入；私钥不落盘、不输出。

### 2.2 先认证，再放行业务

```text
Create QUIC server connection state (quiche::accept)
  → Exchange handshake packets; verify peer certificates, identities and ML-DSA signatures
  → Complete outer mTLS handshake (is_established)
  → Accept authorized CONNECT-IP
  → Negotiate addresses and routes; complete inner TCP handshake over IP datagrams
  → L3: Forward IP packets via TUN / kernel routing to Service; Client and Service complete application mTLS
  → L7: Gateway terminates inner TCP/TLS, reads HTTP, then opens a new connection to Service
```

`quiche::accept()` 本身只创建连接状态，不表示认证成功。服务端配置 `PEER | FAIL_IF_NO_PEER_CERT`，要求客户端证书并验证信任链；只有外层握手完成后，才创建 HTTP/3 连接并处理 CONNECT。PoC 不启用 0-RTT 或会话恢复。

## 3. 身份认证与证书

### 3.1 PQC mTLS

- 所有演示 TLS 会话均固定为 TLS 1.3，密钥交换组仅允许 `X25519MLKEM768`，握手签名仅允许 `mldsa44`。
- 根 CA 和 client、gateway、service 端点证书均使用 ML-DSA-44；每个端点使用独立密钥，并配置相应证书用途。
- 双方使用预置信任的 CA 验证证书链、有效期和用途；TLS 客户端还校验证书 SAN 与预期服务名称。
- gateway 外层名称为 `gateway.demo.test`；当前客户端身份为 `client.demo.test`。后续以已认证身份映射源 IP 和访问权限。
- 不能仅凭“对端提供了证书”就放行；信任链和握手签名验证必须成功。

### 3.2 网关终止业务 HTTPS

client 的业务 HTTPS 使用 `examole.com` 作为 SNI 和证书校验名称。gateway 测试证书包含 `gateway.demo.test` 与 `examole.com` 两个 SAN，client 信任对应测试 CA，因此允许 gateway 作为业务 TLS 服务端。

gateway 在内存中解密 HTTP，然后作为 TLS 客户端建立另一条到 service 的连接。后端校验名称为 `examole.com`，校验证书链与名称。上述为 L7 路径；L3 路径中，Client 直接与 Service 建立业务 TLS，网关不参与。

私钥材料只经内存、匿名管道及显式注入的环境变量传递，不硬编码、不提交到仓库、不输出到日志。证书轮换、吊销与动态域名证书签发留待后续设计。

## 4. 加密连接与代理协议

### 4.1 CONNECT-IP 控制面与数据面

| 平面 | 实现 |
| --- | --- |
| 控制面 | 扩展 CONNECT，`:protocol=connect-ip`；可靠 stream DATA 传 ADDRESS_ASSIGN / ROUTE_ADVERTISEMENT Capsule |
| 数据面 | QUIC DATAGRAM：Quarter Stream ID 0、Context ID 0、完整 IPv4/TCP 包 |

quiche-poc 通过 `masque-rs = { path = "../masque-rs" }` 引用本地最小库。外层 PQC mTLS 完成后，client 请求 `/.well-known/masque/ip/*/*/`，gateway 分配 `10.200.0.11/32` 并通告 `10.10.1.20/32`（L3）和 `10.10.1.21/32`（L7）的 TCP 路由。client 验证控制 Capsule 后，双方才收发 IP 包。

L3 的 `10.200.0.11:40000 → 10.10.1.20:443` 由 Client smoltcp 与 Service Linux TCP 栈建连；Gateway 通过真实 TUN / veth 转发。L7 目标为 `10.10.1.21:443`，由 Gateway smoltcp 接收并终止业务 TLS。QUIC DATAGRAM 保留 IP 包边界、不负责重传；内层 TCP 负责可靠交付。控制 Capsule 则通过可靠 stream 传输，支持跨 DATA 帧的增量解析。IPv4 MTU 固定 1100，以适配 QUIC 初始数据报预算。

该实现仅演示一个客户端、一条 stream、两个静态 IPv4/TCP 目标。TUN、veth、静态路由和 IP forwarding 均在隔离网络空间内配置，不修改宿主机网络。它不是完整 VPN，不包含 IPv6、UDP、动态地址池、ADDRESS_REQUEST 或 PMTU 自适应，也尚未进行第三方互通验证。

### 4.2 目标选择与出站连接

CONNECT-IP `:authority` 为 `gateway.demo.test`，逻辑业务目标在 IP 包中表达。实际后端 service socket 地址由 PoC 固定配置或启动时传入，不需要 DNS。L3 目标直接转发原始 IP 包到 Service；L7 目标由 Gateway 完成内层 TLS 握手并读取请求后，新建到 Service 的 TCP/TLS 连接。

后续可以扩展真实目标 IP、端口和客户端授权映射。专属源 IP 由 gateway 根据已认证客户端身份选择，在创建出站连接时 bind，不允许由 client 任意指定；这与是否采用 CONNECT-IP 无关。

UDP/DNS 需另行增加数据报承载，例如 CONNECT-UDP；当前代码尚未实现 UDP 代理或自定义 UDP 帧协议。

### 4.3 CONNECT-IP 库能力核对

当前固定 `quiche = "=0.30.1"`。quiche 提供 QUIC、HTTP/3、Extended CONNECT 和 QUIC DATAGRAM 底层接口，CONNECT-IP 的地址分配、路由通告 Capsule 和 IP 转发由本地代码补齐。

独立 [masque-rs/](masque-rs/README.md) crate 实现最小 CONNECT-IP 子集，由 quiche-poc 通过本地 path 依赖接入。参考了 [Kotodian/masque-rs](https://github.com/Kotodian/masque-rs) 的协议组织与 RFC 格式，没有整体引入其服务端。TUN/IP 转发及按目标选择的 TCP/TLS 终止逻辑位于 quiche-poc。

## 5. 源 IP 地址池与网络要求（待实现）

以下保留后端出站专属源 IP 的目标设计。quiche-poc 的 CONNECT-IP 已静态分配隧道内地址 `10.200.0.11`，这不等于 gateway 新建到 service 的连接已绑定该地址。L3 路径已保留 Client 源 IP；L7 新连接尚未执行 Client 源 IP bind，quiche 后端看到 Gateway veth 地址 `10.10.1.1`；下述命令仅为后续设计示例。

### 5.1 地址分配

为客户端规划独立、无冲突的地址池。目标设计使用 `10.200.0.0/24`，示例客户端 A 分配 `10.200.0.11`。

```text
客户端证书身份 A → 10.200.0.11 → 允许访问的目标 IP、端口和协议
```

最小实现可使用静态映射。后续动态分配时，需要处理地址唯一性、租约持久化、会话存续与回收，避免地址过早复用。

### 5.2 网关本地地址处理

不需要为每个客户端逐条增加接口 `/32` 地址。Linux 网关可通过一条 `local` 路由将专用地址池设为本地交付范围：

```bash
# 在 gateway 所在网络命名空间中配置，以下为设计示例。
ip route add local 10.200.0.0/24 dev lo table local
```

在标准 Linux 路由规则下，这也允许普通 IPv4 socket 绑定池内地址；demo 应验证实际部署环境的绑定与回包交付行为。

注意：`ip addr add 10.200.0.1/24 dev lo` 只添加 `10.200.0.1` 这一个接口地址，不等于添加整个地址池。

### 5.3 出站 socket

网关服务进程在访问内网时调用：

```text
TCP：socket(SOCK_STREAM)
     → bind(客户端分配 IP, 源端口 0)
     → connect(目标 IP, 目标端口)
     → 双向转发

UDP：socket(SOCK_DGRAM)
     → bind(客户端分配 IP, 源端口 0)
     → connect(固定 DNS 目标)
     → 收发 UDP 数据报
```

源端口 0 表示由内核分配。UDP 的 `connect()` 只设置默认对端并限定接收对端，不建立 TCP 式握手。

这是 gateway 发起的新连接，不保留 client 原始 TCP 连接或源端口，也不依赖 NAT 改写。HTTPS 在 TCP connect 成功后，由 gateway 发起独立的 PQC TLS 握手，再转发已解密的 HTTP 请求。

### 5.4 出站与回程

- gateway 必须有到 service 网段的出站路由。
- service 或内网路由器必须有到客户端地址池的回程路由，下一跳为 gateway 的内网接口地址。
- 网络设备和部署平台必须允许 gateway 发出以该地址池为源地址的报文。
- 地址池不与真实后端网段、网关入口或客户端本地网络重叠。
- 多网关部署时需要划分地址池或维护地址归属路由，保证回包回到持有连接的网关。

例如，demo 的 service 可配置以下回程路由：

```bash
# 在 service 所在网络命名空间中配置。
ip route add 10.200.0.0/24 via 10.10.1.1
```

以上命令是部署设计示例，编写本文档不会实际修改主机网络。

## 6. DNS 与目标选择（待实现）

当前测试使用固定地址，不执行 DNS 查询或 UDP 转发。以下为后续 DNS 接入设计。


DNS 解决“域名对应哪个地址”，代理连接解决“如何经由网关访问该地址”。两者独立且可以组合。

- 内网 DNS 返回真实内网 IP，不把所有内网域名统一改成 gateway IP。
- client 获取真实目标 IP 后，将其写入加密连接中的代理请求。
- 直接访问内网 IP 时，也可以使用同样的代理请求，不要求先查询 DNS。
- 内网域名按明确后缀选择内网 DNS，上游 DNS 的地址通过配置预置，避免解析依赖循环。
- 外网域名（例如 GitHub）按独立策略选择其他出口，不默认通过本数据网关。
- gateway 独立执行目标授权，不能仅依赖 client 的分流结果。

后续 DNS 用例先验证小报文 UDP 查询；完整 DNS 行为还应支持 UDP 响应截断后的 TCP 回退。

## 7. 当前 PoC 的运行与验证

### 7.1 运行方式

进入 `quiche-poc/` 执行 `cargo run`，即可生成临时证书并运行完整 happy path，无需 Python 或手工启动其他角色。三个角色及驱动线程运行于一个 demo 进程中，Gateway 与 Service 使用独立网络空间。

外层使用 loopback 随机 UDP 端口；L3 目标为 `10.10.1.20:443`，L7 目标为 `10.10.1.21:443`，后者新建连接到 Service `10.10.1.20:8443`。

需要 Linux 及 `sudo unshare --net <binary>` 权限，程序自动配置隔离网络、TUN、veth 和路由。构建工具、OpenSSL 路径及手工 sudo 命令见 [quiche-poc README](quiche-poc/README.md)。尚未验证跨主机部署。

### 7.2 Happy path

1. 准备 ML-DSA CA 和三方证书，启动三个角色，配置隔离网络、TUN、veth 及静态回程路由。
2. Client 与 Gateway 完成外层 PQC mTLS，认证通过后才处理 CONNECT。
3. 在同一 CONNECT-IP 隧道中协商两个目标；Client 分别请求两个 IP。
4. L3：Gateway 将原始 IP 包交给 TUN / 内核路由；Client 直接验证 Service 证书，Service 验证 Client 身份并检查其源 IP 为 `10.200.0.11`。
5. L7：Gateway 接管业务 TCP/TLS，读取已知测试 URL、Header、正文，再与 Service 完成独立 PQC mTLS 并转发；Client 校验业务对端确为 Gateway。
6. 两次请求均返回 `200 / hello`。

2026-12-05 已在本机临时特权容器内关闭外网，实测 quiche 完整 TUN / veth / 独立 Service 网络空间链路并输出 PASS：两次请求均返回 200，L3 Service 看到 `10.200.0.11:40000` 并认证 Client，L7 Service 看到 Gateway 的 `10.10.1.1` 并认证 Gateway；Client 校验了两条路径不同的实际业务证书。四条 TLS 会话的双方日志均确认 `X25519MLKEM768` 与 `mldsa44`。双目标 Capsule 黄金字节、逐字节接收与 Clippy 检查均通过。

宿主机免密 sudo 仍未配置；直接 `cargo run` 的自动提权依赖该设置，也可手工执行 quiche README 中的 sudo 命令。

L7 后端出站 Client 源 IP bind、DNS、Client 主机透明接管与跨主机部署仍未实现或验证。

### 7.3 代码入口

`quiche-poc/` 目录结构：

```text
src/
├── main.rs                 # 启动
├── client.rs               # HTTPS 请求端
├── gateway.rs              # TLS 终止、HTTP 读取、后端转发
├── service.rs              # 后端 HTTPS
└── common/
    ├── credentials.rs      # 临时证书准备，私钥不落盘
    ├── transport.rs        # 接入本地 CONNECT-IP crate
    ├── tls.rs              # PQC mTLS
    └── http.rs             # 最小 HTTP 报文处理
config/                     # 固定参数、证书扩展
```

另有 `common/netstack.rs`（TCP endpoint）、`common/ip.rs`（Client 包复用）与 `common/tun.rs`（隔离网络 / TUN / veth / 路由），`gateway.rs` 中按目的 IP 分流。独立 `masque-rs/src/lib.rs` 负责 CONNECT-IP 会话与数据报，`masque-rs/src/capsule.rs` 负责控制 Capsule。

## 8. 参考资料


- [TLS 1.3：RFC 8446](https://www.rfc-editor.org/rfc/rfc8446.html)
- [证书链验证：RFC 5280](https://www.rfc-editor.org/rfc/rfc5280.html)
- [Linux bind(2)](https://man7.org/linux/man-pages/man2/bind.2.html)
- [Linux ip(7)](https://man7.org/linux/man-pages/man7/ip.7.html)
- [Linux ip-route(8)：local 路由](https://man7.org/linux/man-pages/man8/ip-route.8.html)
- [Linux ip-address(8)](https://man7.org/linux/man-pages/man8/ip-address.8.html)

- [CONNECT-IP：RFC 9484](https://www.rfc-editor.org/rfc/rfc9484.html)
- [HTTP Datagrams / Capsule Protocol：RFC 9297](https://www.rfc-editor.org/rfc/rfc9297.html)
- [smoltcp](https://github.com/smoltcp-rs/smoltcp)
