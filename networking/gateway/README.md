# 数据网关设计与 PQC PoC

## 1. 目标与范围

实现由 client、gateway、service 组成的数据访问系统。client 必须先通过 gateway 的 PQC mTLS 双向身份认证，才能使用代理隧道。gateway 终止隧道内的业务 HTTPS，读取 URL、Header 和正文，再通过独立的 PQC HTTPS 连接访问 service。

当前提供两种实现：[quiche-poc](quiche-poc/README.md) 与 [tokio-quiche-poc](tokio-quiche-poc/README.md)。两者均已跑通相同的 happy path。

| 功能 | 当前状态 |
| --- | --- |
| client ↔ gateway 外层 PQC mTLS | 已实现：TLS 1.3、ML-DSA-44 双向认证、X25519MLKEM768 混合密钥交换 |
| HTTP/3 CONNECT 承载独立的内层业务 TLS | 已实现：可靠、有序字节流 |
| gateway 解密业务 HTTPS 后转发 service | 已实现：网关可读取 HTTP，出站新建 PQC mTLS HTTPS 连接 |
| 客户端身份 → 专属源 IP → 出站 socket bind | 目标设计，尚未实现；无需改成 CONNECT-IP |
| UDP / DNS 代理 | 目标设计，尚未实现 |
| CONNECT-IP / TUN 三层接入 | 尚未实现；当前 PoC 使用 CONNECT 字节流 |

PoC 只处理固定目标和一条带 Content-Length 的 HTTP/1.1 测试请求。地址、域名、算法和测试报文固定在各实现的 `config/`。当前没有系统透明接管、Fake-IP、动态证书签发或多网关高可用。

## 2. 总体架构

```mermaid
flowchart LR
    C["client<br/>验证网关身份<br/>发起内层业务 HTTPS"]
    G["gateway<br/>验证客户端身份、校验目标<br/>终止内层 TLS，读取 HTTP<br/>新建出站连接转发"]
    S["service<br/>验证 gateway 身份<br/>处理 HTTP，返回 hello"]
    C <-->|"① 外层 PQC mTLS<br/>QUIC / HTTP/3 CONNECT / UDP"| G
    C -.->|"② 内层业务 PQC TLS<br/>封装于①的 CONNECT body"| G
    G <-->|"③ 独立 PQC mTLS HTTPS<br/>TCP"| S
```

①、②、③是三条独立的 TLS 会话。②的 TLS 握手和加密数据经①传输，TLS 对端是 client 和 gateway；③是 gateway 新建的后端连接。gateway 解密后的 HTTP 明文只在其进程内处理，发送到 service 时重新加密。

| 会话 | 两端与作用 | 认证及算法 |
| --- | --- | --- |
| ① 外层隧道 | client ↔ gateway；QUIC 通过 UDP 传输，HTTP/3 CONNECT 承载业务字节流 | TLS 1.3、双向 ML-DSA-44 证书及握手签名、X25519MLKEM768 |
| ② 内层业务 HTTPS | client ↔ gateway；网关持有业务域名证书并终止 TLS | 当前 PoC 同样使用上述 PQC mTLS 配置 |
| ③ 后端 HTTPS | gateway ↔ service；转发 HTTP 请求和响应 | 独立的上述 PQC mTLS 会话 |

ML-KEM 用于密钥建立，ML-DSA 用于身份认证签名；数据由 TLS/QUIC 协商的对称 AEAD 算法加密。QUIC 使用 TLS 1.3 握手派生密钥，外层数据由 QUIC 包保护机制加密。

### 2.1 三个组件的职责

| 组件 | 当前职责 |
| --- | --- |
| client | 验证 gateway 证书、提供自身证书；建立 CONNECT，在隧道上发起内层 HTTPS，读取响应 |
| gateway | 验证 client 身份并校验 CONNECT 目标；终止内层 TLS，读取 HTTP，再建立到 service 的独立连接并转发 |
| service | 接收来自 gateway 的 PQC mTLS HTTPS，检查转发的测试请求，返回 HTTP 200 和 hello |

CA 是证书签发与信任基础设施，不是常驻的第四个组件。`cargo run` 入口调用 OpenSSL 生成临时 CA 和端点证书，将私钥通过进程环境注入；私钥不落盘、不输出。

### 2.2 先认证，再放行业务

```text
创建 QUIC 服务端连接状态（quiche::accept）
  → 收发握手报文，验证双方证书、身份及 ML-DSA 签名
  → 外层 mTLS 握手完成（is_established）
  → 接受授权目标的 HTTP/3 CONNECT
  → 完成内层业务 TLS 握手，读取 HTTP
  → gateway 连接 service 并转发
```

`quiche::accept()` 本身只创建连接状态，不表示认证成功。服务端配置 `PEER | FAIL_IF_NO_PEER_CERT`，要求客户端证书并验证信任链；只有外层握手完成后，才创建 HTTP/3 连接并处理 CONNECT。PoC 不启用 0-RTT 或会话恢复。

## 3. 身份认证与证书

### 3.1 PQC mTLS

- 三条 TLS 会话均固定为 TLS 1.3，密钥交换组仅允许 `X25519MLKEM768`，握手签名仅允许 `mldsa44`。
- 根 CA 和 client、gateway、service 端点证书均使用 ML-DSA-44；每个端点使用独立密钥，并配置相应证书用途。
- 双方使用预置信任的 CA 验证证书链、有效期和用途；TLS 客户端还校验证书 SAN 与预期服务名称。
- gateway 外层名称为 `gateway.demo.test`；当前客户端身份为 `client.demo.test`。后续以已认证身份映射源 IP 和访问权限。
- 不能仅凭“对端提供了证书”就放行；信任链和握手签名验证必须成功。

