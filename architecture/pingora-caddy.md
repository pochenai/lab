# Pingora 与 Caddy：HTTP 处理链与动态配置

## 已确认的需求与选型结论

**策略执行代码固定，只动态更换“路由绑定和规则”。** 例如将订单查询路由绑定的 ACL 从规则 A 换成规则 B，或修改规则 A 中允许访问的角色；不要求运行时引入新的策略代码，也不要求自由重排通用插件链。

| 固定在代码中的部分 | 由 DB 动态配置的部分 |
| --- | --- |
| ACL 等策略的执行实现、规则解释方式和执行顺序 | 路由绑定哪份规则、规则中的主体/方法/资源及允许条件 |

针对这一范围，**Pingora 的固定 `request_filter` 入口加策略执行器、DB 配置加载器和内存快照即可覆盖核心策略执行需求**，无需复制 Caddy 的通用模块加载体系。Caddy 可通过自定义模块或外部授权服务实现同样的业务规则管理；其通用模块热更新能力不应成为这一维度的决定性选型依据。

此前提出的“策略更新后踢掉受影响的已有连接或流”仍是单独的撤销要求，尚需明确影响范围并验证实现方案；规则快照更新本身不会自动完成该动作。

## 通用处理链能力对比

两者都能组合多个处理模块，也都可接入 DB 驱动的 HTTP ACL。主要区别在于通用处理链管理：Caddy 提供现成的配置热更新机制；Pingora 提供扩展接口，处理链的动态管理需要应用自行设计。

| 能力 | Caddy | Pingora |
| --- | --- | --- |
| 组合多个模块并控制顺序 | 通过 HTTP handler 配置；Caddyfile 的 `route` 可明确执行顺序 | 通过 `HttpModules` 注册模块，按 `order()` 排序；也可在 `request_filter` 等 hook 中调度自定义处理链 |
| 运行时添加、删除处理步骤，修改参数或顺序 | 通过 Admin API 或 `caddy reload` 更新配置，重建模块实例和处理链，无须重启进程 | 没有同等开箱即用的动态配置管理层；需要自行实现配置解析、校验、链构建和版本切换 |

**Caddy 没有统一的“启用/停用插件”接口。** 上述能力指在 HTTP 处理链中添加、删除模块配置，或者修改模块参数；生效方式是加载新配置并交接旧配置。

**Pingora 可以注册处理链，但原有 `HttpModules` 列表在构建请求上下文后不能再添加模块。** 若需要运行时调整，可以在应用层维护有序插件链：先构建并校验新链，再切换共享引用；每个请求持有一份链快照，保证处理期间版本一致。

两者的插件实现通常都需预先编译进二进制；引入新的插件代码通常需要重新构建、部署。仅就通用处理链配置热更新而言，Caddy 更完整；如果 Pingora 也需要这项能力，应计入应用层开发成本。

## 业务示例：DB 驱动的 HTTP ACL

假设网关需要根据“已认证的角色 + HTTP 方法 + 路径”决定能否访问订单接口。下面是自建业务规则示意，不是 Caddy 或 Pingora 的原生配置格式；角色来自认证结果，不直接信任客户端自行传入的角色 Header。

DB 初始规则如下，路径使用精确匹配：

| 角色 | HTTP 方法 | 路径 | 决策 |
| --- | --- | --- | --- |
| reader | GET | /api/orders | 允许 |
| operator | GET | /api/orders | 允许 |

未匹配到允许规则的已认证请求，默认返回 `403`。因此两种角色都可以查询订单，但都不能通过 `POST /api/orders` 创建订单。

上线后，在 DB 中新增一条 `operator + POST + /api/orders → 允许`，由规则加载器校验并更新内存规则快照。新规则生效后，operator 可以创建订单，reader 仍然被拒绝。**整个过程不修改处理链，不重新编译或发布代理程序，只更新 ACL 数据。**

```text
DB 规则变更 → 拉取或变更通知 → 校验并替换内存规则快照
                                         ↓
HTTP 请求 → 身份认证 → ACL 检查角色、方法和路径 → 允许则转发，否则返回 403
```

| 实现部分 | Caddy | Pingora |
| --- | --- | --- |
| ACL 请求检查 | 可通过 `forward_auth` 调用外部鉴权/授权服务，或使用实现该能力的自定义模块 | 可在 `request_filter` 内执行 ACL，或调用同一个外部鉴权/授权服务 |
| DB 读取与规则刷新 | 由外部服务或自定义模块实现；Admin API 不会自动读取业务 DB | 由应用实现规则加载器和共享规则快照 |
| 运行时新增一种处理步骤 | 可通过配置热更新，将已编译的模块加入处理链 | 需要应用自行实现策略注册、选择和有序调度 |

