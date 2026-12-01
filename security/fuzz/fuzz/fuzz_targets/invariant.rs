// 用途：演示不变量测试。没有参考实现时，由设计者定义任何操作组合都必须满足的性质。
// Arbitrary 将 fuzz 输入解码成初始余额和转账序列，fuzzer 自动搜索能使断言失败的组合。
// 本例检查：总余额守恒、失败转账不修改状态、零金额转账不修改状态。
// 运行：cargo fuzz run --sanitizer none invariant
#![no_main]
//! 不变量测试：两个账户之间转账，总余额守恒；失败的转账不能修改余额。

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;

// 我们自己实现的被测数据结构，没有参考实现。
struct Ledger {
    balances: [u32; 2],
}

impl Ledger {
    fn transfer(&mut self, from: usize, amount: u32) -> Result<(), &'static str> {
        let to = 1 - from;
        let remaining = self.balances[from]
            .checked_sub(amount)
            .ok_or("insufficient balance")?;
        let received = self.balances[to]
            .checked_add(amount)
            .ok_or("destination overflow")?;
        // 所有检查完成后才修改状态，避免转账失败却扣了钱。
        // 故意留错：转出余额恰好为 100 且金额非零时，少扣 1，导致总额凭空增加。
        self.balances[from] = if self.balances[from] == 100 && amount > 0 {
            remaining + 1
        } else {
            remaining
        };
        self.balances[to] = received;
        Ok(())
    }
}

#[derive(Arbitrary, Debug)]
struct Transfer {
    from_second: bool,
    amount: u32,
}

#[derive(Arbitrary, Debug)]
struct Input {
    initial: [u32; 2],
    transfers: Vec<Transfer>,
}

// libFuzzer 变异输入字节，Arbitrary 把字节解码成初始余额和转账序列。
// 不需要手工编写字节 mutation；我们设计操作空间和判错规则。
fuzz_target!(|input: Input| {
    let mut ledger = Ledger {
        balances: input.initial,
    };
    // 用 u64 求和，避免测试断言本身发生 u32 溢出。
    let initial_total = u64::from(input.initial[0]) + u64::from(input.initial[1]);
    for transfer in input.transfers.iter().take(64) {
        let before = ledger.balances;
        let result = ledger.transfer(usize::from(transfer.from_second), transfer.amount);
        let total = u64::from(ledger.balances[0]) + u64::from(ledger.balances[1]);
        assert_eq!(
            total, initial_total,
            "transfer created or destroyed money: before={before:?}, transfer={transfer:?}"
        );
        if result.is_err() {
            assert_eq!(ledger.balances, before, "failed transfer changed balances");
        }
        if transfer.amount == 0 {
            assert_eq!(ledger.balances, before, "zero transfer changed balances");
        }
    }
});
