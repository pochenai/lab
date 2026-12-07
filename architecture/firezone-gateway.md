# Firezone Gateway：从 Linux 和协议理解架构

Firezone Gateway 将远程 Client 的 IP 流量通过加密隧道接入资源所在网络，并按资源授权决定是否放行。当前实现是在 **Linux 用户态处理 WireGuard 和访问控制，再通过 TUN 将内部 IP 包交给内核转发**。

## 1. 核心模型与边界

```text
Client 应用 → 内部 IP 包 → WireGuard 加密隧道 → Gateway
                                               ↓
                                    解密、资源授权、必要的地址转换
                                               ↓
                                    TUN → Linux 转发 → Service
```

- **L3 隧道**：承载完整 IP 包，外层使用 UDP。运行在 UDP 之上，不等于提供 L4 代理能力。
- **隧道加密在 Gateway 终止**：Gateway 解密 WireGuard，取得内部 IP 包。
- **普通业务 TCP/TLS 不在 Gateway 终止**：TCP 握手、ACK、窗口和重传，以及业务 TLS 会话，仍由 Client 与 Service 维护。
- **检查端口、维护 NAT 不等于 TCP termination**：Gateway 没有为普通转发业务另建一条到 Service 的 TCP 连接。
- **资源侧需要可达性与回程路径**：Gateway 必须能访问 Service；回包通过路由或 SNAT/masquerade 返回 Gateway。
- **外层加密只保护到 Gateway**：Gateway → Service 是否加密取决于内部业务协议；内部 HTTPS 仍是 TLS 密文。

## 2. 数据路径：组件、协议与 Linux 能力

下图针对已建立 WireGuard 会话后的数据报文。握手报文由连接和协议层内部处理，响应通过 UDP 发回，不写入 TUN。

```text
物理网卡收到公网报文
    │
    │ 【外层 IP / UDP，由 Linux 内核处理】
    │ 查路由判断目标：非本机走转发路径；本机走本地投递
    │ 隧道报文目标为 Gateway 本机，按地址和端口匹配 UDP socket
    ▼
UDP socket 收到 WireGuard 报文
    │
    │ 【Linux 能力：UDP socket 收包】
    │ Sockets：通过 socket I/O 取得 UDP 载荷，保存缓冲和队列
    │ 此时载荷仍是 WireGuard 报文
    ▼
snownet：找到对应 Connection，识别传输路径
    │
    │ 【连接与路径管理】
    │ 关联 Peer、直连/Relay 路径及 WireGuard Tunnel
    ▼
sanstun：找到会话，检查计数器，准备解密
    │
    │ 【WireGuard 协议】
    │ 根据接收索引定位会话，准备密钥和防重放检查
    ▼
CryptoWorkers：执行解密
    │
    │ 【WireGuard 密码运算，用户态执行】
    │ 使用会话密钥进行 ChaCha20-Poly1305 验证与解密
    │ Linux 提供线程调度能力，协议计算由用户态库完成
    ▼
sanstun / snownet：提交解密结果
    │
    │ 【WireGuard 协议】
    │ 确认会话仍有效，完成防重放检查并更新状态
    ▼
得到内部 IP 包
    │
    │ 【内层业务 TCP/IP】
    │ 例如：[内部 IP 头][TCP 头][业务 TLS 密文]
    ▼
GatewayState / ClientOnGateway
    │
    │ 【Firezone 资源访问控制 + IP/L4 字段处理】
    │ 检查 Client 源 IP、资源权限、协议和端口
    │ 必要时改写地址/端口，维护 NAT 和流量状态
    │ 不接管普通业务 TCP，不解密内部 TLS
    ▼
Io::queue_tun(packet)
    │
    ▼
Device：累积并排队 PacketBatch
    │
    ▼
tun.sender() → channel → tun-linux 写线程
    │
    │ 【用户态程序内部机制】
    │ Rust 队列、批处理、线程间通信
    │ 此处没有增加新的网络协议封装
    ▼
writev(TUN fd)
    │
    │ 【Linux 能力：TUN 虚拟三层网卡】
    │ 将内部 IP 包注入内核，视为从 tun-firezone 收到
    ▼
Linux IP 网络栈查路由
    ├─ 目标为本机 → 本地协议栈 → 对应本地 socket
    │
    └─ 目标为远端 Service
            │
            │ 【Linux 能力：IP forwarding / Netfilter / NAT】
            │ 开启转发且规则允许时，执行转发与必要的 NAT
            ▼
        出口网卡
            │
            │ 【资源侧网络：内部业务 IP 包】
            │ 已没有外层 WireGuard 封装
            ▼
        Service
            │
            │ 【Service 的 TCP/IP 栈与应用】
            │ TCP 处理、业务 TLS 解密、应用请求处理
```

