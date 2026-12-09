# Kite startup performance

- Platform: `darwin`
- App: `Kite.app`
- Versions: `0.6.99`
- Fixture entries: `10000`
- Target event: `macos.first_content`
- OS: `27.0.1` (`arm64`)
- CPU: `Apple M1 Max`
- Memory: `68719476736` bytes

| Metric | p50 ms | p95 ms | max ms | n |
| --- | ---: | ---: | ---: | ---: |
| Launch to first content | 800.000 | 1106.100 | 1305.000 | 10 |
| Process entry to first content | 672.500 | 708.400 | 721.000 | 10 |

Peak RSS: `172195840` bytes.

### By phase

| Phase | n | Launch p50 ms | Launch p95 ms | Entry p50 ms | Entry p95 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| first_process | 1 | 1305.000 | 1305.000 | 651.000 | 651.000 |
| warm_restart | 9 | 799.000 | 847.000 | 675.000 | 709.800 |

## Runs

| Run | Phase | Launch to content ms | Entry to content ms | Peak RSS bytes |
| ---: | --- | ---: | ---: | ---: |
| 0 | first_process | 1305.000 | 651.000 | 172195840 |
| 1 | warm_restart | 787.000 | 668.000 | 168148992 |
| 2 | warm_restart | 801.000 | 670.000 | 170934272 |
| 3 | warm_restart | 710.000 | 585.000 | 164331520 |
| 4 | warm_restart | 799.000 | 668.000 | 169377792 |
| 5 | warm_restart | 863.000 | 721.000 | 167968768 |
| 6 | warm_restart | 787.000 | 678.000 | 170328064 |
| 7 | warm_restart | 793.000 | 675.000 | 168345600 |
| 8 | warm_restart | 823.000 | 693.000 | 167559168 |
| 9 | warm_restart | 810.000 | 686.000 | 168689664 |

## Boundary

- first SwiftUI KiteColumnBrowser onAppear after the initial directory is loaded.
- The result is a first-content proxy, not a compositor-confirmed first frame.
- OS caches are not purged. Run 0 is the first process only; later runs use warm caches.
- Native interaction frame stalls remain outside this runner.
