# Provider setup

Each key reads the selected provider's usage in the environment where OpenDeck runs.
Codex supports choosing a separate account directory per key. The other providers
use the active local sign-in or the credential described below.

| Provider | Where the plugin reads quota | Setup |
| --- | --- | --- |
| Codex | Codex app-server account windows and earned reset credits | Sign in with the Codex CLI, then select a discovered account or enter its `CODEX_HOME`. |
| Antigravity (Gemini) | Gemini and third-party model groups from `agy -p /usage --output-format json` | Install and sign in to a recent Antigravity CLI. |
| Claude | Session, weekly and model-specific windows from Claude Code’s `get_usage` control request | Sign in to a subscription with a recent `claude` CLI supporting this request. |
| Grok | Included Grok CLI credits for the billing period, plus the separate monthly allowance on applicable unified plans | Run `grok login`. The plugin reads the public Grok sign-in from `$GROK_HOME/auth.json` (default `~/.grok/auth.json`). Open Grok to renew an expired sign-in. |
| Muse | Session and weekly allowance from `muse usage --json` | Use Muse Code 1.4.13 or later and run `muse login` with a subscription. |
| Cursor | Combined or separate usage pools from Cursor’s dashboard service | Sign in to Cursor Agent with `agent login`, or supply `CURSOR_AUTH_TOKEN`. Keyring-backed CLI sign-ins need `secret-tool`. A readable desktop access token can also be loaded with `sqlite3`. |
| GitHub Copilot | Metered AI credits, premium interactions, chat or completions reported by GitHub’s personal quota endpoint | Use a github.com Copilot sign-in, a compatible `gh auth login`, or set `COPILOT_GITHUB_TOKEN`, `GH_TOKEN` or `GITHUB_TOKEN`. Keyring-backed Copilot sign-ins need `secret-tool`. |
| OpenCode Go | Rolling five-hour, weekly and monthly allowances for the Go workspace | Connect a Go workspace in OpenCode 2, or supply `OPENCODE_GO_API_KEY` or `OPENCODE_API_KEY`. A standalone OpenCode 2 Go key can also be read with `sqlite3`. OpenCode 1 credential files are supported. |

Direct HTTPS reads require `curl`. OpenDeck needs the same provider executables, environment variables, and sign-in as your terminal. If a key says **Sign in** or **Unavailable**, open its settings to see what the provider reported. A key with an amber dot is showing its last successful reading.

QuotaDeck requests usage information without sending model prompts. It keeps readings in memory and credentials out of key settings.
