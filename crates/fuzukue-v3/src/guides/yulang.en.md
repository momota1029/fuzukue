Try writing a Yulang function that doubles an integer. Save this as `main.yu`.

```yulang
pub twice (x: int) = x + x
my n = twice 21
say n

mod test numbers:
    my answer = 42 assert_eq (twice 21)
```

`pub` exports a definition. `my` keeps it local. The annotation `x: int` declares an integer argument. Yulang infers the return type. `twice 21` calls the function and `say` prints the result.

Run these commands in the folder containing the file.

1. `yulang check --types main.yu` checks the types. The output `twice: int -> int` means the function takes an integer and returns one.
2. `yulang run main.yu` prints `42`.
3. `yulang test main.yu` checks the assertion inside `mod test`. Changing the expected value from `42` to `41` makes the test fail even though the program prints the same result.

Fuzukue bundles typesetting tools and a language server. Install the [Yulang CLI](https://github.com/momota1029/yulang/releases) separately in the environment where you run these commands.

Use `/help yumark` for documents and equations, or `/help yu-dev` for a project with multiple files.
