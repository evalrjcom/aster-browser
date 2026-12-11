# Changelog

## 0.2.1 (development)

- Added underlined inline links, ordered-list numbering, Unicode-safe rendering limits, and Reload and Stop. Back and Forward restore bounded snapshots without replaying submissions.
- Hardened redirect loops, cache eligibility, attachment handling and HTTPS form submission. Rustls verifies certificates against the native trust store. Added form Reset and Enter handling, option identity, fieldset ownership fixes and resource limits.
- Replaced string-split CSS with tokenized rules, standards-based selector specificity and recovery from malformed declarations.
- Added bounded QuickJS Promise checkpoints and a Linux x86-64 worker syscall allowlist. JavaScript remains opt-in.
- Enforced formatting and Clippy in Windows and Linux CI, added an Xvfb navigation and form smoke test, and prepared checksum-verified prerelease packaging for both platforms.


### Follow-up audit

- Bounded session cookies and outgoing cookie headers, rejected public-suffix domains, and enforced secure-cookie update rules.
- Staged downloads until complete, skipped ambiguous HTML media types, bounded decoded content and markup, and removed the completion delay from cancellable HTTP reads.
- Preserved disabled select placeholders and duplicate option labels, ignored unsupported readonly attributes, normalized submitted line endings, and protected Unix upload opens from blocking on nonregular files.
- Preserved links on JavaScript title-only edits and corrected DOM reparenting and cycle handling. Added regression and native GUI coverage.

### Verification and responsiveness

- Shared immutable render data across session history, the page cache, and the visible page. Linux CI records first render and peak memory.
- Extended Stop and superseded-navigation cancellation through HTML parsing, CSS matching, text rendering, form discovery, and the experimental script worker.
- Added continuous engine fuzzing and a Windows native form and download smoke test.

- Updated the locked JSON dependency to address newly published RustSec advisories.
