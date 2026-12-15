# Contributing

Thanks for helping improve QuotaDeck.

## Development setup

On Linux x86_64, install a current Rust toolchain, Node.js, Python 3, `sqlite3`, `jq`, `zip`, and `flock`
(from util-linux). Clone the repository and run:

```bash
cargo test --locked
```

Before opening a pull request, run the complete local gate:

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
node --check assets/propertyInspector/inspector.js
node --test tests/inspector.test.cjs
python3 tests/test_migration.py
./scripts/package.sh
```

The default suite uses synthetic accounts and runs offline. To exercise the
actual adapter for a signed-in provider, select one provider ID in the
environment where its CLI or credential is available.

```bash
LIVE_PROVIDER=antigravity cargo test --locked providers::tests::live_provider -- --ignored --exact --nocapture
```

Valid IDs are `codex`, `antigravity`, `claude`, `grok`, `muse`, `cursor`,
`copilot` and `opencode-go`. A successful smoke test reports the number of
quota windows. It requires an account with a measurable allowance.

## Performance measurements

Run the optional microbenchmarks in release mode, one at a time:

```bash
cargo test --release --locked benchmark_ -- --ignored --nocapture --test-threads=1
```

The benchmarks report the median of seven samples. The rendering test cycles
through six tile states to measure drawing, PNG encoding and base64 conversion.
A second pass keeps an image cache per key to measure unchanged repaints.
The polling test covers 32 visible keys sharing four accounts.

Compare runs on the same machine under similar load. These measurements cover
local CPU work and exclude OpenDeck transport, CLI startup and network latency.

To inspect the six PNGs with fixed timestamps, run the following command.

```bash
QUOTADECK_RENDER_DIR=target/tiles cargo test --locked renders_all_tile_states
```

## Migrating existing keys

Install the QuotaDeck plugin in OpenDeck and quit OpenDeck. From the QuotaDeck
checkout or unpacked plugin directory, run the migration and reopen OpenDeck.

```bash
python3 scripts/migrate-profiles.py
```

Add `--dry-run` to preview the affected profiles. Each changed profile gets a
`.bak` file beside it. To undo, quit OpenDeck, copy the backup over the profile
path printed by the script, and reopen OpenDeck with the previous plugin installed.

## Testing with OpenDeck

Build the package with `./scripts/package.sh`, install the resulting
`.streamDeckPlugin` file in OpenDeck, and test at least one signed-in account.
When changing account lifecycle or cache behavior, also test two tiles sharing
one `CODEX_HOME`.

Never add provider credentials, `auth.json`, account email addresses, or generated
OpenDeck logs to fixtures or bug reports. Fixtures should contain synthetic
account data only.

## Pull requests

Keep changes focused, explain user-visible behavior, and include tests for
protocol parsing, cache behavior, or rendering changes. Screenshots from the
physical device are especially useful for tile-layout changes.

## Releases

To publish a version, update the version in `Cargo.toml` and `assets/manifest.json`,
then refresh `Cargo.lock`. Packaging checks that both versions match.
Once the change reaches `main`, GitHub Actions tests and packages the
plugin, then publishes `v<version>` with GitHub-generated release notes and
the installable `.streamDeckPlugin` attached. If publishing is interrupted,
rerun the workflow for that commit to finish the draft.
