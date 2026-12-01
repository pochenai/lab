## Run
```
RUSTFLAGS='-C link-arg=-lgcc' cargo afl build --release
AFL_I_DONT_CARE_ABOUT_MISSING_CRASHES=1 \
  cargo afl fuzz -i in -o out-release -x packet.dict \
  target/release/fuzz_target_1
```

## 结论
AFL总体的探索效率有点低，不给in/out不让run，并且MAGIC很久没探索出来，所以用libfuzzer就可以了