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
| Launch to first content | 765.000 | 1068.100 | 1249.000 | 10 |
| Process entry to first content | 656.000 | 943.850 | 1127.000 | 10 |

Peak RSS: `170622976` bytes.

### By phase

| Phase | n | Launch p50 ms | Launch p95 ms | Entry p50 ms | Entry p95 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| first_process | 1 | 1249.000 | 1249.000 | 1127.000 | 1127.000 |
| warm_restart | 9 | 762.000 | 843.000 | 655.000 | 712.400 |

## Runs

| Run | Phase | Launch to content ms | Entry to content ms | Peak RSS bytes |
| ---: | --- | ---: | ---: | ---: |
| 0 | first_process | 1249.000 | 1127.000 | 170622976 |
| 1 | warm_restart | 847.000 | 701.000 | 168869888 |
| 2 | warm_restart | 731.000 | 604.000 | 160333824 |
| 3 | warm_restart | 768.000 | 655.000 | 168230912 |
| 4 | warm_restart | 807.000 | 680.000 | 168181760 |
| 5 | warm_restart | 743.000 | 617.000 | 161153024 |
| 6 | warm_restart | 837.000 | 720.000 | 169820160 |
| 7 | warm_restart | 749.000 | 596.000 | 161923072 |
| 8 | warm_restart | 680.000 | 568.000 | 162512896 |
| 9 | warm_restart | 762.000 | 657.000 | 167428096 |

## Boundary

- first SwiftUI KiteColumnBrowser onAppear after the initial directory is loaded.
- The result is a first-content proxy, not a compositor-confirmed first frame.
- OS caches are not purged. Run 0 is the first process only; later runs use warm caches.
- Native interaction frame stalls remain outside this runner.
