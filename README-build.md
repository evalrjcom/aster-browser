# Aster Browser 0.2.1 development build

Native Rust/FLTK text browser. Start with DuckDuckGo Lite or use engine prefixes in the address bar. Forms use native controls and support GET/POST; selected files require same-origin HTTPS multipart POST. Binary resources expose a Download button. Downloads never overwrite existing files. There are bounded response and upload sizes, a session cookie jar, no HTTPS downgrade redirects, and a limited opt-in cache for explicitly public responses without forms (use `--public-cache`; off by default).

HTML5 parsing, text rendering, internal links and a limited inline CSS cascade are implemented. This is not a full graphical CSS layout engine. JavaScript is off by default. To test the experimental QuickJS-NG DOM, run `aster-browser.exe --experimental-js`. Inline scripts only, per-document runtime, memory and execution budgets, no native APIs/network/modules and conservative CSP blocking. Not a production browser sandbox; do not enable experimental JavaScript on untrusted sites. DOM changes currently update the rendered text and title only; no event loop or script-created native controls.

CI: Windows MSVC release build, tests, Clippy and advisory formatting diagnostics. Download artifacts from Actions after success. New versions create draft prereleases; use the manual release workflow with publish enabled to validate and publish.


## 0.2.1 audit

- Honor HTTP charset and byte-order marks; treat non-HTML as text, not scripts or forms.
- Ask before cross-origin form submission, reject oversized forms rather than sending partial values, preserve select order and search pagination.
- Limit CSS and JavaScript work/output; respect basic HTML base URLs and reject credential-bearing links.
- Verify the checksum against the uploaded ZIP digest for each future prerelease.

The browser remains experimental; full CSS/DOM compliance, OS-level JS isolation and interactive Windows testing are not complete.

## Engineering improvements

- `Cargo.lock` is committed; all ordinary build, test and release steps use `--locked`.
- QuickJS runs in a dedicated child of the browser executable, with bounded JSON IPC, an empty environment (except Windows SystemRoot), and a three-second wall-clock deadline. It is not an OS-level privilege sandbox; do not enable experimental JavaScript on untrusted websites.
- The experimental DOM provides limited lifecycle and custom event dispatch, basic tree mutation and text/title output. Native UI event dispatch and full standards compliance remain incomplete.
- A single parsed HTML document is shared by the title, text renderer, links, forms and script preparation. CSS cascade supports a bounded subset of simple selectors, specificity, importance and body/root inheritance; graphical layout is still out of scope.
- Tokio cancels superseded GET network futures. Explicit POSTs and downloads are never silently discarded. Back/Forward restore up to eight in-memory document snapshots without reissuing POST requests; snapshots omit password and local file picker values.
- Windows and Linux CI build and run tests, including a real subprocess protocol fixture and local HTTP cancellation fixture. RustSec scans the lockfile on relevant changes and on a weekly schedule. Linux binaries require standard desktop libraries.
