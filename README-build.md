# Build and verify Aster Browser 0.2.1

Install stable Rust with rustfmt and Clippy. On Windows, install the MSVC C++ build tools. On Debian or Ubuntu, install the FLTK native library development packages listed in [Linux CI](.github/workflows/linux.yml). The FLTK build uses its platform C++ bundle.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
```

Run `target/release/aster-browser` on Linux or `target/release/aster-browser.exe` on Windows. Pass an optional URL or quoted search query to open it on startup. The Linux GUI regression uses Python 3, Xvfb, xauth, xdotool, and OpenSSL to generate temporary TLS test certificates.

```sh
xvfb-run -a -s "-screen 0 1200x900x24" python3 tests/gui_smoke.py target/release/aster-browser
```

## Builds and release verification

Windows CI builds with the x64 MSVC target and uploads both an executable and a ZIP with a checksum. Linux CI builds and smoke-tests the release executable, then uploads a tarball with a checksum. Both workflows use the committed lockfile. RustSec scans the lockfile on pull requests, development pushes and a weekly schedule.

The prerelease workflow uses all three checks. It prepares a draft containing the Windows ZIP, Linux tarball, lockfile, source commit, and SHA-256 manifest. Publishing requires a manual run on the matching source revision with `publish` enabled. The workflow verifies the stored assets and checksums before publishing. Experimental releases are marked as prereleases.

Verify a downloaded release bundle alongside its manifest and the other release assets with `sha256sum --check SHA256SUMS.txt`. On Windows PowerShell, compare `Get-FileHash <asset> -Algorithm SHA256` with the corresponding line in the manifest.
