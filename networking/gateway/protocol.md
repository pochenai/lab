# L3 隧道与 L4 代理：能力、协议层次与选型

**协议自身工作在哪一层，与它提供哪一层的隧道能力，是两个不同的问题。** 本文的核心需求是 L3 网络透明性：以 IP Packet 为转发单位，不在中间终止内部传输层连接；至于使用 IPsec、UDP 上的专用协议，还是 HTTP 上的 CONNECT-IP 来实现，属于技术选型。

## 1. 先区分两个维度

讨论“几层代理”或“几层隧道”时，需要分别回答：

| 维度 | 要回答的问题 | 示例 |
| --- | --- | --- |
| 对外提供的能力 | 转发的是 IP Packet、TCP 字节流，还是 UDP Datagram？ | CONNECT-IP 提供 L3 隧道能力；CONNECT-UDP 提供 UDP 代理能力 |
| 协议自身的层次与外层承载 | 通过什么协议协商、封装和传输这些数据？ | CONNECT-IP 是 HTTP 扩展，可以通过 HTTP/3 → QUIC → UDP → IP 承载 |

因此，**应用层协议也可以提供 L3 隧道能力**。HTTP 是应用层协议，并不意味着通过 HTTP 建立的隧道只能代理应用层内容。

同样，“运行在 UDP 之上”只说明外层承载方式，不能据此把协议本身简单归为 L4，也不能据此判断它提供 L3 还是 L4 能力。

本文使用 L3 Tunnel / L3 Proxy 表示 IP 级转发能力，使用 L4 Proxy 表示 TCP/UDP 级代理能力；这里的层次描述的是转发抽象。

## 2. L3 隧道与 L4 代理的核心区别

### 2.1 L3 Tunnel：转发 IP Packet

L3 隧道将内部 IP Packet 封装后传输，在隧道另一端解封装，再进行 IP 转发。

- 转发单位是包含 IP 头的完整 IP Packet。
- 内部 TCP 连接仍由 Client 与目标 Server 维护；隧道端点不需要充当这条 TCP 连接的端点。
- 对内部 L4 及以上协议透明，不必为 TCP、UDP 等协议分别实现代理逻辑。
- 可以配合虚拟 IP、路由和转发策略，实现主机接入或网络互联。

典型方案包括 WireGuard、OpenVPN TUN、IPsec 隧道模式，以及 MASQUE CONNECT-IP。

这里的“透明”指不拆分内部传输层通信，**不表示所有报文字段都保持不变**。网关仍可能执行路由、TTL/Hop Limit 更新、NAT 或访问控制；实际可通行的协议和地址范围也受实现及配置约束。

### 2.2 L4 Proxy：代理 TCP 字节流或 UDP 数据报

L4 代理处理的是传输层通信，而不是通用的原始 IP Packet。

- 对 TCP，代理链路接收字节流，并由代理端向目标建立独立的 TCP 连接；两侧的序列号、确认、重传及拥塞控制状态独立。
- 对 UDP，代理转发数据报，并在出口侧发送给目标。UDP 没有 TCP 式的连接状态，但这仍不等于转发原始 IP/UDP 报文。
- 通常需要分别支持 TCP 和 UDP，不能仅凭这两类代理能力就透明承载任意 IP 协议。

典型方案包括 HTTP CONNECT、CONNECT-UDP、VMess 和 SOCKS5。本文所说的普通 HTTP CONNECT 指建立 TCP 隧道的用法，CONNECT-UDP 和 CONNECT-IP 则分别提供不同的转发能力。

![L3 隧道与 L4 代理的连接状态对比](./all-proxy-tunnel.png)

上图以 TCP 为例：L3 隧道保留 Client 到 Server 的内部 TCP 连接；L4 代理将通信拆为具有独立 TCP 状态的连接。VMess 部分是逻辑简图，省略了本地代理及代理隧道自身的传输连接。

### 2.3 TCP Termination：内部 TCP 状态由谁维护

对 TCP 流量，L3 与 L4 代理的核心区别是 **TCP Termination（TCP 连接终止于代理节点）**。这里的“终止”描述谁是 TCP Endpoint、由谁维护协议状态，不是指通信过程中发生断连。

| 维度 | L3 Tunnel | L4 Proxy Tunnel（TCP 场景） |
| --- | --- | --- |
| 内部业务连接 | Client ↔ Server 的一条端到端 TCP 连接 | 由代理连接的两条或多条独立 TCP 连接 |
| 握手、序列号、ACK、滑动窗口 | 由 Client 与 Server 维护 | 由各段 TCP 端点独立维护 |
| 重传与拥塞控制 | 端到端维护 | 各段独立维护 |
| 中间节点角色 | IP 转发节点，无需维护内部 TCP 状态机 | TCP Endpoint，维护所终止连接的 TCP 状态机 |

例如，Client 发出 1000 Bytes 数据后：

- **L3 Tunnel**：Gateway 收到报文不代表 Server 已收到；若报文在 Gateway 到 Server 之间丢失，Client 无法获得 Server 对这段数据的 ACK，最终由 Client 重传。
- **L4 Proxy Tunnel**：以简化的 Client → Proxy → Server 两段 TCP 为例，Proxy 的 TCP 栈收到数据后，即使 Server 尚未收到，也可以向 Client 返回 ACK；若出口段丢包，由 Proxy 在该段重传。该 ACK 只确认数据已到达 Proxy。

