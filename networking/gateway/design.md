# 数据网关设计

## 1. 目标与范围

实现一个由 client、gateway 和 service 组成的数据访问系统。client 通过双向证书认证的加密连接访问 gateway，由 gateway 代理访问内网 service。

设计要求：

- 支持 TCP 字节流转发，最小用例为 HTTPS。
- 支持 UDP 数据报转发，最小用例为 DNS。
- client 与 gateway 之间使用 TLS 1.3，并强制进行基于 CA 信任链的双向证书认证（mTLS）。
- gateway 为每个已认证客户端分配一个专用内网 IP，并以该 IP 作为访问 service 的源 IP。
- gateway 通过新建 socket 并绑定源地址实现代理，不使用 SNAT/DNAT 改写报文。
- 加密连接内显式携带真实目标地址、端口和传输协议。
- gateway 不解析 HTTP 请求、不终止业务 HTTPS TLS；业务流量由目标 service 处理。

这里采用的是支持 TCP/UDP 的通用代理设计。“TCP/IP 五层模型”用于描述网络分层，不将本系统定义为 OSI 第五层代理。

第一版不实现 TUN、系统透明接管、Fake-IP、通用 VPN 或多网关高可用。client 使用显式代理接口或内置测试入口发起请求；后续可以增加透明接入方式，继续复用同一网关协议。

## 2. 总体架构

```text
client                           gateway                         service
┌─────────────────┐             ┌─────────────────────┐         ┌─────────────────┐
│ 测试入口 / 应用接入 │── mTLS ────▶│ 客户端身份认证         │         │ HTTPS TCP :443  │
│ 目标选择与分流     │             │ 身份 → 源 IP 分配      │── TCP ─▶│ / → hello       │
│ DNS 查询与结果处理 │             │ 目标授权、TCP/UDP 转发 │── UDP ─▶│ DNS UDP :53     │
└─────────────────┘             └─────────────────────┘         └─────────────────┘
```

CA 是证书签发与信任基础设施，不是最小 demo 中需要常驻运行的第四个组件。运行三个组件前完成证书签发和信任配置。

### 2.1 三个组件的职责

| 组件 | 职责 |
| --- | --- |
| client | 验证网关身份、提供客户端证书、发送代理请求、接收响应；根据策略选择网关或其他出口 |
| gateway | 验证客户端身份、管理源 IP 分配、校验访问权限、创建并绑定出站 socket、维护连接和 UDP 会话 |
| service | 提供内网 HTTPS 和 DNS 测试服务；记录实际观察到的对端 IP |

service 是一个组件，可以在同一个进程中同时监听 HTTPS 和 DNS 端口。

## 3. 身份认证与证书

### 3.1 client 与 gateway 的 mTLS

- client 验证 gateway 的证书链、有效期、服务端用途，以及预期网关域名与证书 SAN 是否匹配。
- gateway 必须要求有效客户端证书，验证证书链、有效期和客户端用途；缺失或无效证书时拒绝连接。
- 从客户端证书 SAN 中选定一种稳定身份标识，映射到客户端记录、源 IP 和访问权限。
- 受信任 CA 通过可信配置预置；不信任对端临时提供的任意自签名根证书。
- 根 CA 不参与每次连接的在线握手。证书签发、轮换和吊销策略属于证书生命周期管理。
- 第一版不启用 TLS 0-RTT，只有完成认证和授权后才允许代理访问。

私钥不得硬编码或提交到仓库。demo 的私钥材料通过环境变量或受控密钥提供机制注入，不在日志中输出。

### 3.2 业务 HTTPS

业务 HTTPS 与网关 mTLS 是两条独立的 TLS 会话：

```text
业务 TLS：client 内的 HTTPS 调用方 ←─────────────→ service
外层 TLS：client                  ←── mTLS ───→ gateway
```

gateway 只转发业务 TLS 字节。client 仍需验证 service 的证书，不能跳过校验。demo 的 service 证书包含 `examole.com` 的 DNS SAN。

## 4. 加密连接与代理协议

### 4.1 第一版承载方式

client 与 gateway 通过 TCP 建立 TLS 1.3 双向认证连接。UDP 报文以带长度的数据帧封装到 TLS 字节流中，gateway 出口恢复为 UDP。