### 3.2 网关终止业务 HTTPS

client 的业务 HTTPS 使用 `examole.com` 作为 SNI 和证书校验名称。gateway 测试证书包含 `gateway.demo.test` 与 `examole.com` 两个 SAN，client 信任对应测试 CA，因此允许 gateway 作为业务 TLS 服务端。

gateway 在内存中解密 HTTP，然后作为 TLS 客户端建立另一条到 service 的连接。quiche PoC 的后端校验名称为 `examole.com`，tokio-quiche PoC 为 `service.demo.test`，两者均校验证书链与名称。client 不直接与 service 建立业务 TLS 会话。

私钥材料只经内存、匿名管道及显式注入的环境变量传递，不硬编码、不提交到仓库、不输出到日志。证书轮换、吊销与动态域名证书签发留待后续设计。

## 4. 加密连接与代理协议

### 4.1 当前承载方式：HTTP/3 CONNECT

client 与 gateway 使用 QUIC 建立外层 PQC mTLS 连接。认证成功后，client 发送 `CONNECT`，`:authority` 固定为 `examole.com:443`；gateway 校验目标并返回 HTTP 200，之后通过该 HTTP/3 stream 的 body 双向传输内层 TLS 字节。

CONNECT stream 是可靠、有序的字节流；其 body 不携带完整 IP 包，也不是 QUIC DATAGRAM。QUIC 层的分包、丢包恢复和加密由 quiche 处理。未来可在一条 QUIC 连接上建立多条 CONNECT stream；当前只演示一条。

### 4.2 目标选择与出站连接

当前逻辑目标由 `:authority` 表达，实际 service socket 地址由 PoC 固定配置或启动时传入，不需要 DNS。gateway 完成内层 TLS 握手并读取请求后，才新建到 service 的 TCP/TLS 连接，再将响应通过内层 TLS 返回 client。

后续可以扩展真实目标 IP、端口和客户端授权映射。专属源 IP 由 gateway 根据已认证客户端身份选择，在创建出站连接时 bind，不允许由 client 任意指定；这与是否采用 CONNECT-IP 无关。

UDP/DNS 需另行增加数据报承载，例如 CONNECT-UDP；当前代码尚未实现 UDP 代理或自定义 UDP 帧协议。

## 5. 源 IP 地址池与网络要求（待实现）

以下保留专属源 IP 的目标设计。当前两个 PoC 都由系统选择出站源 IP，尚未执行地址池分配或 bind；下述命令仅为设计示例。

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

### 7.1 两种实现

| 实现 | 角色运行方式 | 当前网络地址 |
| --- | --- | --- |
| [quiche-poc](quiche-poc/README.md) | 一个 demo 进程中的 client、gateway、service 角色线程 | loopback，系统分配 UDP/TCP 端口 |
| [tokio-quiche-poc](tokio-quiche-poc/README.md) | 入口自动启动 client、gateway、service 三个独立进程 | gateway UDP 127.0.0.1:18443；service TCP 127.0.0.1:19443 |

进入任一实现目录执行 `cargo run`，即可生成临时证书并运行完整 happy path。无需 Python 或手工启动其他角色。构建工具和 OpenSSL 路径要求见各目录 README。当前没有独立网络命名空间隔离，不能将 loopback PoC 当成已完成真实内网部署验证。

### 7.2 Happy path

1. 准备 ML-DSA CA、client、gateway、service 证书，启动三个角色。
2. client 与 gateway 完成外层 PQC mTLS，gateway 验证 client 身份。
3. client 建立到 `examole.com:443` 的 CONNECT 隧道。
4. client 在 CONNECT body 上与 gateway 完成内层 PQC TLS，校验业务域名证书。
5. client 发送固定 POST 请求；gateway 解密并输出已知测试 URL、Header 和正文。
6. gateway 新建到 service 的 PQC mTLS HTTPS 连接，转发解密后的 HTTP 请求。
7. service 检查收到的请求与测试请求完整一致，返回 `200 / hello`，gateway 将响应返回 client。

两种实现均已实测三条会话的密钥交换组为 `X25519MLKEM768`，双方握手签名为 `mldsa44`。当前验证范围不包含专属源 IP、DNS、CONNECT-IP/TUN 或生产环境部署。

### 7.3 代码入口

两个实现均采用以下目录结构：

```text
src/
├── main.rs                 # 启动
├── client.rs               # HTTPS 请求端
├── gateway.rs              # TLS 终止、HTTP 读取、后端转发
├── service.rs              # 后端 HTTPS
└── common/
    ├── credentials.rs      # 临时证书准备，私钥不落盘
    ├── transport.rs        # QUIC / HTTP/3 CONNECT
    ├── tls.rs              # PQC mTLS
    └── http.rs             # 最小 HTTP 报文处理
config/                     # 固定参数、证书扩展
```

tokio-quiche 版本另有 `common/demo.rs`，负责启动、等待和清理三个角色进程。

## 8. 参考资料


- [TLS 1.3：RFC 8446](https://www.rfc-editor.org/rfc/rfc8446.html)
- [证书链验证：RFC 5280](https://www.rfc-editor.org/rfc/rfc5280.html)
- [Linux bind(2)](https://man7.org/linux/man-pages/man2/bind.2.html)
- [Linux ip(7)](https://man7.org/linux/man-pages/man7/ip.7.html)
- [Linux ip-route(8)：local 路由](https://man7.org/linux/man-pages/man8/ip-route.8.html)
- [Linux ip-address(8)](https://man7.org/linux/man-pages/man8/ip-address.8.html)
