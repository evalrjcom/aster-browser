# Aster Browser architecture

## Navigation and session

The FLTK thread owns the address bar, form widgets, text view and bounded history. A single network worker consumes one queued job at a time. A navigation generation invalidates obsolete GET work and stale deliveries. Back and Forward restore up to eight in-memory pages, with password input values and file picker paths removed. Reload bypasses the page cache and replaces the current snapshot. Closing the window ends the browser session.

The worker reuses reqwest clients for pooling, rustls certificate and hostname validation against platform trust roots, compression and request deadlines. Async GET and explicit form and download requests share a bounded session cookie jar with public-suffix validation. Redirects reject unsupported schemes, credentials, HTTPS downgrades and repeated targets. The blocking client additionally rejects cross-origin redirects that would preserve a submitted request body. Form actions get a fresh origin check before dispatch. Caching is off by default and becomes unavailable after any observed cookie response in an opted-in session. Downloads are staged beside the user-selected destination and committed only after the transfer completes, using an operation that preserves existing files. Bodies, downloads and uploads have independent size caps.

The browser currently uses a session-only cookie jar and has no per-site cookie permissions or disk cache. Cancel closes active GET I/O. HTML parsing and experimental script preparation run after the network step, and any stale result is discarded. Explicit form requests and downloads retain their own deadline. Application HTTP caching and content detection implement conservative subsets of browser standards.

## Document and forms

Aster checks decoded byte size and a conservative markup count before building one HTML5 tree per response. Aster traverses it to extract a title, form metadata, text, and optional JavaScript input. The text renderer computes UTF-8 link ranges alongside output and respects the visibility rules it supports. FLTK uses the ranges to underline and activate links while retaining text selection. Tables are rendered as text rows and images use alternative text. Native form widgets appear in a separate compact scroll area. CSS uses the cssparser tokenizer and Servo selector matcher for embedded and inline declarations. Supported rules include attribute selectors, structural selectors, specificity, declaration priority, page text and background appearance, and visibility. Styles marked for screen or all media apply. The engine skips other media conditions and relational selectors. The renderer budgets stylesheet candidate visits, tree depth, and output size.

Areas still in development include a graphical CSS box model, per-element fonts and colors, external stylesheets, responsive layout beyond native line wrapping, image painting, fragment positioning, document-order control placement, and comprehensive form validation.

## JavaScript boundary

The app starts a short-lived child with piped JSON, a nearly empty environment, a wall-clock deadline, and a bounded result. QuickJS-NG also has heap, stack, interruption and microtask limits. On Linux x86-64, the worker closes inherited descriptors above standard I/O and installs a seccomp syscall allowlist before reading the request. If that setup fails, the worker exits before evaluating JavaScript. Windows and other platforms currently use subprocess isolation and runtime limits.

The worker has a small inline DOM bridge, Promise checkpoints and lifecycle callbacks. It exposes no browsing network APIs, external script loader or filesystem API. A CSP response header or matching meta policy suppresses inline script evaluation conservatively. The worker returns a title and an optional text replacement. Title-only updates preserve the native renderer and its link ranges. Full DOM event propagation, native event dispatch, timers, script modules, CSP enforcement, CORS, Fetch, XHR, and style invalidation remain pending. JavaScript defaults to off on every platform.
