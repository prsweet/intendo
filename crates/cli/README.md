# Cli

## Testing

You can test your changes to the `cli` crate by first building the main intendo binary:

```
cargo build -p intendo
```

And then building and running the `cli` crate with the following parameters:

```
 cargo run -p cli -- --intendo ./target/debug/intendo.exe
```
