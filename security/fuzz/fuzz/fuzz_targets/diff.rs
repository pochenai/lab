// 用途：演示差分测试。把相同的操作序列交给被测实现和可信的参考实现，寻找行为差异。
// Arbitrary 将 fuzz 输入解码成增删查序列，分别驱动自实现 TinyMap 和标准库 BTreeMap。
// 每步比较操作返回值和完整内容；任何不一致都会触发断言，让 fuzzer 保存复现输入。
// 运行：cargo fuzz run --sanitizer none diff

#![no_main]

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use std::collections::BTreeMap;

// 被测实现：用 Vec 保存键值对，删除时不保证内部顺序。
#[derive(Default)]
struct TinyMap(Vec<(u32, u16)>);

impl TinyMap {
    fn insert(&mut self, key: u32, value: u16) -> Option<u16> {
        // 故意留错：特殊 key 写入错误的 value，交给差分断言发现。
        let value = if key == 0xDEAD_BEEF {
            value.wrapping_add(1)
        } else {
            value
        };
        if let Some((_, old)) = self.0.iter_mut().find(|(k, _)| *k == key) {
            return Some(std::mem::replace(old, value));
        }
        self.0.push((key, value));
        None
    }

    fn remove(&mut self, key: u32) -> Option<u16> {
        let index = self.0.iter().position(|(k, _)| *k == key)?;
        Some(self.0.swap_remove(index).1)
    }

    fn get(&self, key: u32) -> Option<u16> {
        self.0.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }
}

// libFuzzer 变异字节，Arbitrary 将字节解码为有类型的操作序列。
#[derive(Arbitrary, Debug)]
enum Operation {
    Insert { key: u32, value: u16 },
    Remove { key: u32 },
    Get { key: u32 },
}

#[derive(Arbitrary, Debug)]
struct Input {
    ops: Vec<Operation>,
}

fuzz_target!(|input: Input| {
    let mut actual = TinyMap::default();
    let mut model = BTreeMap::new();
    // 可参考的技巧：限制每轮执行的操作数，控制单个用例成本，留出时间探索更多序列。
    // 128 只是本例的选择；上限太小会漏掉需要更长操作历史才能触发的问题。
    for op in input.ops.iter().take(128) {
        // 可参考的技巧：用 key % 16 可增加重复 key 的交互；本实验保留完整 u32，
        // 否则特殊 key 0xDEAD_BEEF 会被映射掉，故意设置的错误将无法触发。
        match *op {
            Operation::Insert { key, value } => {
                assert_eq!(actual.insert(key, value), model.insert(key, value));
            }
            Operation::Remove { key } => {
                assert_eq!(actual.remove(key), model.remove(&key));
            }
            Operation::Get { key } => {
                assert_eq!(actual.get(key), model.get(&key).copied());
            }
        }

        // 不变量：每一步之后，全部键值对都与模型一致，没有丢失、重复或多余项。
        // 排序副本再比较，避免把 TinyMap 合法的内部乱序误判为错误。
        let mut entries = actual.0.clone();
        entries.sort_unstable();
        let expected: Vec<_> = model.iter().map(|(&k, &v)| (k, v)).collect();
        assert_eq!(entries, expected, "contents differ after {op:?}");
    }
});
