<div align="center">
  <img src="./docs/assets/banner.svg" alt="xhsctl banner" width="100%">

  <h1>xhsctl</h1>

  <p><strong>Single-binary Rust CLI &amp; MCP Server for Xiaohongshu (RedNote)</strong><br>
  Zero Python / Node / browser deps · ~8.6 µs native signing · 49 read-only MCP tools · Local-first SQLite ops workbench</p>

  <p><a href="README.md">简体中文</a> · <strong>English</strong></p>

  <p>
    <a href="https://github.com/kabishou11/xhsctl/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/kabishou11/xhsctl/ci.yml?branch=main&style=flat-square&label=CI" alt="CI"></a>
    <img src="https://img.shields.io/badge/Rust-single%20binary-ea580c?style=flat-square&logo=rust&logoColor=white" alt="Rust">
    <img src="https://img.shields.io/badge/MCP-49%20read--only%20tools-6366f1?style=flat-square" alt="MCP">
    <img src="https://img.shields.io/badge/Skills-8%20modular-eab308?style=flat-square" alt="Skills">
    <img src="https://img.shields.io/badge/Signing-~8.6%20%C2%B5s%20%7C%20194%20KAT-10b981?style=flat-square" alt="Signing">
    <img src="https://img.shields.io/badge/License-Non--Commercial-ef4444?style=flat-square" alt="License">
  </p>

  <p>
    <a href="#quickstart">Quick Start</a> ·
    <a href="#agents">Works With</a> ·
    <a href="#comparison">Comparison</a> ·
    <a href="#features">Features</a> ·
    <a href="#mcp">MCP &amp; Skills</a> ·
    <a href="#safety">Safety</a> ·
    <a href="#community">Community</a> ·
    <a href="#sponsor">Sponsor</a>
  </p>
</div>

---

<table>
  <tr>
    <td width="25%" valign="top">
      <strong>⚡ Pure Rust · Zero Runtime Deps</strong><br>
      <sub>One ~16 MB binary with embedded QuickJS &amp; Chrome TLS fingerprints — no Python, Node, Docker, or browser. <strong>~8.6 µs</strong> signing, 194 byte-exact KAT vectors.</sub>
    </td>
    <td width="25%" valign="top">
      <strong>🤖 Built for AI Agents</strong><br>
      <sub>CLI + stdio MCP + Streamable HTTP MCP in one binary. 49 read-only tools, 4 prompts, 10 resources, 8 modular skills, plus <code>limit</code> / <code>fields</code> / <code>summary</code> context controls.</sub>
    </td>
    <td width="25%" valign="top">
      <strong>📊 Local-First Ops Loop</strong><br>
      <sub>Direct signed Creator Center analytics (impressions, CTR, traffic sources, audience demographics) + local SQLite for tracking, calendars, benchmarks, assets &amp; HTML/XLSX reports.</sub>
    </td>
    <td width="25%" valign="top">
      <strong>🛡️ Guardrails in Code</strong><br>
      <sub>Cross-process rate limits &amp; daily budget; instant halt on 461/471 for human QR verification; writes gated behind <code>dry-run → --yes → audit</code>; atomic <code>0700</code>/<code>0600</code> local storage.</sub>
    </td>
  </tr>
</table>

> **Positioning:** Not an auto-engagement or account-farm tool — a **local-first Xiaohongshu workbench** for developers, operators, and AI agents (**study &amp; personal non-commercial use only**).

---

<a id="quickstart"></a>
## 30-Second Quick Start

### 1. Install

```bash
# Option A: prebuilt release binary (SHA-256 verified; set XHSCTL_DOWNLOAD_BASE for mirrors)
curl -fsSL https://raw.githubusercontent.com/kabishou11/xhsctl/main/scripts/install.sh | bash

# Option B: build from source (cmake required for BoringSSL)
cargo build --release --locked -p xhsctl

# Option C: Docker (mount persistent state at /data)
docker build -f packaging/Dockerfile -t xhsctl .
docker run --rm -it -v xhsctl-data:/data xhsctl --help
```

### 2. Four Commands to Full Loop