这个图表达的是处理顺序；实际代码由 `tunnel` 驱动状态机，并将加解密任务交给 worker，不是每个组件各运行一个独立进程。

### 两次进入内核，处理的是两个不同的 IP 包

| 阶段 | 内核处理对象 | 行为 |
| --- | --- | --- |
| 公网收包 | 外层 IP / UDP，目标为 Gateway | 本地投递给 UDP socket，由用户态读取 |
| 写入 TUN 后 | 内部 IP，目标为 Service 或本机 | 再查路由，决定本地投递还是转发 |

**内核不会自动解开 UDP 载荷并继续转发。** socket 收包后，是否解密、丢弃、改写或注入 TUN，由 Gateway 用户态程序决定。这是正常 UDP 本地投递，不需要额外拦截流量。

### TUN 的读写方向

TUN 是 Linux 原生能力，不是将普通 socket 封装出来的虚拟接口。程序打开 `/dev/net/tun`，通过 `TUNSETIFF` 等操作关联设备，再读写其 fd。

| 用户态动作 | 内核视角 | 本系统用途 |
| --- | --- | --- |
| 写 TUN fd | 从虚拟网卡收到 IP 包 | 将 Client 的内部包注入内核 |
| 读 TUN fd | 内核从虚拟网卡发出 IP 包 | 取得发回 Client 的包 |

实际 Linux 实现还处理 `virtio_net_hdr` 和分段卸载元数据，上层仍以 `IpPacket` 为单位处理。

回程为：Service → Linux 路由/反向 NAT（如有）→ TUN → Gateway 读取 → 反向地址转换、封装加密 → UDP socket → Client。IP forwarding 是内核能力，不需要用户态逐包调用 `forward()`。

## 3. 组件的抽象、状态和接口

`snownet` 是围绕 WireGuard 构建的连接与路径管理层；`sanstun` 才是当前使用的 WireGuard 协议实现。WireGuard 是协议，用户态或内核态是实现位置；`sanstun` 是 Gateway 调用的库，不是独立服务。

| 组件 | 主要状态 | 接口或处理能力 |
| --- | --- | --- |
| `gateway::Eventloop` | 隧道、时钟、Portal channel、DNS 任务、设备管理器 | 接收授权和资源配置，驱动隧道、DNS、超时与退出 |
| `tunnel::Tunnel<GatewayState>` | `GatewayState`、`Io`、调度状态 | `poll_next_event()`、`next_timeout()`；把 I/O 和协议逻辑串起来 |
| `GatewayState` | Peer 集合、`snownet::Node`、流量跟踪、待处理事件 | `create_authorization()`、`handle_network_input()`、`handle_peer_batch()`、`handle_tun_input()` |
| `ClientOnGateway` | 每个 Client 的隧道 IP、资源及有效期、过滤规则、DNS/NAT 映射 | 校验源 IP、目标资源和协议/端口，正反向地址转换 |
| `snownet::Node / Connection` | Peer 连接、候选地址、ICE/Frostlink Agent、Relay、WireGuard Tunnel | `upsert_connection()`、`encapsulate()`、`begin_decapsulate()`、`commit_decrypted()`、`poll_transmit()` |
| `sanstun::Interface` | 本端静态密钥、索引、握手时间戳记录、Cookie 和限流状态 | `new_tunnel()` 创建对端协议状态，`receive()` 解析和初步验证报文 |
| `sanstun::Tunnel / Session` | 握手状态、收发密钥、计数器、防重放窗口、定时器 | 握手、密钥派生、准备加解密、提交解密结果、更新会话 |
| `tunnel::Io / Sockets / CryptoWorkers` | UDP I/O、任务 channel、缓冲、待发送报文、加解密任务 | 执行网络收发，调度密码运算，汇集结果 |
| `Device` | 当前包批次、待发送队列、TUN 抽象对象 | `queue()`、`flush_batch()`、`poll_flush()` |
| `tun` | trait 本身不保存状态；定义批次与 channel 类型 | `sender()`、`receiver()`、`name()`，统一跨平台接口 |
| `tun-linux` | TUN fd、收发线程、channel、offload 状态 | 实际读写 Linux TUN，将其适配成 `tun::Tun` |
| Linux 网络栈 | 网卡地址、路由、防火墙规则、NAT/conntrack 等 | 本地投递、IP 转发、地址转换和网卡收发 |