**本次采用固定的“认证 → ACL → 转发”流程，动态更新路由的规则绑定与 ACL 数据即可。** Caddy 的通用模块配置热更新能力与业务 ACL 规则更新，是两个不同层次的能力。

## 路由索引与策略代码映射：源码核对

Radix Tree 是路由查找的数据结构，不是 ACL 本身，也不天然提供父路径策略继承。下面的结论基于本地 Caddy、Pingora 源码中的标准实现，不包含第三方网关封装。

| 关注点 | Caddy | Pingora |
| --- | --- | --- |
| Radix Tree 路由 | 标准 HTTP 路由执行路径是有序 `RouteList` 和 matcher 判断，不是统一的 Radix Tree 路由表；`MatchPath` 遍历路径模式进行匹配 | 未发现内置的通用 Radix Tree HTTP 路由器；需要应用选择路由索引并接入 hook |
| Host、Path、Method、Header 匹配 | 原生 matcher 支持，可组合匹配条件 | 可从请求中读取，但匹配器、优先级和路由配置模型需要应用实现 |
| 配置映射到执行代码 | 模块 ID → 已注册构造函数 → 配置反序列化 → 初始化与校验 → handler 链 | `HttpModules` 接收代码创建的 builder；通用的策略名称 → 配置类型 → 实例映射需要应用设计 |
| 父路径策略自动继承 | 不会根据 URL 层级自动继承；需显式组织公共处理链和子路由，或由配置生成器合并规则 | 需要自行定义继承、覆盖、冲突和执行顺序 |
| DB 中的业务策略 JSON | 需转换为原生 Caddy JSON，或交由自定义模块/外部授权服务处理 | 需自行定义配置结构，并编译为路由索引和策略实例 |

Caddy 原生路由配置片段如下，仅演示匹配条件和反向代理模块映射，不包含 JWT、RBAC 或业务 ACL 实现：

```json
{
  "match": [{
    "host": ["example.com"],
    "path": ["/api/v1/users/profile"],
    "method": ["GET", "PUT"]
  }],
  "handle": [{
    "handler": "reverse_proxy",
    "upstreams": [{"dial": "127.0.0.1:9081"}]
  }],
  "terminal": true
}
```

这里的 `handler: reverse_proxy` 会与字段的 `namespace=http.handlers` 拼成 `http.handlers.reverse_proxy`，找到注册的构造函数。框架创建实例并填入配置，初始化和校验后，由路由在请求匹配时调用其 `ServeHTTP`。

源码入口：[Route 与模块字段声明](/home/po/now/caddy/modules/caddyhttp/routes.go:31)、[RouteList.Compile 与 wrapRoute](/home/po/now/caddy/modules/caddyhttp/routes.go:239)、[MatchPath](/home/po/now/caddy/modules/caddyhttp/matchers.go:436)、[模块名称解析](/home/po/now/caddy/context.go:525)、[模块创建和配置加载](/home/po/now/caddy/context.go:411)。Pingora 可对照 [request_filter](/home/po/now/pingora/pingora-proxy/src/proxy_trait.rs:105)、[路径路由示例](/home/po/now/pingora/pingora-proxy/examples/multi_lb.rs:36)、[HttpModules](/home/po/now/pingora/pingora-core/src/modules/http/mod.rs:102)。

针对已确认的“固定执行器 + 动态绑定与规则”，Pingora 可以按以下方式设计；这是应用层方案，不是已有原生接口：

```text
DB 路由绑定与规则数据
  → 解析、校验规则及其引用关系
  → 构建“路由 ID → 规则引用”映射和规则表
  → 发布统一版本的绑定与规则快照
  → request_filter 根据路由结果找到规则，调用固定的 ACL 执行代码
  → CTX 保存该请求的规则快照，供后续阶段使用
```

执行器可以在程序启动时准备好；每次配置更新只替换绑定和规则数据，不必重新创建全部执行器。若未来扩展为可变的策略类型和顺序，再考虑通用策略注册表、构造函数及链调度机制。