```bash
# 1) Log in (QR / --phone / --cookie / headless --qr-out login.svg) & self-check
xhsctl login && xhsctl doctor

# 2) Read-only research: search + engagement distribution + keywords + Markdown brief
xhsctl research "AI 工具" --limit 20 --sort 2 --note-time 2 --save --md brief.md

# 3) Direct Creator Center analytics (no browser needed)
xhsctl creator login
xhsctl creator stats --period thirty
xhsctl creator notes --with-metrics --limit 20

# 4) Wire up Claude Code / Cursor / Codex / Gemini CLI in one shot
xhsctl mcp install --client auto
xhsctl skill install
```

<p align="center">
  <img src="./docs/assets/demo.svg" alt="xhsctl terminal demo" width="100%">
</p>

> **Live-verified status**: M0–M10 complete; verified on a real account for PC QR login, official redcaptcha QR risk recovery, `me` / `user` / `search`, Creator QR login, official Creator profile/stats/per-note metrics/note-detail, and single image-text publish. See [docs/live-test.md](docs/live-test.md) (Chinese).

---

<a id="agents"></a>
## Works With Your AI Agent

`xhsctl` speaks both **stdio MCP** and **Streamable HTTP MCP**. Run `xhsctl mcp install --client auto` to detect installed clients and merge config safely (with automatic backups):

| Claude Code | Claude Desktop | OpenAI Codex | Cursor |
|:---:|:---:|:---:|:---:|
| <img src="./docs/assets/agents/claude.svg" width="40" alt="Claude Code"><br>**Claude Code**<br><sub>one-shot `mcp install`</sub> | <img src="./docs/assets/agents/claude.svg" width="40" alt="Claude Desktop"><br>**Claude Desktop**<br><sub>one-shot `mcp install`</sub> | <img src="./docs/assets/agents/openai.svg" width="40" alt="OpenAI Codex"><br>**OpenAI Codex**<br><sub>one-shot `mcp install`</sub> | <img src="./docs/assets/agents/cursor.svg" width="40" alt="Cursor"><br>**Cursor**<br><sub>one-shot `mcp install`</sub> |
| <img src="./docs/assets/agents/gemini.svg" width="40" alt="Gemini CLI"><br>**Gemini CLI**<br><sub>one-shot `mcp install`</sub> | <img src="./docs/assets/agents/zcode.png" width="40" alt="ZCode"><br>**ZCode**<br><sub>stdio MCP</sub> | <img src="./docs/assets/agents/opencode.svg" width="40" alt="OpenCode"><br>**OpenCode**<br><sub>stdio MCP</sub> | <img src="./docs/assets/agents/mcp.svg" width="40" alt="Any MCP Client"><br>**Any MCP Client**<br><sub>stdio / HTTP MCP</sub> |

---

<a id="comparison"></a>
## Why xhsctl?

> Direct comparison against mainstream alternatives (full breakdown in [docs/comparison.md](docs/comparison.md)). Legend: ✅ native · ◐ partial · — not provided

| Capability | **xhsctl** | OpenCLI | xiaohongshu-mcp | Spider_XHS | xiaohongshu-cli |
|---|:---:|:---:|:---:|:---:|:---:|
| Pure Rust single binary (no Python / Node / Docker / browser) | ✅ | — | — | — | — |
| CLI + stdio MCP + Streamable HTTP MCP | ✅ | ◐ | ◐ | — | ◐ |
| Creator analytics (overview / per-note CTR / audience portrait) | ✅ (direct API) | ✅ (browser) | — | ◐ | ◐ |
| Local operations layer (SQLite tracking / calendar / benchmarks / audit) | ✅ | — | — | — | — |
| Cross-process rate limit / daily budget / 461 human gate / audit | ✅ | ◐ | — | — | ◐ |
| Creator image &amp; video publish (7-item check + `fileIds` retry) | ✅ | ✅ | ✅ | ✅ | ◐ |
| Auto-engagement writes (comment / follow / bulk DM) | — (compliance) | ✅ | ◐ | ✅ | ✅ |

**Choosing a tool:** multi-site browser automation → OpenCLI; protocol/signing study → Spider_XHS / xhshow; **single-binary Rust + browserless direct API + Creator analytics + CLI/MCP + local ops &amp; compliance guardrails** → **xhsctl**.

---