`GatewayTunnel = Tunnel<GatewayState>`。不要与 `sanstun::Tunnel` 混淆：前者是数据面运行引擎，后者是某个 Peer 的 WireGuard 协议状态。

`tunnel-proto`、`snownet`、`sanstun` 采用 Sans-I/O 设计：**有协议状态，但不直接操作真实 socket/TUN，也不自行读取系统时钟**。调用方输入报文、配置和时间，再执行它们产生的报文、任务或事件。

## 4. 公钥、握手与路径建立

### 认证与密钥

1. Client 和 Gateway 分别本地创建 WireGuard 密钥对，将公钥通过经过认证的 Portal 控制连接提交；私钥保留本地。
2. Client 请求资源访问，Portal 检查权限，向 Gateway 下发 Client 公钥、配对 PSK、资源授权及连接参数。
3. Gateway 安装授权并确认后，Portal 向 Client 下发 Gateway 公钥、同一个 PSK 及连接参数。
4. 双方执行 WireGuard 握手，交换临时公钥，使用 X25519、PSK 和握手上下文派生两个方向的传输密钥。
5. 会话密钥不直接传输；后续使用 ChaCha20-Poly1305 保护数据，通过计数器和防重放窗口检查报文。

PSK 是 Pre-Shared Key，即握手前双方已有的相同秘密，是派生会话密钥的一项输入。Portal 是设备身份与公钥关联的信任来源；WireGuard 验证对端的密钥持有关系，资源权限由 Firezone 另行控制。

Client → Gateway 数据隧道不是 TLS/mTLS。代码中 Client → Portal 可以使用可选 mTLS，那是另一条控制连接。

### 为什么需要路径管理

如果 Gateway 有固定公网地址且 UDP 端口可达，直接配置端点即可简化连接。Firezone 还支持 Gateway 在 NAT/防火墙后、不预设入站端口映射的部署：

- Portal 协调应连接的 Gateway 和连接参数。
- ICE 或 Frostlink 管理候选路径、探测连通性；STUN 用于相关地址发现和检查。
- TURN/Relay 提供中继路径。经 Relay 时，WireGuard 加密端点仍是 Client 与 Gateway。

公网路由只能把报文送到公网地址所在网络，不能自动解决 NAT 映射和防火墙放行；路径机制也不保证在任意网络限制下都能成功。

## 5. WireGuard 报文类型与分发

WireGuard 报文开头 4 字节是小端编码的类型字段（1 字节类型、3 字节保留零）。这是 UDP 载荷中的 WireGuard 头；经 Relay 传输时，可能还需先去掉中继封装。

| 类型 | 开头 4 字节（十六进制） | 报文 | 作用 |
| --- | --- | --- | --- |
| 1 | `01 00 00 00` | Handshake Initiation | 发起握手，携带临时公钥、加密的静态公钥和时间戳等 |
| 2 | `02 00 00 00` | Handshake Response | 响应握手，携带临时公钥、收发索引和认证信息等 |
| 3 | `03 00 00 00` | Cookie Reply | 抗 DoS 机制相关，要求发送方证明能接收来源地址上的响应 |
| 4 | `04 00 00 00` | Transport Data | 使用会话密钥保护内部 IP 包；keepalive 也使用此类型 |

### 具体报文示例

直连示例：Client `192.0.2.10:50000`，Gateway `198.51.100.20:51820`。以下采用黑白报文字段图：字段紧贴、竖线分隔，下方尺寸线标注封装范围，宽度不按比例；省略以太网头和 NAT。**UDP payload 就是完整 WireGuard 报文。** `B` 表示字节，地址和索引均为示意值。

图中的“消息认证码”（MAC，Message Authentication Code）用于密码学校验，不是以太网的 MAC 地址。

**类型 1：Client → Gateway，握手发起；WireGuard 共 148 B。**

![WireGuard 类型 1：握手发起](assets/firezone-gateway/type-1.svg)

