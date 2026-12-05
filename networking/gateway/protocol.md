# L3–L7 隧道与代理：协议层次、转发能力与状态终止

**协议自身工作在哪一层，与它提供哪一层的隧道或代理能力，是两个不同的问题。** 本文从 L3 到 L7，对比转发对象、TCP/TLS 状态归属和应用协议语义处理，并说明 L3 网络接入与 L7 安全检查如何组合。

## 1. 先区分两个维度

讨论“几层代理”或“几层隧道”时，需要分别回答：

| 维度 | 要回答的问题 | 示例 |
| --- | --- | --- |
| 对外提供的能力 | 转发 IP Packet、代理 TCP/UDP、终止 TLS，还是解析 HTTP？ | CONNECT-IP 提供 L3 隧道能力；CONNECT-UDP 提供 UDP 代理能力 |
| 协议自身的层次与外层承载 | 通过什么协议协商、封装和传输这些数据？ | CONNECT-IP 是 HTTP 扩展，可以通过 HTTP/3 → QUIC → UDP → IP 承载 |

因此，**应用层协议也可以提供 L3 隧道能力**。HTTP 是应用层协议，并不意味着通过 HTTP 建立的隧道只能代理应用层内容。

同样，“运行在 UDP 之上”只说明外层承载方式，不能据此把协议本身简单归为 L4，也不能据此判断它提供 L3 还是 L4 能力。

本文使用 L3 Tunnel / L3 Proxy 表示 IP 级转发能力，L4 Proxy 表示 TCP/UDP 级代理能力，TLS Proxy 表示 TLS 会话终止能力，L7 HTTP Proxy 表示 HTTP 语义处理能力。TLS 对应 L5/L6 是近似的 OSI 映射，并非严格分层。

## 2. L3–L7 隧道与代理的核心区别

**代理处理到哪一层协议语义，就具备相应层级的代理能力。** 对 TCP 上的 HTTPS，需要分别判断 TCP 连接是否终止、TLS 会话是否终止，以及是否解析内部 HTTP。

这里的 **Termination（终止）** 指协议连接或会话以代理为端点，由代理维护相应状态，不是指通信过程中发生断连。以下讨论针对被代理的业务流量，外层隧道自身的连接与加密状态另行区分。

### 2.1 L3 Tunnel：转发 IP Packet，保留内部 TCP/TLS 端到端状态

L3 隧道将包含 IP 头的完整 IP Packet 封装传输，在另一端解封装后进行 IP 转发。典型方案包括 WireGuard、OpenVPN TUN、IPsec 隧道模式，以及 MASQUE CONNECT-IP。

- 内部 TCP 握手、序列号、ACK、滑动窗口、重传及拥塞控制由 Client 与目标 Server 维护；Gateway 无需充当内部 TCP Endpoint。
- 内部 HTTPS 的 TLS 会话仍由 Client 与 Server 维护，Gateway 不解密业务 TLS，也不解析其中的 HTTP Header。
- 对内部 L4 及以上协议透明，不必分别实现 TCP、UDP 等协议的代理逻辑；可以配合虚拟 IP、路由和转发策略实现网络互联。

例如 Client 发出 1000 Bytes 数据，Gateway 收到后在到 Server 的路径上丢包，Client 无法获得 Server 对这段数据的 ACK，最终由 Client 重传。

这里的“透明”不表示所有报文字段保持不变。网关仍可能执行路由、TTL/Hop Limit 更新、NAT 或访问控制；实际可通行的协议和地址范围也受实现及配置约束。

MASQUE CONNECT-IP 的外层 QUIC 虽然有自己的 ACK、拥塞控制和加密状态，但没有接管内部 TCP/TLS 状态，因此仍可提供 L3 隧道能力。

### 2.2 L4 Proxy：终止 TCP，转发字节流；也可代理 UDP

L4 代理处理 TCP 字节流或 UDP 数据报，不提供通用的原始 IP Packet 转发。典型方案包括 HTTP CONNECT、VMess、SOCKS5 和 CONNECT-UDP。

对 TCP，**TCP Termination** 意味着代理自身成为 TCP Endpoint：

- 在简化的 Client → Proxy → Server 模型中，Client ↔ Proxy 与 Proxy ↔ Server 是两条独立 TCP 连接；包含本地代理时可以有更多段。
- 各段独立进行握手，维护序列号、ACK、滑动窗口、重传和拥塞控制。代理从一段读取字节流，再写入另一段。
- Proxy 的 TCP 栈收到 Client 的 1000 Bytes 后，即使 Server 尚未收到，也可以向 Client 返回 ACK；出口段丢包由 Proxy 重传。该 ACK 仅确认数据到达 Proxy。

**TCP Termination 不等于 TLS Termination。** 对 HTTPS，L4 代理可以原样转发 TLS 密文字节，使 TLS 会话仍保持 Client ↔ Server 端到端；代理不持有该会话的解密密钥，也不解析内部 HTTP Header。普通 HTTP CONNECT 建立 TCP 隧道后即属于这种用法，除非额外启用 TLS 检查。

