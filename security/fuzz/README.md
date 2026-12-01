# Cargo-fuzz 与 Proptest

对于不变量测试、差分测试等需求，[**cargo-fuzz**](https://github.com/rust-fuzz/cargo-fuzz) 和 [**proptest**](https://github.com/proptest-rs/proptest) 一般选一个即可。它们都能自动生成输入并检查性质，主要区别在于输入的搜索策略：

- **Proptest**：根据设计者的先验知识，用 strategy 指定输入范围、约束和采样分布，通常不根据覆盖率调整后续生成。
- **Cargo-fuzz（libFuzzer）**：根据覆盖率等运行时反馈，保留有价值的输入并继续变异，动态调整搜索方向。它也可以结合结构化输入、字典等先验知识。

改变的是搜索策略，不是输入空间本身。覆盖率反馈让 fuzzer 能积累中间成果，但覆盖率不直接代表与 bug 的距离。

![fuzz 对比](./fuzz-comp.svg)

## 例子：同一个账户给自己转账

假设测试下面的接口，其中 `from` 和 `to` 是账户 ID：

```rust
fn transfer(from: u64, to: u64, amount: u64) {
    // 假设存在 bug：from == to 时，余额被错误地增加。
}
```

如果每次独立、均匀地生成两个 `u64`，则 `P(from == to) = 1 / 2^64`。即使执行十亿次，命中同账户的概率也几乎为零。

Proptest 可以显式指定：90% 生成独立的账户 ID，10% 专门生成同一个账户 ID：

```rust
use proptest::prelude::*;

let accounts = prop_oneof![
    9 => (any::<u64>(), any::<u64>()),
    1 => any::<u64>().prop_map(|id| (id, id)),
];
```

这样执行几十次就很可能覆盖同账户场景，再用“转账前后总余额不变”等断言发现错误。这里的效率来自设计者事先知道这个关系值得重点测试。

Cargo-fuzz 则会变异已有输入，将产生新覆盖的输入保留在 corpus 中，作为后续搜索的起点；比较反馈和复制片段等变异也可能帮助构造 `from == to`。它不是每次重新独立、均匀采样，所以不能直接用上面的概率估算它的耗时。

**区别是：proptest 主要由人提前指定怎样采样；coverage-guided fuzzing 根据程序执行反馈持续调整搜索。** 如果反馈无法区分关键输入，fuzz 同样需要更好的输入设计。两者最终都需要不变量、差分比较等机制来判断结果是否正确。
