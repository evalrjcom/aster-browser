# Aster Browser

Aster is an experimental Rust desktop browser with a native FLTK interface, its own text renderer, native HTTP and HTTPS, and an optional QuickJS-NG worker.

The development version is **0.2.1**. The public release is **v0.2.0**. Use the Windows and Linux Actions artifacts for development builds or see [GitHub Releases](https://github.com/evalrjcom/aster-browser/releases) for published versions.

## Browsing

- Enter an HTTP(S) URL or a search query in the address bar. DuckDuckGo Lite is the default. Use `ddg:`, `google:`, `bing:`, `brave:`, `yahoo:`, `ecosia:` or `startpage:` to select a search engine for a query. Provider markup and availability can change.
- Follow underlined links in the document. Drag to select text and copy it with the platform’s copy shortcut.
- Back and Forward restore in-memory snapshots. Reload fetches the selected URL with GET and refreshes its history entry. Stop cancels navigation or reload. Form submissions and downloads run to completion or time out.
- Edit supported forms in the scrollable form area. Use Reset when offered. Enter in a single-line input submits through the default submit control when eligible. File uploads require an explicit file selection and same-origin HTTPS multipart POST.
- Use Download to save a supported attachment or binary resource. The destination must be new. The app prompts for an alternate origin before submitting a cross-origin form and blocks HTTPS-to-HTTP submissions.

JavaScript is off by default. `--experimental-js` enables the limited inline worker. Use trusted pages for experiments, especially on platforms without a worker syscall filter. `--public-cache` enables short-lived anonymous public-page caching. Aster disables it for the rest of the session when a server sends a cookie.

[Build and verification](README-build.md) · [Architecture and limits](docs/architecture.md) · [Development checklist](docs/development-checklist.md) · [Changelog](CHANGELOG.md)
