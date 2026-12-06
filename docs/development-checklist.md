# Aster Browser development checklist

| Phase | Status | Verified work and remaining scope |
| --- | --- | --- |
| 1. Audit | Partial | Reviewed PR #4, its workflows, lockfile and browser modules. Formatting, Clippy, tests and Linux compilation are reproducible. A comprehensive memory, race and conformance audit remains open. |
| 2. Networking | Partial | Pooled HTTP(S), TLS, cancellation, redirects, cookies, bounded caching and transfers, search prefixes, history and reload. Pending broader encoding and cache semantics, retry policy, streaming upload support, and live provider coverage. |
| 3. HTML | Partial | Shared HTML5 tree, semantic text, Unicode, inline links, ordered and unordered lists, text tables, alternative text, selection and native wrapping. Pending image painting, fragment scrolling and general layout. |
| 4. Forms | Partial | Native form area, successful controls, keyboard submission, reset, validation subset, same-origin HTTPS uploads and submit overrides. Pending document-order positioning, native date/time pickers, complete validation and serialization. |
| 5. CSS | Partial | Tokenized embedded and inline CSS, bounded selector matching and cascade, visibility and page appearance. Pending broader properties, external stylesheets, per-element rendering, box model, flexbox, grid, viewport media queries and invalidation. |
| 6. JavaScript | Partial | Opt-in worker, bounded IPC, execution budgets, basic DOM, lifecycle callbacks and Promise checkpoints. Pending broader node and event APIs, timers, console, script and module policies and origin-aware Fetch/XHR. |
| 7. Security | Partial | TLS verification, downgrade checks, credential and upload constraints, download safety, RustSec, Linux x86-64 worker syscall filtering. Pending Windows isolation, full CSP/CORS, browser origin isolation and permissions. |
| 8. Performance | Partial | Bounded renderer, history, network buffers and cancellation. Pending comparative benchmarks, incremental rendering, profiling and lower-memory history. |
| 9. Advanced features | Pending | Search aggregation, reader and low-resource modes, privacy profiles, local library, inspector, find, tabs and restoration, engine settings, themes and accessibility improvements. |
| 10. CI and release | Partial | Locked cross-platform checks, RustSec, GUI smoke and checksum packaging. A v0.2.1 public prerelease requires the verified draft workflow on the release revision. Interactive Windows GUI verification remains open. |