第一版使用“一条代理流/UDP 会话对应一条 mTLS 连接”，避免引入连接内多路复用及其流量控制复杂度。多个请求可建立多个连接，UDP 会话内可以传输多个数据报。

该方案支持业务入口和出口的 UDP，但中间隧道具有 TCP 的可靠、有序语义；丢包时可能产生重传等待和队头阻塞。以后若需要通用低时延 UDP，可评估 QUIC Stream + DATAGRAM，不属于本 demo 的实现范围。

### 4.2 协议表达能力

以下为待实现的协议约定，不代表现有 API。握手后的请求必须能表达：

| 字段 | 说明 |
| --- | --- |
| version | 代理协议版本 |
| command | 建立 TCP 连接或建立 UDP 会话 |
| address_type | IPv4 / IPv6 地址类型；demo 只要求 IPv4 |
| target_address | 内网真实目标 IP |
| target_port | 目标 TCP/UDP 端口 |

gateway 在访问目标前进行授权，并返回成功或明确的失败结果，例如无权限、目标不可达或超时。

- TCP：连接成功响应后，双向转发原始字节流，正确处理 EOF 和半关闭。
- UDP：一个会话固定一个目标；每个数据报用长度前缀封装，保留报文边界，响应同样按数据报封装。
- 帧长度必须有上限；超长或格式错误请求必须拒绝。
- gateway 设置连接超时、空闲超时、并发限制和缓冲区上限，并正确释放出站 socket。

源 IP 不由客户端请求任意指定，而由 gateway 根据已认证身份从服务端分配记录获取。

## 5. 源 IP 地址池与网络要求

### 5.1 地址分配

为客户端规划独立、无冲突的地址池。demo 使用 `10.200.0.0/24`，示例客户端 A 分配 `10.200.0.11`。

```text
客户端证书身份 A → 10.200.0.11 → 允许访问的目标 IP、端口和协议
```

demo 可使用静态映射。后续动态分配时，需要处理地址唯一性、租约持久化、会话存续与回收，避免地址过早复用。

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

这是 gateway 发起的新连接，不保留 client 原始 TCP 连接或源端口，也不依赖 NAT 改写。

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

## 6. DNS 与目标选择

DNS 解决“域名对应哪个地址”，代理连接解决“如何经由网关访问该地址”。两者独立且可以组合。

- 内网 DNS 返回真实内网 IP，不把所有内网域名统一改成 gateway IP。
- client 获取真实目标 IP 后，将其写入加密连接中的代理请求。
- 直接访问内网 IP 时，也可以使用同样的代理请求，不要求先查询 DNS。
- 内网域名按明确后缀选择内网 DNS，上游 DNS 的地址通过配置预置，避免解析依赖循环。
- 外网域名（例如 GitHub）按独立策略选择其他出口，不默认通过本数据网关。
- gateway 独立执行目标授权，不能仅依赖 client 的分流结果。

完整 DNS 行为应支持 UDP 响应截断后的 TCP 回退；最小 demo 只要求小报文 UDP 查询成功，TCP 回退不属于本次两个用例的验收范围。

## 7. 最小 demo 用例设计

### 7.1 拓扑与固定配置

三个组件分别运行在独立网络命名空间或容器中，逻辑拓扑如下：

```text
client                     gateway                       service
172.20.0.2 ──────────────── 172.20.0.1:8443
                           10.10.1.1 ─────────────────── 10.10.1.20
                           源地址池 10.200.0.0/24         HTTPS :443 / DNS :53
```

| 配置项 | 值 |
| --- | --- |
| gateway 入口 | `172.20.0.1:8443`，TCP/mTLS |
| gateway 证书预期名称 | `gateway.demo.test`，client 通过固定 IP 拨号并显式校验该名称 |
| 客户端 A 的出站源 IP | `10.200.0.11` |
| service 内网 IP | `10.10.1.20` |
| 业务域名 | `examole.com`，按需求原文使用该拼写 |
| DNS 静态记录 | `examole.com. IN A 10.10.1.20` |
| client 的内网 DNS 上游 | `10.10.1.20:53`，通过 gateway 访问 |
| gateway 允许访问目标 | TCP `10.10.1.20:443`、UDP `10.10.1.20:53` |

