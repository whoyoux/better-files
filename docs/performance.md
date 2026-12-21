# Local directory scans

Measured 21 December 2026 on an Apple M1 MacBook Air with 16 GB RAM, macOS 27.2.1, APFS SSD and Rust 1.100.1. The optimized driver ran 50 measured iterations per directory after one warm-up. It used empty files named `file-1.rs` through `file-N.rs`, with no subfolders or links.

| Files | First 128 entries p50 | First 128 entries p95 | Full list p50 | Full list p95 |
| ---: | ---: | ---: | ---: | ---: |
| 10,000 | 0.49 ms | 0.99 ms | 31.46 ms | 36.97 ms |
| 100,000 | 0.58 ms | 1.17 ms | 341.94 ms | 401.43 ms |

The first sample ends when the scan produces a sorted preview of the first 128 directory entries. The final rows can change order after the full scan. Full time includes metadata, sorting and the initial visible index. These are warm filesystem measurements. They exclude task scheduling, GPUI layout, drawing and display latency. First-frame performance, cold cache, network shares and Windows remain unmeasured.

To repeat, compile the standalone driver and point it at a disposable fixture with at least 128 entries. The driver reads the directory 51 times.

```sh
rustc -O --edition 2024 scripts/scan-bench.rs -o target/scan-bench
target/scan-bench /path/to/fixture
```