对 UDP，代理转发数据报并在出口侧发送给目标，不涉及 TCP Termination；但这仍不等于转发原始 IP/UDP 报文。CONNECT-UDP 专门提供这一类能力。

![L3 隧道与 L4 代理的连接状态对比](./all-proxy-tunnel.png)

上图以 TCP 为例：L3 隧道保留端到端 TCP 连接；L4 代理终止 TCP 并建立独立连接。VMess 部分是逻辑简图，省略了本地代理及代理隧道自身的传输连接。

### 2.3 TLS Proxy（近似 L5/L6）：终止 TLS，获取明文字节流

以 TCP 上的 HTTPS 为例，TLS Proxy 既是 TCP Endpoint，也是 TLS Endpoint，接管对应的 TCP 状态与 TLS 握手、密钥和会话状态。

- Client 与 Proxy 建立 TLS 会话；若出口仍使用 HTTPS，Proxy 再与 Server 建立另一条独立 TLS 会话。
- Proxy 解密后得到应用明文字节流，可以再加密转发；**具备明文访问能力不等于已经解析 HTTP 语义**。
- 对客户端信任的服务端入口，代理可以使用该服务的证书；对任意目标 HTTPS 的检查，则需要客户端信任代理签发证书的 CA，并考虑证书固定、双向 TLS 等兼容性约束。

仅根据 TLS ClientHello 中可见的 SNI 等元数据选路、随后透传 TLS 的代理，没有终止该业务 TLS 会话，不能仅凭它读取了握手元数据就认定发生了 TLS Termination。

### 2.4 L7 HTTP Proxy：解析 HTTP，执行应用层策略

L7 HTTP Proxy 理解 HTTP Method、URL、Header 等语义，并可按需检查 Body，用于路由、鉴权、内容检查或应用层安全策略。

- 对基于 TCP 的 HTTPS，代理需要终止 TCP 和业务 TLS 会话，解密后才能解析 HTTP。
- 对明文 HTTP，可以直接解析，不涉及 TLS Termination。因此“L7 代理一定终止 TLS”只适用于需要解密的 HTTPS 场景。
- 只解析用于建立隧道的外层 HTTP CONNECT 请求，不代表能够解析隧道内部的 HTTPS 请求。必须区分控制协议与被代理的业务协议。

### 2.5 能力对照与组合

下表以**基于 TCP 的 HTTPS**为例；各行表示对应的工作模式，其中 TLS Proxy 行限定为不解析 HTTP 的 TLS 终止转发模式。

| 类型 | TCP Termination | 业务 TLS Termination | 解析业务 HTTP Header | 接管的状态或语义 |
| --- | --- | --- | --- | --- |
| L3 Tunnel | 否 | 否 | 否 | IP Packet 转发 |
| L4 TCP Proxy（TLS 透传） | 是 | 否 | 否 | 各段 TCP 状态 |
| TLS Proxy（近似 L5/L6） | 是 | 是 | 否 | TCP 状态与 TLS 会话状态 |
| L7 HTTP Proxy（HTTPS 解密） | 是 | 是 | 是 | TCP/TLS 状态与 HTTP 应用语义 |

L3 网络接入与 L7 安全检查可以组合为两个独立能力：

- **L3 Tunnel**：提供通用网络接入，透明传输 IP Packet。
- **L7 Proxy + TLS Inspection**：按策略将需要检查的 HTTPS 流量交给代理，终止 TCP/TLS 会话并解析 HTTP，执行应用层安全策略。

不需要对所有经过 L3 隧道的流量都进行 L7 处理。被选中进入检查代理的业务，其 TCP/TLS 端到端状态终止于检查节点；其余流量仍可通过 L3 路径保持端到端状态。L3 隧道本身的转发能力与整条业务路径是否保持端到端透明，需要分别判断。

### 2.6 Tunnel 与 Proxy 并不互斥

Tunnel 强调数据如何封装、承载；Proxy 强调中间节点如何代为转发通信。同一个方案可以同时具有这两种属性：

- VMess 可以称为代理隧道，但其常规 TCP/UDP 代理模式不提供通用的 L3 IP 隧道能力。
- CONNECT-IP 通过 HTTP 代理 IP Packet，因此既可以称为 IP Proxy，也可以提供 L3 Tunnel 能力。
- 使用 HTTP 或 TLS 作为外层承载，不能据此判断内部业务是否经过 L7 代理或 TLS 解密；需要看代理实际处理了内部哪一层的协议状态与语义。

## 3. 常见协议与代理模式提供什么能力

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
| TLS 终止转发模式 | TLS Proxy（近似 L5/L6） | 解密后的应用字节流 | 是，针对 TLS over TCP |
| HTTP 语义代理模式 | L7 HTTP Proxy | HTTP 请求 / 响应 | 是，针对 HTTP over TCP |

表中的 TCP 判断限定于 TCP 场景；HTTP/3 基于 QUIC，不适用 TCP Termination，但仍需区分 QUIC/TLS 端点与 HTTP 语义处理。表中的“不拆分”针对被承载的内部 TCP 连接。即使隧道外层另外使用 TCP、QUIC 等有状态传输，也不能将外层连接与内部业务连接混为一谈。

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
