# Comedy is Art

A single-user, self-hosted comedy writing practice app. Rust + SQLite, built for a
Raspberry Pi Zero 2 W. AGPL-3.0.

- Build spec: [`docs/SPEC.md`](docs/SPEC.md)
- Approved designs: [`docs/design/index.html`](docs/design/index.html)
- Running it on a Raspberry Pi: [`docs/INSTALL.md`](docs/INSTALL.md) (release binaries, systemd unit, Caddy, backups)
- The Android app: [`docs/ANDROID.md`](docs/ANDROID.md)

## Run

```sh
cargo run              # same as `cargo run -- serve`
```

Then open <http://localhost:8087>. In debug builds, <http://localhost:8087/dev/signin>
signs you in as the owner without setup (the route does not exist in release builds).

| Variable | Default |
|---|---|
| `COMEDY_DATA_DIR` | `./data` (holds `comedy.db` and `secret.key`, both `0600`) |
| `COMEDY_BIND` | `127.0.0.1:8087` |
| `COMEDY_PUBLIC_URL` | `http://localhost:8087` |
| `COMEDY_ANDROID_CERT` | none (signing certificate of your Android app build) |

Other commands: `comedy reset-code` (lost password or locked out), `comedy backup <file>`.

The Android app in [`android/`](android/) is a shell that opens your server: see [`docs/ANDROID.md`](docs/ANDROID.md).

## Check

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Feature work follows the rules in SPEC section 3: each feature edits only its own
module, templates, static files, tests and reserved migration.