client 无法直接访问 service 网段，组件网络禁用 client 到 service 的直接转发，不配置 NAT。service 配置地址池经 `10.10.1.1` 返回的路由。

证书准备：预置信任 CA，签发 gateway 服务端证书、客户端 A 证书及包含 `examole.com` SAN 的 service 服务端证书。demo 可以共用测试 CA，但每个端点使用独立密钥，并正确设置证书用途。

### 7.2 用例 1：通过 gateway 访问 HTTPS

目的：验证 mTLS 认证、TCP 代理、源 IP 绑定，以及业务 HTTPS 的端到端证书校验。

service 行为：监听 TCP 443，`GET /` 返回 HTTP 200，响应正文为 `hello`。

步骤：

1. 启动 service 的 HTTPS 监听、gateway 和 client。
2. 本用例先预置 `examole.com → 10.10.1.20`，单独验证 HTTPS 链路，不依赖用例 2。
3. client 建立到 gateway 的 mTLS 连接，请求 TCP 目标 `10.10.1.20:443`。
4. gateway 根据证书身份选择 `10.200.0.11`，绑定源地址并连接 service。
5. client 在已建立的代理字节流上发起业务 TLS 握手，SNI 和证书校验名称均为 `examole.com`。
6. client 发送 `GET /`，HTTP Host 为 `examole.com`，读取响应。

验收：

- client 验证 service 证书成功，收到 HTTP 200 和正文 `hello`。
- service 记录的 TCP 对端 IP 为 `10.200.0.11`，不是 gateway 的接口地址或 client 实际地址。
- gateway 只转发业务 TLS 字节，不持有或使用 service 私钥。
- 关闭请求后，相关 socket 正常释放。

### 7.3 用例 2：通过 gateway 查询 DNS

目的：验证 UDP 报文经加密通道转发，保留数据报边界，并使用客户端分配源 IP。

service 行为：监听 UDP 53，为 `examole.com.` 的 A 查询返回 `10.10.1.20`。本用例只使用该固定记录，不要求递归解析。

步骤：

1. 启动 service 的 DNS 监听、gateway 和 client。
2. client 建立到 gateway 的 mTLS 连接，请求 UDP 目标 `10.10.1.20:53`。
3. client 构造标准 DNS 查询报文，查询 `examole.com.` 的 A 记录，并按代理协议封装发送。
4. gateway 绑定 `10.200.0.11:0` 创建 UDP socket，将原始 DNS 报文发给 service。
5. service 返回 DNS 响应，gateway 将完整响应数据报封装后送回 client。
6. client 校验事务 ID、问题区和响应记录，提取真实内网 IP。

验收：

- client 收到成功 DNS 响应，A 记录为 `10.10.1.20`，事务 ID 与查询匹配。
- service 记录的 UDP 请求源 IP 为 `10.200.0.11`。
- 多个查询及其响应不发生报文拼接或跨会话串包；超时后释放 UDP 会话。
- 可以把本用例的解析结果作为用例 1 的目标 IP，串联完成“DNS 解析 → HTTPS 访问”；串联不增加新组件。

### 7.4 两个用例共用的拒绝条件

- 无客户端证书、不受信 CA 签发、过期或用途不符的证书：gateway 拒绝认证，不建立内网连接。
- gateway 证书链或预期名称不匹配：client 拒绝连接。
- service HTTPS 证书链或 `examole.com` 名称不匹配：用例 1 失败，不能跳过验证。
- 请求未经授权的目标地址或端口：gateway 拒绝代理。
- 帧格式错误或超过长度上限：gateway 拒绝请求并清理资源。
- 在 demo 的网络隔离条件下，client 绕过 gateway 直接访问 service 应失败。

## 8. 参考资料

- [TLS 1.3：RFC 8446](https://www.rfc-editor.org/rfc/rfc8446.html)
- [证书链验证：RFC 5280](https://www.rfc-editor.org/rfc/rfc5280.html)
- [Linux bind(2)](https://man7.org/linux/man-pages/man2/bind.2.html)
- [Linux ip(7)](https://man7.org/linux/man-pages/man7/ip.7.html)
- [Linux ip-route(8)：local 路由](https://man7.org/linux/man-pages/man8/ip-route.8.html)
- [Linux ip-address(8)](https://man7.org/linux/man-pages/man8/ip-address.8.html)