<details>
<summary>Mermaid 源码</summary>

```text
block-beta
    columns 6
    IP["IPv4 头<br/>192.0.2.10 → 198.51.100.20"]
    UDP["UDP 头<br/>50000 → 51820"]
    WG["type=1<br/>sender=17<br/>8 B"]
    E["临时公钥<br/>32 B"]
    ENC["加密静态公钥 48 B<br/>加密时间戳 28 B"]
    MAC["消息认证码<br/>MAC1 / MAC2 · 各 16 B"]
    OUTER["外层 IPv4 / UDP 封装"]:6
    space:2 INNER["UDP payload：内层 WireGuard 报文"]:4
    style OUTER fill:transparent,stroke:#000000,stroke-width:1px,clip-path:inset(2px -2px -2px -2px)
    style INNER fill:transparent,stroke:#000000,stroke-width:1px,clip-path:inset(2px -2px -2px -2px)
```

</details>

**类型 2：Gateway → Client，握手响应；WireGuard 共 92 B。**

![WireGuard 类型 2：握手响应](assets/firezone-gateway/type-2.svg)

<details>
<summary>Mermaid 源码</summary>

```text
block-beta
    columns 6
    IP["IPv4 头<br/>198.51.100.20 → 192.0.2.10"]
    UDP["UDP 头<br/>51820 → 50000"]
    WG["type=2<br/>sender=42 / receiver=17<br/>12 B"]
    E["临时公钥<br/>32 B"]
    AUTH["空载荷认证标签<br/>16 B"]
    MAC["消息认证码<br/>MAC1 / MAC2 · 各 16 B"]
    OUTER["外层 IPv4 / UDP 封装"]:6
    space:2 INNER["UDP payload：内层 WireGuard 报文"]:4
    style OUTER fill:transparent,stroke:#000000,stroke-width:1px,clip-path:inset(2px -2px -2px -2px)
    style INNER fill:transparent,stroke:#000000,stroke-width:1px,clip-path:inset(2px -2px -2px -2px)
```

</details>

**类型 3：Gateway → Client，Cookie Reply；WireGuard 共 64 B，非握手必经。**

![WireGuard 类型 3：Cookie Reply](assets/firezone-gateway/type-3.svg)

<details>
<summary>Mermaid 源码</summary>

```text
block-beta
    columns 5
    IP["IPv4 头<br/>198.51.100.20 → 192.0.2.10"]
    UDP["UDP 头<br/>51820 → 50000"]
    WG["type=3<br/>receiver=17<br/>8 B"]
    NONCE["Nonce<br/>24 B"]
    COOKIE["加密 Cookie + 标签<br/>32 B"]
    OUTER["外层 IPv4 / UDP 封装"]:5
    space:2 INNER["UDP payload：内层 WireGuard 报文"]:3
    style OUTER fill:transparent,stroke:#000000,stroke-width:1px,clip-path:inset(2px -2px -2px -2px)
    style INNER fill:transparent,stroke:#000000,stroke-width:1px,clip-path:inset(2px -2px -2px -2px)
```

</details>

**类型 4：Client → Gateway，业务数据。**

![WireGuard 类型 4：加密数据](assets/firezone-gateway/type-4.svg)

<details>
<summary>Mermaid 源码</summary>

```text
block-beta
    columns 5
    IP["IPv4 头<br/>192.0.2.10 → 198.51.100.20"]
    UDP["UDP 头<br/>50000 → 51820"]
    WG["type=4 / receiver=42<br/>counter=7<br/>16 B"]
    ENC["加密载荷<br/>内部 IP 包 + 填充"]
    TAG["认证标签<br/>16 B"]
    OUTER["外层 IPv4 / UDP 封装"]:5
    space:2 INNER["UDP payload：内层 WireGuard 报文"]:3
    style OUTER fill:transparent,stroke:#000000,stroke-width:1px,clip-path:inset(2px -2px -2px -2px)
    style INNER fill:transparent,stroke:#000000,stroke-width:1px,clip-path:inset(2px -2px -2px -2px)
```

</details>

类型 4 解密、去除填充后得到内部业务包；通过授权检查后写入 TUN。内部 HTTPS 仍是 TLS 密文：

![解密后的内部业务 IP 包](assets/firezone-gateway/inner-ip.svg)

<details>
<summary>Mermaid 源码</summary>