如果自建 Radix Tree，应明确它返回“最佳路由”还是“候选集合”，以及精确路径、前缀、参数路径与优先级的关系；不能将“经过的所有节点自动累加策略”当成树的默认语义。APISIX 明确提供基于 radixtree 的路由器，可作为这部分设计的对照：[官方 Router 文档](https://apisix.apache.org/docs/apisix/terminology/router/)。

另外，示意 JSON 中的 `priority`、`policies`、`allowed_roles`、`allow_self_only` 等字段不是 Caddy 的通用原生配置字段；Host 匹配值应是域名而非带 `https://` 的 URL，版本范围比较需要相应解析器，不能默认按普通 Header 字符串匹配。JWT、RBAC、资源归属和按用户限流，也需对应模块或外部服务实现。

“更新后踢掉已有连接或流”还需要单独设计连接/流的跟踪与撤销机制，不能从配置快照切换或 Radix Tree 更新推导出已有连接会立即断开。

## 补充：Caddy 处理链热更新的 API 示例

下面按官方 API 语义演示：在运行中的处理链里修改参数、插入模块、删除模块。先在独立测试实例中，将以下内容保存为 `caddy.json`，用 `caddy run --config caddy.json` 启动；管理接口使用默认地址 `localhost:2019`。

```json
{
  "apps": {
    "http": {
      "servers": {
        "example": {
          "listen": [":9080"],
          "routes": [{
            "handle": [{"handler": "static_response", "body": "hello"}]
          }]
        }
      }
    }
  }
}
```

依次执行以下请求，全程保持同一个 Caddy 进程运行：

```bash
# 1. 修改 static_response 的参数：访问 localhost:9080 将返回 new response
curl -X PATCH \
  http://localhost:2019/config/apps/http/servers/example/routes/0/handle/0/body \
  -H 'Content-Type: application/json' \
  -d '"new response"'

# 2. 在索引 0 插入压缩模块，处理链变为 encode → static_response
curl -X PUT \
  http://localhost:2019/config/apps/http/servers/example/routes/0/handle/0 \
  -H 'Content-Type: application/json' \
  -d '{"handler":"encode","encodings":{"gzip":{}}}'

# 3. 删除索引 0 的压缩模块，恢复为只有 static_response 的链
curl -X DELETE \
  http://localhost:2019/config/apps/http/servers/example/routes/0/handle/0
```

任一步后均可通过 `GET /config/apps/http/servers/example/routes/0/handle` 查看当前处理链。这里展示的是配置和链结构的变化；是否实际压缩响应还取决于客户端协商及压缩模块的匹配条件。每次修改都会触发配置加载流程，不是直接修改旧模块实例。

## 典型使用场景

- **网关或多租户平台接入服务**：增加域名、路径、上游服务，并给不同路由组合不同的鉴权、请求头处理等步骤，无须随配置变化发布代理程序。
- **在线调整 ACL**：例如为 operator 新增创建订单的权限，只需更新 DB 规则及内存快照；若需要给一条原本没有 ACL 的路由增加 ACL 处理步骤，才涉及策略选择或处理链变更。
- **灰度和蓝绿发布**：更新路由或上游配置以切换流量，必要时恢复旧配置。具体分流方式取决于所选模块的能力。
- **控制平台自动下发配置**：控制平台根据租户操作或发布事件生成配置，再调用代理的管理 API。多实例分发和一致性仍需由外部平台负责。

选型时应区分“动态更新业务规则”和“动态编排处理链”。当前已确认前者足够：Pingora 的固定 hook 加共享配置快照可覆盖路由绑定和规则更新；Caddy 同样需要接入业务 ACL 实现。下一步应重点验证规则生效时延、多实例配置一致性，以及策略撤销后中断已有连接或流的能力。

参考：[Caddy 模块生命周期](https://caddyserver.com/docs/architecture#module-lifecycle)、[配置热加载 API](https://caddyserver.com/docs/api#post-load)、[官方参数更新示例](https://caddyserver.com/docs/api-tutorial#config-traversal)、[数组插入 API](https://caddyserver.com/docs/api#put-configpath)、[删除 API](https://caddyserver.com/docs/api#delete-configpath)、[forward_auth 外部鉴权](https://caddyserver.com/docs/caddyfile/directives/forward_auth)、[Pingora ProxyHttp](https://docs.rs/pingora-proxy/latest/pingora_proxy/trait.ProxyHttp.html)、[本地 HttpModules 实现](/home/po/now/pingora/pingora-core/src/modules/http/mod.rs:121)。
