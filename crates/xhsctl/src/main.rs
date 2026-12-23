//! `xhsctl` 二进制入口。CLI 与 MCP 服务在后续里程碑接入。

fn main() {
    println!("xhsctl {}", env!("CARGO_PKG_VERSION"));
}
