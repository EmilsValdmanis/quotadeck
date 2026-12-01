<p align="center">
  <img src="assets/branding/header.svg" alt="QuotaDeck" width="100%">
</p>

See how much quota your coding assistants have left and when it resets, right on a Stream Deck key. QuotaDeck works with **Codex, Claude, Antigravity (Gemini), Grok, Muse, Cursor, GitHub Copilot, and OpenCode Go**.

<p align="center">
  <img src="assets/branding/tiles.svg" alt="Three example keys showing the remaining allowance and time until reset" width="820">
</p>

## Set up your first key

1. On Linux x86_64, open **OpenDeck 2.13.1 or later → Settings → Plugins** and install the QuotaDeck `.streamDeckPlugin` package.
2. Drag **QuotaDeck** onto a key and choose your provider. Use the account you’re signed in to locally. For Codex, select an account directory.
3. Read the percentage to see your remaining quota. The white tick shows how much of the window’s time remains. Keys refresh automatically, and pressing a key refreshes it immediately.

[Releases](https://github.com/EmilsValdmanis/quotadeck/releases) · [Provider setup](docs/providers.md) · [OpenDeck](https://github.com/nekename/OpenDeck)

Existing OpenDeck keys can keep their settings when you upgrade. [Migrate your keys](CONTRIBUTING.md#migrating-existing-keys)

## Build from source

From the repository root, run `./scripts/package.sh`. The installable package appears in `dist/`. Building requires Rust, `jq`, `zip`, and `flock`.

[Development and tests](CONTRIBUTING.md) · [MIT license](LICENSE)
