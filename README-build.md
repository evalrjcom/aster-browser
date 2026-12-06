# Aster Browser 0.2 development build

Native Rust/FLTK text browser. Start with DuckDuckGo Lite or use engine prefixes in the address bar. Forms use native controls and support GET/POST; selected files require same-origin HTTPS multipart POST. Binary resources expose a Download button. Downloads never overwrite existing files. There are bounded response and upload sizes, a session cookie jar, no HTTPS downgrade redirects, and a limited cache for explicitly public responses.

HTML5 parsing, text rendering, internal links and a limited inline CSS cascade are implemented. This is not a full graphical CSS layout engine. JavaScript is off by default. To test the experimental QuickJS-NG DOM, run `aster-browser.exe --experimental-js`. Inline scripts only, per-document runtime, memory and execution budgets, no native APIs/network/modules and conservative CSP blocking. Not a production browser sandbox; do not enable experimental JavaScript on untrusted sites. DOM changes currently update the rendered text and title only; no event loop or script-created native controls.

CI: Windows MSVC release build, tests, Clippy and advisory formatting diagnostics. Download artifacts from Actions after success. No release is automatically published.