<a id="features"></a>
## Architecture &amp; Capabilities

```text
Research & Discovery   search / research / discover / benchmark / pgy / qf
         │
         ▼
Local SQLite Assets    topic calendar · benchmarks · media assets · time series · 4-state audit
         │
         ▼
Publish & Review       creator publish (7-check dry-run → --yes) → creator stats / note-detail → HTML/XLSX
```

| Area | Highlights |
|---|---|
| **Protocol &amp; Signing** | Three-tier MNS, `x-s` (webSsk x5/x6/x7), `x-s-common`, `b1`, `profileData`, `x-rap-param`, SSK handshake, Creator upload signatures &amp; `XYW_`; embedded QuickJS for `websectiga` / `_dsf`; **194 KAT vectors** + `b1` chain verified in CI |
| **Creator Analytics &amp; Publishing** | `creator profile / stats / notes --with-metrics / note-detail` via direct API; image &amp; video publish (MP4 parsing + OpenH264 cover extraction + 7-item checklist + `creator retry` reusing uploaded `fileIds`) |
| **Agent Context Controls** | 49 read-only MCP tools with fetch-time `limit` + `truncated` flag, dot-path `fields` projection, `summary=true` presets, and flat `rows` views to keep LLM token usage low |
| **Local Ops &amp; Exports** | `track` (single / `--file` / `--all --stale-hours`), `report` (velocity, inflection, period-over-period delta, HTML/XLSX), `overview --md`, `topic calendar`, `collect --no-detail --xlsx`, watermark-free `download` |
| **CLI Ergonomics** | `--format auto|json|table` (pipe-safe `BrokenPipe` handling), short indices (`note 1`), full share-text &amp; `xhslink.com` short-link parsing, `completions` for 5 shells |

<details>
<summary><b>Expand: full CLI command map &amp; exit codes</b></summary>

| Area | Commands |
|---|---|
| Auth / Health | `login` · `logout` · `status [--verify]` · `doctor` · `config show` · `completions` |
| Research / Collect | `search` · `note` · `comments` · `sub-comments` · `user` · `feed` · `research` · `discover` · `benchmark` · `collect` · `download` |
| Ops / Review | `track` · `report` · `export` · `overview` · `topic` · `db` · `audit` |
| Creator / Assets | `creator` (`login/status/me/profile/stats/note-detail/notes/topics/publish/history/retry`) · `asset` |
| Inbox / Market | `notify` · `im` · `live` · `pgy` · `qf` |
| Risk / Integrations | `risk` (`status/verify/clear`) · `mcp` · `skill` · `ask` · `ext` |

**Exit codes**: `0` ok · `1` error · `2` usage · `3` not logged in · `4` rate limited · `5` not found · `6` risk verification (human) · `7` protocol drift · `8` write blocked.

</details>

<details>
<summary><b>Expand: optional coexistence with OpenCLI (read-only bridge &amp; reverse adapter)</b></summary>