MASQUE CONNECT-IP 的外层 QUIC 虽然也有 ACK、拥塞控制和连接状态，但没有接管内部 TCP 状态。因此，判断 TCP 是否仍保持端到端语义，要看代理是否成为**内部 TCP 的端点**；判断完整的 L3 透明性，还需确认它转发的是完整 IP Packet。

### 2.4 Tunnel 与 Proxy 并不互斥

Tunnel 强调数据如何封装、承载；Proxy 强调中间节点如何代为转发通信。同一个方案可以同时具有这两种属性：

- VMess 可以称为代理隧道，但其常规 TCP/UDP 代理模式不提供通用的 L3 IP 隧道能力。
- CONNECT-IP 通过 HTTP 代理 IP Packet，因此既可以称为 IP Proxy，也可以提供 L3 Tunnel 能力。
- L7 Proxy 则进一步理解被代理应用的语义，例如根据 HTTP Method、URL、Header 决定转发行为。

不能仅因为控制协议使用 HTTP，就将其转发能力归为 L7 Proxy。作为例子，CONNECT 建立隧道后可以转发不解析内容的字节流。

## 3. 常见协议提供什么能力

| 协议或模式 | 提供的转发能力 | 转发对象 | 是否拆分内部 TCP 连接 |
| --- | --- | --- | --- |
| IPsec 隧道模式 | L3 Tunnel | IP Packet | 否 |
| WireGuard | L3 Tunnel | IP Packet | 否 |
| OpenVPN TUN | L3 Tunnel | IP Packet | 否 |
| CONNECT-IP | L3 Tunnel / IP Proxy | IP Packet | 否 |
| HTTP CONNECT（普通 TCP 用法） | L4 Proxy Tunnel | TCP 字节流 | 是 |
| CONNECT-UDP | L4 UDP Proxy Tunnel | UDP Datagram | 不适用，仅代理 UDP |
| VMess（常规 TCP/UDP 模式） | L4 Proxy Tunnel | TCP 字节流 / UDP Datagram | 是，针对 TCP |
| SOCKS5（CONNECT / UDP ASSOCIATE） | L4 Proxy | TCP 字节流 / UDP Datagram | 是，针对 TCP |

表中的“不拆分”针对被承载的内部 TCP 连接。即使隧道外层另外使用 TCP、QUIC 等有状态传输，也不能将外层连接与内部业务连接混为一谈。

## 4. 同样的 L3 能力，可以通过不同协议栈实现

下图展示几种 L3 隧道的内部数据与外层封装。它们共同承载 Inner IP，区别在于如何将它传送到另一个隧道端点。

![不同 L3 隧道方案的封装协议栈](./l3-proxy-tunnel.png)

| 方案 | 典型外层封装（从内向外） | 如何理解其层次 |
| --- | --- | --- |
| IPsec 隧道模式 | Inner IP → ESP → Outer IP；NAT-T 时 ESP 外再封装 UDP | 在 IP 层提供保护和隧道封装 |
| WireGuard | Inner IP → WireGuard → UDP → Outer IP | 使用 UDP 承载加密 IP 隧道 |
| OpenVPN TUN | Inner IP → OpenVPN 数据通道 → UDP 或 TCP → Outer IP | 使用 UDP/TCP 承载 IP 隧道 |
| MASQUE CONNECT-IP（HTTP/3） | Inner IP → CONNECT-IP / HTTP Datagram → HTTP/3 / QUIC → UDP → Outer IP | 通过应用层 HTTP 扩展提供 IP 隧道 |

读图时需要注意：

- 图中的 MASQUE 列具体指 **CONNECT-IP over HTTP/3**。MASQUE 包含不同代理机制，不能把 MASQUE 与 L3 能力直接画等号；CONNECT-UDP 本身只代理 UDP。CONNECT-IP 的规范也不只支持 HTTP/3，见 [RFC 9484](https://www.rfc-editor.org/rfc/rfc9484.html) 与 [RFC 9298](https://www.rfc-editor.org/rfc/rfc9298.html)。
- 图中的 Noise、TLS 控制面和 IKEv2 表示握手或密钥协商机制，不是每个业务报文都依次经过的独立封装层。
- QUIC 使用 TLS 1.3 完成握手与密钥协商，数据由 QUIC 的报文保护机制保护，不是再套一层普通 TLS Record。
- 图示为概念协议栈，省略了部分帧头和元数据。IPsec 此处限定为隧道模式；OpenVPN 此处限定为 TUN 模式，TAP 模式提供的是以太网帧级的 L2 能力。

WireGuard 的握手与加密机制可参阅其[官方协议说明](https://www.wireguard.com/protocol/)。

## 5. TUN 接口不等于 L3 隧道能力

TUN 说明程序可以从虚拟网络接口收发 IP Packet，但后续如何处理这些报文，才决定整个方案提供什么能力。

| TUN 后的数据路径 | 实际提供的能力 |
| --- | --- |
| IP Packet → 隧道封装 → 远端解封装 → IP 转发 | L3 隧道 |
| IP Packet → 用户态协议栈 / tun2socks → TCP/UDP 代理 → 远端重新发起通信 | L4 代理接入 |

因此，常见的 **VMess + TUN / tun2socks** 虽然能够接管主机流量，但内部 TCP 在用户态协议栈等代理组件处终止，不能据此认为它具备完整的 L3 网络透明性。

如果额外设计一层机制，将完整 IP Packet 作为载荷传给远端，再解封装并进行 IP 转发，那么整个组合可以提供 L3 能力；该能力来自额外的 IP 封装与转发机制，不能仅凭“使用 VMess”或“具有 TUN 接口”来认定。
