<div align="center">
  <img src="./docs/assets/banner.svg" alt="xhsctl banner" width="100%">

  # xhsctl

  **An AI-native control plane for Xiaohongshu operations**
  One Rust binary that is simultaneously a **CLI**, a **stdio MCP server**, and a **Streamable HTTP MCP server** — for humans and AI agents.

  [简体中文](README.md) · **English**

  [![CI](https://github.com/kabishou11/xhsctl/actions/workflows/ci.yml/badge.svg)](https://github.com/kabishou11/xhsctl/actions/workflows/ci.yml)
  ![Rust](https://img.shields.io/badge/Rust-stable-orange?logo=rust)
  ![MCP](https://img.shields.io/badge/MCP-stdio%20%2B%20HTTP-blue)
  ![Tools](https://img.shields.io/badge/MCP%20tools-49%20read--only-blueviolet)
  ![Prompts](https://img.shields.io/badge/MCP-4%20prompts%20%2B%2010%20resources-9cf)
  ![OpenCLI](https://img.shields.io/badge/OpenCLI-optional%20bridge%20%2B%20adapter-teal)
  ![Skills](https://img.shields.io/badge/Agent%20skills-2%20bundled-yellow)
  ![License](https://img.shields.io/badge/license-Non--Commercial-red)
  ![Version](https://img.shields.io/badge/version-0.1.0-blue)

  [About](#about) · [Features](#features) · [Comparison](#comparison) · [Quick start](#quickstart) · [MCP](#mcp) · [Data & Safety](#safety) · [Roadmap](#roadmap) · [Community](#community) · [Sponsor](#sponsor)
</div>

---

<a id="about"></a>
## About

Xiaohongshu (RedNote) offers no open API for content operations. Doing serious research, publishing, or performance reviews usually means juggling a browser, scattered scripts, spreadsheets, and several AI tools.

**xhsctl collapses that pipeline into a local-first Rust control plane:**

- **One binary, two entry points**: developers drive the CLI, AI agents connect via stdio / Streamable HTTP MCP; same capabilities, same local data.
- **A complete operations loop**: research → topics → assets → publish → track → report, with every step persisted in local SQLite and your working directory.
- **A safety envelope built in**: rate limiting, a daily request budget, field projection, 461/471 human verification, and write operations gated behind dry-run / `--yes` / a four-state audit log; conservative by default, traceable by design.

> **Positioning:** not a "mass-signup / auto-engagement marketing tool" — a local-first Xiaohongshu workbench for developers, operators, and AI agents.

### What problem does it solve?

| Common pain | xhsctl's answer |
|---|---|
| Signatures, cookies, and security contexts are hard to maintain | Pure-Rust reimplementation of the signing and session state machines; QuickJS embedded for JSVMP — no Python, no Node |
| Scripts, spreadsheets, and AI tools each live on an island | One binary provides CLI + MCP (49 read-only tools) over one shared local dataset |
| Research evaporates; reviews have no data | SQLite stores tracked notes, time series, topics, benchmarks, assets, and publish history; HTML/XLSX reports |
| Agents return walls of JSON and burn context | `limit` truncates at fetch time, `fields` projects dot-paths, `summary` picks a default field set |
| Fear of accidents and risk control | Default rate limit + daily budget; 461/471 halts immediately for human verification; writes are single-shot, `--yes`-confirmed, and audited |

```text
topics/research ──►  search / research / discover / benchmark  ──►  topic & benchmark stores
    │                                                                    │
    ▼                                                                    ▼
notes/users/comments ◄── note / comments / user / collect       publish packages / assets
    │                                                                    │
    ▼                                                                    ▼
local data layer  ──►  track / report / export / overview  ◄──  creator publish (dry-run → --yes → audit)
```

### Three typical users

- **Developers**: search, user/comment analysis, bulk collection, and Creator publishing from the terminal; pipe `--format json` into your own scripts.
- **AI agents**: 49 read-only MCP tools for research, competitor analysis, topics, and reviews; writes stay with the human at the CLI.
- **Operators**: `track` / `report` / `overview` for weekly and monthly reviews, `asset` + `creator publish` for media and publishing.

### Who it's for

| Good fit | Not a fit |
|---|---|
| Developers who want AI agents to do Xiaohongshu research/reviews | People who want auto-like, auto-comment, bulk DMs |
| Operators who need local data assets and periodic reports | People who want account farms, proxy pools, fingerprint rotation |
| Teams that need pure-local, pure-Rust, no Python/Node environments | Users expecting a "fully automated managed account" |

> This project builds on unofficial interfaces, for study and personal non-commercial use only; respect platform rules and use it at low frequency with human confirmation.

### 60-second demo

<img src="./docs/assets/demo.svg" alt="xhsctl terminal demo" width="100%">

**Status (2026-12-25)**: M0–M10 complete; verified on a real account — PC QR login, official redcaptcha QR risk-control recovery, `me` / `user me --notes` / `search`, Creator QR login with a single image-text publish, and Creator profile / stats / per-note metrics / note detail. See [docs/live-test.md](docs/live-test.md) (Chinese).

---

<a id="agents"></a>
## Works with your AI agent

`xhsctl` speaks both **stdio MCP** and **Streamable HTTP MCP**, so it drops straight into mainstream agent clients:

| Claude Code | Claude Desktop | OpenAI Codex | Cursor |
|:---:|:---:|:---:|:---:|
| <img src="./docs/assets/agents/claude.svg" width="44" alt="Claude Code"><br>**Claude Code**<br><sub>one-shot `mcp install`</sub> | <img src="./docs/assets/agents/claude.svg" width="44" alt="Claude Desktop"><br>**Claude Desktop**<br><sub>one-shot `mcp install`</sub> | <img src="./docs/assets/agents/openai.svg" width="44" alt="OpenAI Codex"><br>**OpenAI Codex**<br><sub>one-shot `mcp install`</sub> | <img src="./docs/assets/agents/cursor.svg" width="44" alt="Cursor"><br>**Cursor**<br><sub>one-shot `mcp install`</sub> |
| <img src="./docs/assets/agents/zcode.png" width="44" alt="ZCode"><br>**ZCode**<br><sub>stdio MCP</sub> | <img src="./docs/assets/agents/opencode.svg" width="44" alt="OpenCode"><br>**OpenCode**<br><sub>stdio MCP</sub> | <img src="./docs/assets/agents/gemini.svg" width="44" alt="Gemini CLI"><br>**Gemini CLI**<br><sub>one-shot `mcp install`</sub> | <img src="./docs/assets/agents/mcp.svg" width="44" alt="MCP"><br>**Any MCP client**<br><sub>stdio / HTTP MCP</sub> |

> One-shot config writers are built in for `claude-code` / `claude-desktop` / `codex` / `cursor` / `gemini`; `xhsctl mcp install --client auto` detects installed clients. ZCode, OpenCode, OpenClaw, and any other MCP-capable client can connect to `xhsctl mcp` (stdio) or `xhsctl mcp --http ...` (Streamable HTTP) directly.

---

<a id="features"></a>
## Features

| Module | Capabilities |
|---|---|
| **Protocol & signing** | Three-tier MNS, `x-s` envelope (webSsk x5/x6/x7), `x-s-common`, `b1`, `profileData`, `x-rap-param`, SSK handshake, Creator upload signatures and `XYW_`; pure Rust with embedded QuickJS running `websectiga` / Creator `_dsf`; 194 KAT vectors byte-identical to reference implementations |
| **Two interfaces** | One binary: CLI (`xhsctl`) + stdio MCP (`xhsctl mcp`) + Streamable HTTP MCP (`--http`, `--token` mandatory off-loopback) |
| **Agent context control** | 49 read-only MCP tools; list/query tools support `limit` (applied at fetch time, `truncated` when capped), `fields` (dot-path projection, e.g. `note_card.display_title`), `summary=true` default field sets; `search` / `feed` / `user` / `comments` also expose flat `rows` (rank/title/author/likes/collects/comments/url…), `note` adds a `summary` object |
| **Operations data layer** | SQLite-backed tracked notes, engagement time series, audit log, topic bank, benchmark accounts, asset library, publish history; `track`, `report` (HTML/XLSX), `export`, `overview`, `research`, `topic`, `benchmark`, `collect` |
| **Creator analytics** | Account profile (followers/following/likes/growth level), 7/30-day overviews (views/impressions/cover CTR/completion/interactions/follower gains + daily trends), per-note metrics (views/likes/collects/comments/shares/impressions/followers/completion), single-note detail (base/interactions/traffic sources/audience profile/trends); `creator profile / stats / note-detail / notes --with-metrics` plus 4 read-only MCP tools — direct signed API, no browser |
| **Creator publishing** | 12-step security bootstrap, image-text and video publishing (MP4 parsing + OpenH264 cover extraction + transcode polling), topics/locations, asset reuse, a 7-item pre-publish checklist, `creator retry` reusing uploaded fileIds |
| **Risk & compliance** | Default 1 rps / burst 3 / daily budget 800 (cross-process `budget.json`); 461/471 auto-halt writing `risk.json`; `risk verify --qr` drives the official redcaptcha human QR flow; writes limited to `creator publish` / `im send` — single-shot + `--yes` + four-state audit |

### Project layout

```text
crates/
├── xhsctl-core/   # signing/session/HTTP transport/API clients/SQLite/analytics/publish checks/XLSX/video
└── xhsctl/        # CLI orchestration + MCP service (49 read-only tools)
docs/              # architecture, behavior specs, upstream parity, comparison, live tests, compliance
skills/            # Modular Agent Skills (tooling, research, strategy, voice, visual, publishing, review)
packaging/         # Dockerfile
scripts/           # install script
spikes/            # signing vectors and benchmarks
```

---

<a id="comparison"></a>
## Why xhsctl (comparison)

> Snapshot: 2026-12-24 (public GitHub data and project READMEs; star counts approximate). Full analysis in [docs/comparison.md](docs/comparison.md) (Chinese).

| Project | Language / form | Stars | Core capability | Positioning & limits |
|---|---|---|---|---|
| **xhsctl (this project)** | **Rust single binary** | new | **CLI + stdio/HTTP MCP + local operations data layer + compliance guardrails** | Study/non-commercial license only; by design: no PC write endpoints, no auto-engagement, no captcha bypass |
| [jackwener/OpenCLI](https://github.com/jackwener/OpenCLI) | Node + Chrome extension (browser bridge) | 33.8k | Generic browser automation adapters for 170+ sites (incl. Xiaohongshu search/notes/comments/user/Creator analytics/publishing/comments) | Needs Node 20 + a logged-in Chrome + extension; Xiaohongshu via page scraping / in-page store (fragile to redesigns); no local ops data layer or cross-process rate limiting/audit; writes outside this project's compliance envelope |
| [cv-cat/Spider_XHS](https://github.com/cv-cat/Spider_XHS) | Python + Node | 8.9k | Protocol reverse-engineering & API library: PC/Creator/Pugongying/Qianfan/live IM/download | Spawns Node processes per request; no rate limiting, CLI, MCP, or audit; no license text |
| [xpzouying/xiaohongshu-mcp](https://github.com/xpzouying/xiaohongshu-mcp) | Go (Docker / browser plugin) | 17.9k | MCP: search, post detail/comments, image & video publishing, comments | MCP/browser oriented; no CLI or local ops layer; deployment needs Docker/browser |
| [jackwener/xiaohongshu-cli](https://github.com/jackwener/xiaohongshu-cli) | Python | 2.8k | CLI: search/read/comments/user/feed/trending/engagement/Creator publish/notifications | Needs Python/uv; no MCP; no local ops data layer |
| [Cloxl/xhshow](https://github.com/Cloxl/xhshow) | Python | 1.1k | Signing library: `x-s` / `x-s-common` / `a1` / `b1` / `x-rap-param` / XYW | Library only, not a product (MIT) |
| [aki66938/XHS_RS_TOOLS](https://github.com/aki66938/XHS_RS_TOOLS) | Rust + Python + Docker | 148 | Rust API service + Python signing agent + browser visitor state | Still depends on Python, Docker, undetected-chromedriver; no CLI/MCP |
| [Panniantong/Agent-Reach](https://github.com/Panniantong/Agent-Reach) | Python | 123k | Multi-platform read-only CLI/MCP (Twitter/Reddit/YouTube/GitHub/Bilibili/Xiaohongshu…) | Breadth-first multi-platform tool; Xiaohongshu is just one channel; no XHS operations or publishing (MIT) |
| [NanmiCoder/MediaCrawler](https://github.com/NanmiCoder/MediaCrawler) | Python | 71.8k (historic) | Multi-platform crawler | Archived and source removed 2026-12-08; unmaintained |
| Qiangua, Xinhong, Huitun, Chanxiaohong | Commercial SaaS | — | Analytics dashboards | No automation; pricing from ¥168 to ¥1,599+/month (third-hand, unverified) |

### Capability matrix (direct competitors / main references)

Legend: ✅ native; ◐ partial; — not offered or out of scope.

| Capability | xhsctl | OpenCLI | Spider_XHS | xiaohongshu-mcp | xiaohongshu-cli |
|---|---|---|---|---|---|
| Pure Rust; no Python/Node/Docker/browser | ✅ (QuickJS embedded) | — (Node + Chrome extension) | — | — | — |
| CLI | ✅ | ✅ (170+ site adapters) | scripts | — | ✅ |
| stdio MCP | ✅ | ◐ (agent skills + browser bridge) | — | — (HTTP MCP) | — |
| Streamable HTTP MCP | ✅ (`--token` required off-loopback) | — | — | ✅ | — |
| PC read endpoints (search/notes/comments/user/discover/notifications) | ✅ | ✅ (browser DOM/captured API) | ✅ | ◐ | ✅ |
| Creator analytics (profile/overview/per-note/detail) | ✅ (direct API, CLI + MCP) | ✅ (browser capture + DOM) | ◐ | — | ◐ |
| Flat info rows (rank/title/author/likes/collects/comments/url) | ✅ (`rows`, raw `items` kept) | ✅ | — | — | ◐ |
| Local operations data layer (tracking/topics/benchmarks/assets/history/audit) | ✅ | — | — | — | — |
| Rate limiting / daily budget / risk pause / audit | ✅ | ◐ | — | — | ◐ |
| Browser automation / arbitrary sites | — | ✅ | — | — | — |
| Engagement/actuation writes (comment/follow/delete/drafts) | — (compliance boundary) | ✅ | ✅ | ◐ | ✅ |
| Creator image-text publishing | ✅ (single-shot + `--yes` + audit) | ✅ | ✅ | ✅ | ✅ |
| Creator video publishing | ✅ (MP4 parsing + OpenH264 cover + transcode polling) | ✅ | ✅ | ✅ | — |
| Pugongying / Qianfan read-only | ✅ | — | ✅ | — | — |
| Local pre-publish check & preview | ✅ (7-item checklist blocks on failure) | — | — | — | — |

**Five things we believe:**

1. **One binary, zero external runtimes**: no Python / Node / Docker / browser; `websectiga` and Creator `_dsf` run on embedded QuickJS, with 194 KAT vectors matching reference implementations.
2. **CLI and MCP share one capability set**: humans use the terminal, agents use MCP, and data lands in the same local workspace.
3. **Efficiency comes from context control, not unbounded scraping**: `limit` / `fields` / `summary` spend tokens on signal.
4. **A local-first operations loop**: topics, benchmarks, assets, publishing, tracking, and reviews accumulate as reusable assets in local SQLite.
5. **Compliance is part of the product**: conservative rate limits, budgets, risk pauses, human-confirmed writes with audit trails; no auto-engagement, no account farms.

**Picking a tool:** protocol/signing research → Spider_XHS + xhshow; agent MCP only → xiaohongshu-mcp; Python CLI habit → xiaohongshu-cli; generic web/browser automation → OpenCLI; multi-platform read-only → Agent-Reach; pure Rust single binary + browserless direct API + Creator analytics + CLI/MCP + local operations and compliance guardrails → **xhsctl**.

<a id="opencli-bridge"></a>
## Coexisting with OpenCLI (optional browser bridge)

[OpenCLI](https://github.com/jackwener/OpenCLI) (Node + Chrome extension, 170+ sites) and xhsctl are not substitutes — they compose as a "dual engine":

- **xhsctl native (default, pure Rust / browserless)**: direct signed API, 49 read-only MCP tools, Creator analytics, local ops data layer, rate limiting/budget/risk/audit.
- **OpenCLI (optional, only when you need a browser)**: ask-with-sources `ask`, page-level `suggest` / `live-comments` / drafts, and other non-Xiaohongshu sites.

xhsctl ships a **read-only bridge** that never makes Node/Chrome a hard dependency:

```bash
npm install -g @jackwener/opencli   # optional; also install the OpenCLI Browser Bridge extension
xhsctl ext status                   # detect opencli and list whitelisted commands
xhsctl ask "上海露营需要注意什么？" --timeout 90 --source-limit 10
xhsctl ext opencli xiaohongshu suggest "露营"
xhsctl ext opencli xiaohongshu live-comments <room-url>
```

Boundaries:

- Only whitelisted Xiaohongshu read/ask commands are bridged; comment, follow, publish, delete and other write/interaction commands are **refused**.
- While locally paused on 461/471, external Xiaohongshu bridging is refused; OpenCLI requests do not count against xhsctl's `budget.json` and produce no xhsctl audit entries.
- Not installing OpenCLI does not affect any core xhsctl feature; OpenCLI uses your own Chrome login state — privacy and compliance are your call.
- Agent-side, you can enable **xhsctl MCP** and the **OpenCLI browser skill** in the same client: deterministic queries and analytics via xhsctl, browser-only capabilities via OpenCLI.

### The reverse direction: register xhsctl as an OpenCLI site

The repo ships a reverse adapter ([integrations/opencli/](integrations/opencli/README.md)) so agents already living in OpenCLI workflows can call xhsctl's browserless API capabilities (still subject to xhsctl's own rate limiting and risk guard):

```bash
ln -s "$(pwd)/integrations/opencli/xhsctl" ~/.opencli/clis/xhsctl
opencli adapter check xhsctl          # 7 commands, 0 errors
opencli xhsctl search "咖啡" --limit 5
opencli xhsctl creator-stats --period seven
```

Seven read-only commands: `search / note / comments / profile / creator-stats / creator-notes / creator-note-detail`; xhsctl errors map onto OpenCLI error codes and sysexits exit codes. Verified end-to-end on opencli 2.2.0 with a real account.

### Bundled agent skills

The `skills/` directory contains eight decoupled skills: [`xhsctl`](skills/xhsctl/SKILL.md) for tool usage, [`xhs-operations`](skills/xhs-operations/SKILL.md) as a thin workflow router, and six independent research/strategy/voice/visual/publishing/review modules. Run `xhsctl skill install` to install all modules. MCP also exposes separate resources (`xhsctl://research`, `strategy`, `voice`, `visual`, `publishing`, `review`).

**Human voice and privacy:** writing guidance requires first-hand source material and the creator's own writing samples; with no source material, the agent asks questions or returns an outline instead of inventing first-person experiences. A blank operator-profile template is created locally under `$XHSCTL_HOME`; filled profiles, writing samples, account metrics, note links, and drafts must never be committed to GitHub. `.gitignore` protects common local paths; run `scripts/check-public-data.sh` before publishing changes, then manually review the diff.

---

<a id="upstream"></a>
## Upstream absorption audit (as of 2026-12-24)

| Reference repo (HEAD) | Absorbed | Landed & verified |
|---|---|---|
| [cv-cat/Spider_XHS](https://github.com/cv-cat/Spider_XHS) `7b5a8f3` | Protocol specs (28 header-order tables, 9-step PC login, 12-step Creator login), PC read endpoints, Creator publishing chain, Pugongying/Qianfan, live/IM, download | Pure-Rust rewrite; mock contracts + KAT + real-account logs in [docs/live-test.md](docs/live-test.md) |
| [Cloxl/xhshow](https://github.com/Cloxl/xhshow) `b242a84` | `a1`/`webId`, three-tier MNS, `x-s`, `x-s-common`, `b1`, `x-rap-param`, `XYW_` | `crates/xhsctl-core/src/sign/`; 194 KAT vectors + b1 chain comparison |
| [jackwener/xiaohongshu-cli](https://github.com/jackwener/xiaohongshu-cli) `ff27766` | CLI shape (short indices, output envelope, rate limiting/backoff, SKILL), new online protocol (search v1 edith + session cache/preheat, `user_posted` `image_scenes`, `web_session_sec`, dropped legacy RAP/xy), official redcaptcha QR risk recovery | Aligned and extended; see `docs/parity.md`, `docs/live-test.md`, commit `33d1d01` |
| [jackwener/OpenCLI](https://github.com/jackwener/OpenCLI) (observed 2026-12-25, Apache-2.0) | Creator Center endpoint family (`account/base`, `note/analyze/list`, `note/base`, `audience/source*`, `personal_info`) and field/paging semantics | Pure-Rust direct signing (no browser/Node): `creator profile/stats/note-detail/notes --with-metrics` + 4 MCP tools; mock + real-account verified |

**Boundaries & gaps (honest notes):**

- Core protocol, PC/Creator read endpoints, Creator login & publishing chain, Pugongying/Qianfan, live/IM, and download are all implemented in `xhsctl-core` with mock/KAT/real-account records (per-item in [docs/parity.md](docs/parity.md), Chinese).
- Verified on a real account: PC QR login, official redcaptcha recovery, `me` / `user me --notes` / `search`, Creator QR login and a single `--privacy 1` image-text publish, Creator profile/stats/per-note metrics/note detail; not yet verified live: `live listen`, PC `--sign-format xyw`, Pugongying/Qianfan reads, Creator video publishing.
- Deliberately not built, per the compliance boundary: PC write endpoints, Pugongying `send_invite`, live-danmaku sending, bulk DMs/read-marking, unattended loops, proxy pools, fingerprint rotation, automatic captcha bypass, account farms.
- A few low-frequency helper endpoints (`share_code`, `get_widgets`, `worldcup_*`, `*_config`, `celestial_lt`) remain implemented/tested in core but are not surfaced as daily CLI/MCP entries; login supports official QR, phone number, and cookie import — no automatic browser cookie extraction.

---

<a id="quickstart"></a>
## Quick start

### 1. Install

```bash
# Option A: prebuilt GitHub Releases package (XHSCTL_DOWNLOAD_BASE can point to a mirror)
curl -fsSL https://raw.githubusercontent.com/kabishou11/xhsctl/main/scripts/install.sh | bash

# Option B: build from source (BoringSSL needs cmake)
cargo build --release -p xhsctl
./target/release/xhsctl --version

# Option C: Docker (data volume mounted at /data)
docker build -f packaging/Dockerfile -t xhsctl .
docker run --rm -it -v xhsctl-data:/data xhsctl --help
```

### 2. Three minutes in

```bash
# 1) Log in (QR / phone / cookie import) and self-check
xhsctl login
xhsctl doctor

# 2) Read-only research: search + engagement distribution + title word frequency + topic capture
xhsctl research "AI 工具" --limit 20 --sort 2 --note-time 2 --save --md brief.md

# 3) Track and review
xhsctl track "<share link / share text / xhslink short link>"
xhsctl report --days 7 --html report.html
xhsctl overview --days 7 --offline --md overview.md

# 4) Pre-publish check (dry-run by default), then a single confirmed publish with audit
xhsctl creator login
xhsctl creator publish --title "Title" --desc "Body" --topics "topic" --images cover.png --dry-run
xhsctl creator publish --title "Title" --desc "Body" --topics "topic" --images cover.png --yes

# 5) Wire up your AI agent
xhsctl mcp install --client auto
```

<details>
<summary><b>Full command examples (research / review / publish / engagement / risk / MCP)</b></summary>

```bash
# ── Research, search & collection ──────────────────────────────
xhsctl discover trending                       # trending queries; also channels/onebox/filter/board/dqa/suggest
xhsctl search "露营装备" --sort 2 --note-time 2 --limit 40   # 6-dimension filters
xhsctl note 1                                  # short index: item #1 of the last listing
xhsctl note "<full share text / xhslink.com short link>"  # extract URL, follow 302, parse xsec_token
xhsctl note <note_id> --xsec-token <token> --xsec-source pc_search
xhsctl comments 1                              # comment aggregation (short index / note_id / link)
xhsctl sub-comments 1 <comment_id>             # nested replies
xhsctl user "<user_url>" --likes --limit 50    # also --notes / --collects
xhsctl user me --notes --limit 20              # your own profile
xhsctl feed --category food --limit 20         # channel aliases: food/fashion/gaming …
xhsctl benchmark add <user_url> --name "bench-A" --tags outdoor
xhsctl benchmark analyze <user_url|user_id> --limit 30 --md bench.md
xhsctl collect search "露营装备" --limit 10 --out ./collect   # try --xlsx for Excel
xhsctl collect search "露营装备" --no-detail --sort 2 --out ./fast
xhsctl collect note 1 --out ./archive --with-media
xhsctl download "<note_url>" --out ./media     # watermark-free image/video download

# ── Tracking & review ───────────────────────────────────────────
xhsctl track "<share link / share text / xhslink short link>"
xhsctl track --all                             # bulk refresh using cached xsec_tokens
xhsctl track --all --stale-hours 24            # only notes unsampled for >24h
xhsctl track --file notes.txt                  # one reference per line; # comments
xhsctl report --days 7                         # velocity / daily buckets / inflection / ranking
xhsctl report --days 7 --html report.html
xhsctl report --days 7 --xlsx report.xlsx
xhsctl overview --days 7 --offline --md overview.md
xhsctl export --out notes.csv                  # snapshot; --series time series; --json; --xlsx
xhsctl topic add "露营装备" --conclusion "median 300 likes" --plan-date 2026-12-31
xhsctl topic calendar --days 30 --md calendar.md
xhsctl pgy users --limit 20                    # Pugongying read-only
xhsctl qf users --choice -1 --limit 20         # Qianfan read-only
xhsctl audit list --limit 20                   # local write audit
xhsctl db backup --out backup.db               # db restore backup.db --yes

# ── Creator publishing & assets ────────────────────────────────
xhsctl creator login                           # QR; or creator login --phone ...
xhsctl creator status && xhsctl creator notes --limit 20
xhsctl creator topics "露营"                   # topic search
xhsctl asset add a.png --tags cover            # asset library (auto cover from video)
xhsctl asset scan ./assets --recursive --tags cover
xhsctl creator publish --from-topic 1 --images a.png          # pull from topic and link it
xhsctl creator publish --title "Video" --desc "Body" --video demo.mp4
xhsctl creator history --limit 20
xhsctl creator retry <history_id> --yes        # retry reusing uploaded fileIds

# ── Engagement, DMs & live (read-only) ─────────────────────────
xhsctl notify mentions --limit 20              # mentions/likes/connections/unread/inbox
xhsctl comments "<share link/short index>" --md comments.md
xhsctl im chats --limit 50                     # chats/history/unread/following/inbox
xhsctl live categories && xhsctl live room <room_id>
xhsctl live listen <room_id> --seconds 30      # bounded read-only event stats (no messages sent)
xhsctl im send <user_id> --content "hello" --yes  # write: single-shot + human confirmation

# ── MCP ────────────────────────────────────────────────────────
xhsctl mcp                                     # stdio
xhsctl mcp --http 127.0.0.1:8765               # Streamable HTTP (--token optional on loopback only)
xhsctl mcp --http 0.0.0.0:8765 --token "$(openssl rand -hex 24)"
xhsctl skill install                           # install all 8 modules + local blank profile template
```

</details>

> Publishing defaults to a dry-run preview; `--privacy` defaults to `0` (public; `1` means self-only and emits a `privacy_warning` that it will get no distribution). A failed 7-item checklist blocks `--yes`.

---

<a id="commands"></a>
## Command map

| Scenario | Commands |
|---|---|
| Login/status | `login` · `logout` · `status` · `doctor` · `config show` · `completions` |
| Research | `search` · `note` · `comments` · `sub-comments` · `user` · `feed` · `research` · `discover` · `benchmark` · `collect` · `download` |
| Operations/review | `track` · `report` · `export` · `overview` · `topic` · `db` · `audit` |
| Publish/assets | `creator` (login/status/me/profile/stats/note-detail/notes --with-metrics/topics/publish/history/retry) · `asset` |
| Engagement/competitors | `notify` · `im` · `live` · `pgy` · `qf` |
| Risk/integrations | `risk` (status/verify/clear) · `mcp` · `skill` · `ask` (optional OpenCLI browser bridge) · `ext` |

Every command supports `--format auto|json|table`: readable tables in a terminal, and a JSON envelope `{ok, schema_version, data, error, meta}` when piped.

| Exit code | Meaning | Exit code | Meaning |
|---|---|---|---|
| 0 | success | 5 | not found |
| 1 | generic error | 6 | risk verification (human) |
| 2 | usage error | 7 | protocol drift |
| 3 | not logged in | 8 | write blocked |
| 4 | rate limited | | |

---

<a id="mcp"></a>
## MCP tools (49, read-only)

Six groups: status/self-check, search & discovery, notes & users, research & operations, notifications & creator, engagement & competitors. List/query tools support `limit` / `fields` / `summary` as needed; write operations (likes, comments, follows, DMs, publish submission, Pugongying invites) are **deliberately not exposed over MCP**.

Beyond tools, the server also offers **4 workflow prompts** and **10 local resources** (for clients with prompts/resources support):

- **Prompts**: `xhs-research-brief` (keyword research brief), `xhs-weekly-review` (N-day data review), `xhs-publish-check` (pre-publish checklist), `xhs-account-audit` (account audit) — one-click expandable workflow templates (Chinese).
- **Resources**: `xhsctl://guide`, `xhsctl://operations`, `xhsctl://research`, `xhsctl://strategy`, `xhsctl://voice`, `xhsctl://visual`, `xhsctl://publishing`, `xhsctl://review`, `xhsctl://status`, and `xhsctl://doctor`. Operational modules are independently readable to keep task context focused.

<details>
<summary><b>All 49 read-only tools</b></summary>

- Basics: `xhs_status` · `xhs_doctor` · `xhs_risk_status` · `xhs_get_me` · `xhs_download_note`
- Search & discovery: `xhs_search_notes` · `xhs_search_users` · `xhs_search_suggest` · `xhs_search_filter` · `xhs_get_trending` · `xhs_search_onebox` · `xhs_get_feed_channels` · `xhs_get_user_board`
- Notes & users: `xhs_get_note` · `xhs_get_note_comments` · `xhs_comment_analysis` · `xhs_get_user` · `xhs_get_user_notes` · `xhs_get_user_likes` · `xhs_get_user_collects` · `xhs_get_feed`
- Research & operations: `xhs_research` · `xhs_list_tracked` · `xhs_report` · `xhs_audit_list` · `xhs_list_topics` · `xhs_topic_calendar` · `xhs_list_benchmarks` · `xhs_list_assets` · `xhs_list_publish_history` · `xhs_analyze_user` · `xhs_publish_preview`
- Notifications & creator: `xhs_get_notifications` · `xhs_get_notifications_detail` · `xhs_get_inbox` · `xhs_get_creator_me` · `xhs_get_creator_profile` · `xhs_get_creator_stats` · `xhs_get_creator_note_detail` · `xhs_get_creator_notes_metrics` · `xhs_get_creator_notes` · `xhs_get_creator_topics`
- Engagement & competitors: `xhs_live_categories` · `xhs_live_room` · `xhs_im_chats` · `xhs_im_history` · `xhs_pgy_users` · `xhs_pgy_user_detail` · `xhs_qf_users`

</details>

---

<a id="optional-services"></a>
## Optional third-party services

> These are independent commercial services — not xhsctl dependencies and outside its non-commercial license. The author may earn a commission from referral links. xhsctl never calls them automatically and never falls back to them on 461/471. Evaluate data handling and platform compliance yourself.

### EveryInfra (Xiaohongshu public-data REST / MCP)

[![EveryInfra API (optional · affiliate)](https://img.shields.io/badge/EveryInfra-Optional%20API%20%C2%B7%20Affiliate-2ea44f?style=flat-square)](https://everyinfra.com/claim/xhsctl)

- Structured JSON for Xiaohongshu public pages (23 read-only endpoints; core capability from ~$5.56 per 1k calls; video transcripts, Pugongying content square priced differently; failed synchronous calls are not billed — see official terms).
- Uses its own API key and prepaid balance; no local Xiaohongshu cookies required. MCP endpoint `https://api.everyinfra.com/mcp/all`, REST entry `POST https://api.everyinfra.com/api/v1/social`.
- Optional entry: [everyinfra.com/claim/xhsctl](https://everyinfra.com/claim/xhsctl) (first top-up +10%, up to $10; the author may earn a commission).
- Reminder: never send API keys, local cookies, or sensitive queries to third parties; verify their data sourcing and platform compliance yourself.

---

<a id="safety"></a>
## Data & account safety

### On-disk locations (`~/.xhsctl/`, override with `XHSCTL_HOME`)

| File | Contents | Mode |
|---|---|---|
| `session.json` | PC session (cookies / localStorage / dsl / user_id) | 0600 |
| `creator_session.json` | Creator session (incl. dsl / ds_program) | 0600 |
| `risk.json` | risk pause/recovery state (461/471) | 0600 |
| `budget.json` | requests used today (cross-process budget) | 0600 |
| `xhsctl.db` | tracked notes, engagement time series, audit, topics, benchmarks, assets, publish history | 0600 |
| `index.json` | last listing index (`note 1` / `comments 1` / `sub-comments 1 <cid>`) | 0600 |
| `covers/` | asset-library video cover cache (JPEG) | — |

### Multiple accounts / workspace isolation (manual)

`xhsctl` is designed for **one account**: no account farms, auto-switching, proxy pools, fingerprint rotation, or automated engagement. If you personally need local data for multiple accounts (study/research), isolate them with `XHSCTL_HOME` (session, risk, budget, database, index, and publish history never mix):

```bash
XHSCTL_HOME=~/.xhsctl-new xhsctl login
XHSCTL_HOME=~/.xhsctl-new xhsctl status
XHSCTL_HOME=~/.xhsctl-new xhsctl creator login
```

- One account per workspace; never copy account A's cookies into account B.
- Multiple accounts on one device/IP can still be linked by the platform; xhsctl does **no anti-linking** and promises nothing about "absolute account safety".
- Safe habits: official app QR confirmation; single account at low frequency; no bulk follow/like/comment/DM; no duplicate reposting.

### 461/471 in three steps

1. The command exits with code **6**, writing `~/.xhsctl/risk.json` (with `verifyuuid` / `verifytype`); subsequent commands are blocked locally — no retries, no bypass.
2. Run `xhsctl risk verify --qr` to render the official redcaptcha QR code, scan it with the official app and confirm on your phone (automatically lifts the pause and halves the rate limit on success).
3. If needed, `xhsctl risk clear` to reset manually; then a single low-frequency `xhsctl me` to confirm recovery before resuming read-only work.

> `note` / `comments` / `sub-comments` / `track` / `download` / `collect note` and the MCP note tools accept share links, full share text, `xhslink.com` short links, and explicit `--xsec-token` / `--xsec-source`; short-link requests count against the rate limit and daily budget and honor the risk guard.

---

<a id="roadmap"></a>
## Status & roadmap

**Done (2026-12-24)**

- M0–M10: signing/session/protocol, PC reads, Creator login and image/video publishing, IM/live, Pugongying/Qianfan reads, 49 read-only MCP tools, operations data layer, rate limiting/budget/audit/risk guardrails.
- Real-account verification: PC QR login, official redcaptcha QR recovery, `me` / `user notes` / `search`, Creator QR login and single image-text publish.

**Next**

- Safe browser-cookie import and workspace session TTL hints;
- safe refresh of expired `xsec_token` (461/471 still halts);
- raw comment export (CSV/XLSX);
- aligning 6-dimension filters and channel aliases across `research` / `collect search` / MCP;
- more real-account verification: `live listen`, `--sign-format xyw`, Pugongying/Qianfan reads, Creator video publishing.

---

## Known limitations

- Built on unofficial reverse-engineered interfaces; no promise the protocol stays valid. You may hit 461/471 verification or account risk — respect platform rules, go slow.
- Real-account coverage is in [docs/live-test.md](docs/live-test.md); unverified capabilities rest on mock tests, and the docs invent no data.
- The 194 KAT vectors depend on external vector files (`spikes/sign/vectors/`) and are `#[ignore]`d by default; CI runs `cargo fmt` / `clippy` / `cargo test --workspace`.
- Single-account tool; no account farms; no automatic browser cookie extraction (use `login --cookie` to import).
- `~/.xhsctl/` sessions, `risk.json`, and `xhsctl.db` contain sensitive data (0600) — never commit or share them.

---

## Development

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked

# 194 KAT byte-exact signatures + b1 chain comparison (keystreams ship in-repo in sign/data — fully offline; CI runs these too)
XHSCTL_KAT_VECTORS=$PWD/spikes/sign/vectors/core_vectors.json \
XHSCTL_KAT_KEYSTREAMS=$PWD/crates/xhsctl-core/src/sign/data \
XHSCTL_RAP_VECTORS=$PWD/spikes/sign/vectors/rap_vectors.json \
cargo test -p xhsctl-core --test kat -- --ignored

XHSCTL_B1_CHAIN_VECTORS=$PWD/spikes/sign/vectors/b1_chain.json \
cargo test -p xhsctl-core --lib pc_login_chain -- --ignored
```

- Tests: unit / integration / CLI / MCP mock end-to-end / KAT / b1 chain comparison (the last two run in CI).
- Dependencies: wreq, rmcp, rquickjs, rusqlite, openh264, jpeg-encoder, qrcode, clap_complete, toml_edit, and more.

---

<a id="community"></a>
## Community

**WeChat group: `xhsctl · AI Agent 与小红书实战群`**

Topics: xhsctl install/usage/MCP wiring/protocol & signing questions, AI agents and open-source tooling, compliant Xiaohongshu operations and data reviews.
Not welcome: gray-market activity, engagement pods, proxy pools/captcha bypass, spam ads, off-site funneling.

**How to join:** scan the group QR code below; or start with [Issues](https://github.com/kabishou11/xhsctl/issues).

<div align="center">
  <img src="./docs/assets/community-qr.png" width="280" alt="xhsctl community WeChat QR code">
  <p><sub>The group QR code is valid until 2026-12-31; if expired, please open an <a href="https://github.com/kabishou11/xhsctl/issues">Issue</a> to nudge the author for a new one.</sub></p>
</div>

---

<a id="sponsor"></a>
## Sponsor

If xhsctl helps you, a ⭐ **Star / Watch**, an **Issue / PR**, or a small tip for the author's next milk tea are all appreciated (entirely optional):

<div align="center">
  <img src="./docs/assets/donate-alipay.jpg" width="300" alt="Alipay tip QR code">
  &nbsp;&nbsp;&nbsp;
  <img src="./docs/assets/donate-wechat.jpg" width="300" alt="WeChat Pay tip QR code">
  <p><sub>Alipay &nbsp;·&nbsp; WeChat Pay</sub></p>
</div>

> Tips are voluntary only; sponsorship never changes features or licensing. This project is non-commercial study-ware — no paid services, no revenue promises.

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

## License

**This project is for study, technical research, and personal non-commercial use only; commercial use is prohibited** (same stance as upstream cv-cat/Spider_XHS). Full terms in [LICENSE](LICENSE).

## Compliance statement

- This is an unofficial tool with no affiliation with Xiaohongshu.
- Read and follow Xiaohongshu's user agreement and community guidelines before use. Xiaohongshu explicitly prohibits publishing content via technical means, simulating human interaction in comments and DMs, and having AI operate accounts.
- Therefore xhsctl ships no unattended automation: every write is a single, human-confirmed, audited action.
- 461/471 risk verification only pauses for a human; it is never bypassed.
- Any account restriction or ban resulting from use of this project is the user's responsibility.