```text
block-beta
    columns 3
    IP["内部 IPv4 头<br/>100.64.0.2 → 10.20.0.8"]
    TCP["TCP 头<br/>40000 → 443"]
    TLS["Payload：TLS 密文<br/>例如承载 GET /health"]
    INNER["内部业务 IP 包：写入 TUN 的内容"]:3
    style INNER fill:transparent,stroke:#000000,stroke-width:1px,clip-path:inset(2px -2px -2px -2px)
```

</details>

外层 IP/UDP 和 WireGuard 头不写入 TUN。若内部包是 TCP SYN，则没有 TLS 应用载荷；回程使用 Client 的接收索引 `17`、反向会话密钥和独立计数器。

### 接收与分发入口

```text
UDP socket 收到载荷
    ↓
GatewayState::handle_network_input()
    ↓
snownet::Node::begin_decapsulate()
    │ 处理 Relay 封装、路径探测消息等（如有）
    │ 将需要处理的 WireGuard 报文交给下层
    ↓
sanstun::Interface::receive()
    │ 按开头 4 字节和报文长度解析，执行相应的初步校验
    ├─ 类型 1 → 按发起方静态公钥查找 Connection → 处理握手发起
    ├─ 类型 2 → 按索引关联 Tunnel → 处理握手响应
    ├─ 类型 3 → 按索引关联 Tunnel → 处理 Cookie
    └─ 类型 4 → 按索引关联 Tunnel / Session
                    ↓
               准备解密 → CryptoWorkers → 提交并验证结果
                    ↓
               内部 IP 包 → 授权/过滤/NAT → TUN
```

**识别类型不等于认证成功。** 报文仍需经过相应的格式、密码校验和防重放检查。类型 1～3 在协议层内部处理，不作为业务包写入 TUN；类型 4 中的 keepalive 或内部控制消息也不会作为普通业务 IP 包转发给 Service。

## 6. 如果换成内核 WireGuard

外层 IP/UDP 仍然由 Linux 处理。不同的是，UDP 报文在内核中交给 WireGuard 模块，不再由用户态读取并解密：

```text
物理网卡
    ↓
Linux 外层 IP / UDP，本地投递
    ↓
内核 WireGuard：握手、认证、解密、防重放
    ↓
内部 IP 包作为从 wg0 收到的包进入网络栈
    ↓
Linux 路由
    ├─ 本机 → 本地协议栈 / socket
    └─ 非本机 → 转发 / 防火墙 / 必要的 NAT → 出口网卡 → Service
```

此时无需用户态再写 TUN fd。但现有 Firezone 用户态资源过滤、域名 NAT 和流量跟踪不能自动迁移，需要转为内核规则或重新设计处理路径；WireGuard 的 `AllowedIPs` 不能完整替代资源授权体系。

## 7. 源码入口

以下路径相对于 Firezone 仓库：

| 关注点 | 位置 |
| --- | --- |
| 应用编排与 Portal 授权消息 | `rust/gateway/src/eventloop.rs` |
| 数据面主循环与解密后写 TUN | `rust/libs/connlib/tunnel/src/lib.rs` |
| Gateway 协议与权限状态 | `rust/libs/connlib/tunnel-proto/src/gateway.rs` |
| 每个 Client 的过滤与地址转换 | `rust/libs/connlib/tunnel-proto/src/gateway/client_on_gateway.rs` |
| 路径、连接与 WireGuard 会话集成 | `rust/libs/connlib/snownet/src/node.rs` |
| 加解密任务调度 | `rust/libs/connlib/tunnel/src/io/crypto.rs` |
| TUN 入队与批处理 | `rust/libs/connlib/tunnel/src/io/device.rs` |
| 跨平台 TUN 接口 / Linux 实际 I/O | `rust/libs/connlib/tun/src/lib.rs` / `rust/libs/connlib/tun-linux/src/lib.rs` |
| Linux TUN 创建、地址与路由配置 | `rust/libs/bin-shared/src/tun_device_manager/linux.rs` |
| 公钥与 PSK 下发 | `elixir/lib/portal_api/{client,gateway}/protocol.ex` |
| WireGuard 密码与协议实现 | 外部依赖 `sanstun` 的 `interface.rs`、`tunnel.rs`、`handshake.rs`、`session.rs`；具体版本见 `rust/Cargo.lock` |