`xhsctl` composes with [OpenCLI](https://github.com/jackwener/OpenCLI) without ever making Node/Chrome a core dependency:

```bash
# Direction A: whitelisted read-only bridge from xhsctl to OpenCLI (writes refused)
xhsctl ext status
xhsctl ask "上海露营需要注意什么？" --timeout 90 --source-limit 10

# Direction B: register xhsctl as an OpenCLI site (7 browserless API commands)
ln -s "$(pwd)/integrations/opencli/xhsctl" ~/.opencli/clis/xhsctl
opencli adapter check xhsctl
opencli xhsctl creator-stats --period seven
```

See [integrations/opencli/README.md](integrations/opencli/README.md).

</details>

---

<a id="mcp"></a>
## MCP Server &amp; Modular Skills

- **49 read-only MCP tools**: writes (likes, comments, follows, DMs, publishing, invites) are **intentionally excluded** from MCP to prevent unintended agent side effects.
- **4 workflow prompts**: `xhs-research-brief` · `xhs-weekly-review` · `xhs-publish-check` · `xhs-account-audit`.
- **10 local resources**: `xhsctl://guide`, `operations`, `research`, `strategy`, `voice`, `visual`, `publishing`, `review`, `status`, `doctor`.
- **8 decoupled Agent Skills** (`xhsctl skill install`): separates tooling from research, strategy, voice, visual, publishing, and review; generates a local-only `$XHSCTL_HOME/operator-profile.template.md` so personal account data never enters git.

<details>
<summary><b>Expand: all 49 read-only MCP tools</b></summary>

- **Core**: `xhs_status` · `xhs_doctor` · `xhs_risk_status` · `xhs_get_me` · `xhs_download_note`
- **Search &amp; Discovery**: `xhs_search_notes` · `xhs_search_users` · `xhs_search_suggest` · `xhs_search_filter` · `xhs_get_trending` · `xhs_search_onebox` · `xhs_get_feed_channels` · `xhs_get_user_board`
- **Notes &amp; Users**: `xhs_get_note` · `xhs_get_note_comments` · `xhs_comment_analysis` · `xhs_get_user` · `xhs_get_user_notes` · `xhs_get_user_likes` · `xhs_get_user_collects` · `xhs_get_feed`
- **Research &amp; Ops**: `xhs_research` · `xhs_list_tracked` · `xhs_report` · `xhs_audit_list` · `xhs_list_topics` · `xhs_topic_calendar` · `xhs_list_benchmarks` · `xhs_list_assets` · `xhs_list_publish_history` · `xhs_analyze_user` · `xhs_publish_preview`
- **Notifications &amp; Creator**: `xhs_get_notifications` · `xhs_get_notifications_detail` · `xhs_get_inbox` · `xhs_get_creator_me` · `xhs_get_creator_profile` · `xhs_get_creator_stats` · `xhs_get_creator_note_detail` · `xhs_get_creator_notes_metrics` · `xhs_get_creator_notes` · `xhs_get_creator_topics`
- **Inbox &amp; Competitors**: `xhs_live_categories` · `xhs_live_room` · `xhs_im_chats` · `xhs_im_history` · `xhs_pgy_users` · `xhs_pgy_user_detail` · `xhs_qf_users`

</details>

---

<a id="safety"></a>
## Data, Security &amp; Compliance Boundaries

### 1. Local Storage (`~/.xhsctl/`, Unix `0700` dir · atomic `0600` files)

| File | Contents | Mode |
|---|---|---|
| `session.json` / `creator_session.json` | PC &amp; Creator session state | `0600` |
| `risk.json` / `budget.json` | 461/471 risk history &amp; cross-process daily budget | `0600` |
| `xhsctl.db` | Tracked notes, time series, topics, benchmarks, assets, publish history, audit log | `0600` |
| `index.json` / `search_sessions.json` | Short-index cache &amp; search session cache | `0600` |

> Designed for a **single account** (no account farms, proxy pools, or anti-linking; isolate workspaces manually via `XHSCTL_HOME`). HTTP MCP binds loopback by default, rejects non-loopback browser `Origin` headers (anti-CSRF/DNS-rebinding), caps request bodies at 1 MiB, and requires a ≥16-char constant-time verified `--token` off-loopback.

### 2. Handling 461 / 471 in Three Steps

1. Any 461/471 halts immediately with exit code **6** and writes `risk.json`; subsequent commands are blocked locally (no retries, no bypass).
2. Run `xhsctl risk verify --qr` (or `--qr-out verify.svg`) and confirm in the official Xiaohongshu app — automatically resumes at halved rate (`0.5 rps`).
3. If verified externally, run `xhsctl risk clear` and verify with a single `xhsctl me`.

### 3. Honest Limitations &amp; Engineering Quality

- Built on unofficial interfaces; protocol longevity is not guaranteed. `live listen`, `--sign-format xyw`, Pugongying/Qianfan reads, and Creator video publishing are mock-verified so far; all core read/analytics/image-publish paths are live-verified ([docs/live-test.md](docs/live-test.md)).
- `unsafe_code = "deny"` (zero unsafe), `clippy::pedantic -D warnings`, offline 194-vector KAT + `b1` chain in CI; see [docs/code-review.md](docs/code-review.md) and [docs/benchmark.md](docs/benchmark.md).

<details>
<summary><b>Expand: development &amp; verification commands</b></summary>

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked

# Offline byte-exact verification: 194 KAT vectors + b1 login chain
XHSCTL_KAT_VECTORS=$PWD/spikes/sign/vectors/core_vectors.json \
XHSCTL_KAT_KEYSTREAMS=$PWD/crates/xhsctl-core/src/sign/data \
XHSCTL_RAP_VECTORS=$PWD/spikes/sign/vectors/rap_vectors.json \
cargo test -p xhsctl-core --test kat -- --ignored

XHSCTL_B1_CHAIN_VECTORS=$PWD/spikes/sign/vectors/b1_chain.json \
cargo test -p xhsctl-core --lib pc_login_chain -- --ignored
```

</details>

---

<a id="optional-services"></a>
## Optional Third-Party Integrations

> Independent commercial services — not xhsctl dependencies and outside its non-commercial license. The author may earn referral commissions. xhsctl never calls them automatically or falls back to them on 461/471.

- **EveryInfra (Xiaohongshu Public-Data REST / MCP)** [![EveryInfra](https://img.shields.io/badge/EveryInfra-Optional%20API%20%C2%B7%20Affiliate-2ea44f?style=flat-square)](https://everyinfra.com/claim/xhsctl) — 23 read-only endpoints with independent API keys (no local cookies needed); optional entry [everyinfra.com/claim/xhsctl](https://everyinfra.com/claim/xhsctl) (+10% on first top-up, up to $10; never send local cookies to third parties).

---

<a id="community"></a>
## Community

**WeChat Group: `xhsctl · AI Agent 与小红书实战群`** — setup, MCP/Skill workflows, signing &amp; compliant analytics (no gray-market activity, engagement pods, proxy pools, captcha bypass, or spam).

<div align="center">
  <img src="./docs/assets/community-qr.png" width="260" alt="xhsctl community WeChat QR code">
  <p><sub>Valid until 2026-12-31; if expired, open an <a href="https://github.com/kabishou11/xhsctl/issues">Issue</a> to request a fresh QR code.</sub></p>
</div>

---

<a id="sponsor"></a>
## Sponsor

If `xhsctl` saves you time, a ⭐ **Star**, an **Issue / PR**, or a voluntary milk tea tip is always appreciated:

<div align="center">
  <img src="./docs/assets/donate-alipay.jpg" width="260" alt="Alipay tip QR code">
  &nbsp;&nbsp;&nbsp;
  <img src="./docs/assets/donate-wechat.jpg" width="260" alt="WeChat Pay tip QR code">
  <p><sub>Alipay &nbsp;·&nbsp; WeChat Pay (strictly voluntary; does not affect features or licensing)</sub></p>
</div>

---

<a id="star-history"></a>
## Star History

<a href="https://www.star-history.com/?type=date&repos=kabishou11%2Fxhsctl">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=kabishou11/xhsctl&type=date&theme=dark&legend=top-left" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=kabishou11/xhsctl&type=date&legend=top-left" />
    <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=kabishou11/xhsctl&type=date&legend=top-left" />
  </picture>
</a>

---

## License, Compliance &amp; Acknowledgments

- **License**: **Study, technical research, and personal non-commercial use only; commercial use is prohibited** (see [LICENSE](LICENSE)).
- **Compliance**: Unofficial tool unaffiliated with Xiaohongshu. Ships no unattended automation, simulated engagement, account farms, or captcha bypass; every write is single-shot, human-confirmed, and audited. Users are solely responsible for platform compliance.
- **Acknowledgments**: Built upon protocol behavior research and engineering inspiration from [cv-cat/Spider_XHS](https://github.com/cv-cat/Spider_XHS), [Cloxl/xhshow](https://github.com/cloxl/xhshow) (MIT), [jackwener/xiaohongshu-cli](https://github.com/jackwener/xiaohongshu-cli) (Apache-2.0), [jackwener/OpenCLI](https://github.com/jackwener/OpenCLI) (Apache-2.0), OpenH264 (BSD-2-Clause), and jpeg-encoder (MIT).
- **More docs**: [Architecture](docs/architecture.md) · [Comparison](docs/comparison.md) · [Compliance](docs/compliance.md) · [Parity](docs/parity.md) · [Live Tests](docs/live-test.md) · [Benchmarks](docs/benchmark.md) · [Code Review](docs/code-review.md) · [Agent Skills](skills/README.md)
