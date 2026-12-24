# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).


Entries tagged **-fork.N** describe the `qutto1/claude-code-history-viewer` fork and are
listed first. Every entry without a `-fork` suffix is upstream
`jhlee0409/claude-code-history-viewer` and is left exactly as upstream wrote it; a version
number appearing in the fork entries does not imply an upstream release of the same number.

## [1.32.2-fork.8] - Unreleased

### Added
- **The desktop app shows new messages without a refresh** — the open session and its project's list update a few seconds after the files change. Until now only the WebUI did this: the desktop app never started its file watcher. It is on by default; turn it off under Settings → Session auto refresh → Live refresh. While you are scrolled up nothing moves; the new messages load when you are back at the end. Sessions listed with "load more" stay listed; a session whose file is deleted leaves the list. An open Copilot CLI sub-agent run is updated too. A refresh that fails (the open session's file was deleted) is a notification; what is on screen stays. It covers Claude Code (the main folder, custom directories), Codex, Copilot, OpenCode, Kilo Code, Kimi, Pi, Qwen, CodeBuddy, Cursor Agent, Open Interpreter and Mistral Vibe on local drives; for those whose files do not name their project (Codex and Copilot among them) the list is updated when the open session changes. The periodic refresh stays for everything else: network locations (shares, mapped drives, `\\wsl.localhost`), VS Code chats and the other providers. The WebUI server no longer watches network locations and VS Code chats either. Launch does not read the history files for this. (upstream #804, #820, #825, #831)

### Fixed
- **Messages sent while Claude Code was working were missing** — Claude Code records them as attachments, so they showed no text and search and statistics skipped them. They are now your messages: shown, searchable, and counted, so message counts in the statistics can go up; under System & Other those rows move to your messages. Queued task notifications stay as they were. (upstream #815, #817)
- **Copilot CLI sub-agent runs are apart from your conversation** — runs started with `task` were mixed into the transcript as if you had typed their prompts. They now open from the SubAgent panel, in the WebUI too, under their own model's name when Copilot records it. Texts Copilot adds itself (a skill's instructions, the autopilot nudge) are System & Other rows, not your messages. Statistics still count all of them, so message counts and output tokens do not go down; a session's count in the list no longer includes sub-agent messages. Search still finds sub-agent text and opens its session. (upstream #878)
- **Opening a session whose file was deleted** is a notification that takes it off the list, instead of the error screen.
- **Global statistics count same-named projects separately** — projects were merged by name, across providers and Claude folders. Each provider and path is now its own project, so the project count can go up and the top-projects rows can split; the token and cost totals stay the same. Same-named rows show where they are. Subagent and workflow records still count toward their parent project. (upstream #724)
- Global statistics apply long-context, 1-hour cache-write and fast-tier prices to every provider, and to Claude sessions whose date filter cuts through a day. The estimated global cost can go up; model rows there are now split by service tier, as in project statistics; requests marked `standard` and requests without a tier share a row. A main folder that is also registered as a custom directory is counted once, not twice. (upstream #902, partial)
- **Usage is priced at the rates in effect on the day of the request** (UTC), in the statistics and in the message gutter alike, so a price change no longer reprices older usage. The gutter shows a row's price from its own time; usage without a time takes the latest listed rates. (upstream #902)
- Prices that changed on 2026-12-01 or change on 2027-01-01, with the earlier rates kept: GPT-5.6 Sol (now 5 / 30), Gemini 4 Carbon and Argon (usage through 2026-11-30 was shown at twice its price), Gemini 2.5 Pro and Flash, Gemini 3.6 / 3.7 / 3.8 Flash. (upstream #902, #904, #908)
- The pricing watch script compares the rates in effect today and lists scheduled changes. (upstream #902)

### Changed
- The built-in updater is built without its optional zip support, which removes the `zip` 4.2.0 dependency. The release workflow's update formats (NSIS installer, AppImage, macOS tarball) do not use it; an update shipped as a `.zip` or `.AppImage.tar.gz` could no longer be installed. (#811)

## [1.32.2-fork.7] - 2026-12-24

Fork release: fixes picked from upstream 1.32.2–2.2.6 for problems this fork still had. Upstream's v2 redesign and rename to Omnilogue are not merged.

### Added
- **Copilot CLI and VS Code chats show more of what happened** — reasoning, tool arguments, commands with their output, and failures (a non-zero exit code included). A VS Code chat that was edited or re-run no longer repeats its old answer, and a renamed one is listed by its title. `COPILOT_HOME` is honored. (upstream #878, #879)
- **Prices for 16 more models** and retirement dates for 27. A retired model the provider reroutes is described as rerouted instead of failing. (#784, #824, #897, #908, #913)

### Changed
- Claude search skips lines that cannot contain the query before parsing them. The results are the same. (#650)
- SQLite, TLS, Zstandard, `cookie`, `url` and `serde_json` are updated to patched versions. (#811, #910)
- The Daily PR Health Digest workflow is removed. (#915)

### Fixed
- **Same-named projects were mixed in search** — Claude, Codex and Copilot hits now carry their project's path, so the project filter, the result groups and opening a hit keep such projects apart. Copilot hits had no project at all, and filtering by a Copilot project found nothing. (#724, #805)
- **A project or message-type filter could miss hits from other providers** — they were cut to the result limit before the filter; now the limit is widened for every filter, not only for a date range. (#818)
- **Rows without a timestamp showed the time the session was opened** — they take the time of the nearest dated row, or the file's when no row has one. (#745, #917)
- **Rows without an id got a new one on every read**, so a search hit on one could not be located and every refresh looked like a change. (#917)
- **Older messages** could repeat or stop loading when a file holds lines that cannot be read, and stayed locked after a failed reload. (#767, #785)
- In a conversation continued over several files, a message in an earlier file can be located once the conversation is open. (#917)
- A refresh that shifts the loaded window keeps following new messages at the end; an in-session search shows a message taller than the window from its start; navigator rows no longer overlap; very deep conversations no longer overflow the call stack. (#726, #763, #765, #789)
- Text that merely mentions an image file or URL is no longer replaced by an image. (#720)
- One Windows folder spelled two ways (`C:\a`, `/c:/a`) is one row in the project list, and hiding or labelling that row applies to all of it. (#835)
- Saving a setting before the settings file was read no longer starts from an empty file. (#832)

### Known limits
- Opening a global search hit that lives in an earlier file of a continued conversation can still end in "session not found".
- A row without a timestamp is dated by its neighbours in the viewer but by its file in a date-filtered search.
- The table keeps one price per model, so usage from before a price change is estimated at the listed rate.

## [1.32.2-fork.6] - 2026-11-27

Fork release: subagent and workflow transcripts are counted under their project, in search and in the statistics.

### Fixed
- **Search hits from workflow transcripts carried the run folder's name** — a hit under `subagents/workflows/wf_*/` was labelled `wf_…`, so it was grouped under a project that does not exist and a project filter never returned it. Search now names every hit after the folder directly under `projects/` that holds its file, at any depth.
- **The statistics counted `subagents` and `wf_*` as projects** — in the global statistics those files now count toward the project folder they were listed under, so the project count drops and that project gains their sessions, messages and tokens. The totals do not change. An orphaned subagent transcript in a project's token statistics, and the statistics of a single nested transcript, are named after the project folder too.

### Changed
- A search hit from a file lying directly in `projects/` now has no project name (it was `projects`). A folder below the project folder, whatever it is called, no longer names the project.

### Known limits
- The global statistics still count every transcript file as one session, so a project's session count now includes its subagent and workflow files. Without a date filter a workflow journal counts as a session with no messages.
- The statistics of a single session read the project name from its path: in a project folder itself named `projects`, or under a folder spelled `Projects`, a nested transcript gets another folder's name.

## [1.32.2-fork.5] - 2026-11-27

Fork release: keyword search reads fewer files when it is narrowed, and a search that has been typed over is stopped.

### Changed
- **A period or project filter now narrows what is read** — search used to read every session file it had not cached and filter the matches afterwards. It now skips, without reading, a file outside the selected project, or one last written more than an hour before the date range starts. Matches already cached are used as before, and a later, wider search reads the skipped files.
- **A search the dialog no longer needs is stopped** — typing, changing a filter, clearing the box or closing the dialog now tells the backend to stop the running search instead of only ignoring its answer. `search_messages` and `search_all_providers` accept optional `cancelGroup` / `cancelSeq`, and the new `cancel_search` command takes both. Calls without them behave as before.

### Fixed
- A message row without a timestamp was given the current time on every search, so it counted as "just now" in a date range. It now takes the time its file was last written.

### Known limits
- A search with neither a period nor a project still reads every file it has not cached.
- A stopped search stores nothing, so the next one reads those files again.
- Listing the session folders cannot be interrupted, and the non-Claude providers stop only between one provider and the next.
- The date skip relies on file modification times. On a FAT32 drive or a network share written in another time zone they can be off by hours, and a file with matches in the range could then be missed.
- In the WebUI a stopped search comes back as HTTP 500 and is logged in the browser console. No message is shown.

## [1.32.2-fork.4] - 2026-11-26

Fork release: the message viewer's filter can now hide system and other internal rows.

### Added
- **A "System & Other" filter in the message viewer** — newer Claude Code builds write internal records such as `api-request-blob` (a raw copy of the API payload, holding tool results, pending tool calls and "Environment update" text), `attachment`, `system` and `summary`. They are neither user nor assistant messages, so none of the existing role or content toggles reached them and they stayed on screen even with every filter off. The new toggle hides all of them at once. It is on by default (nothing changes until it is turned off), appears when the session contains such rows (and stays reachable while it is off), is saved with the other filters, and counts as an active filter. Filters saved by an older version load with it on.

### Known limits
- The content toggles (text, thinking, tool calls, commands) still apply to assistant messages only, so user-role rows such as tool results remain visible while the user role is on. Turn the user role off, or "System & Other" off for the raw API copies.

## [1.32.2-fork.3] - 2026-11-12

Fork release: message search gets a date filter, and its results stop saying "no preview".

### Added
- **A date filter in message search** — the filter bar gains a period menu: all time, within 24 hours, 2 days, 7 days, 30 days or 90 days, or a custom range of two dates where either end may be left open. A relative window is measured from the moment the search runs; a custom range runs from 00:00:00 on the first date to 23:59:59.999 on the last, in local time. It is sent as the backend's existing `dateRange` filter, which already applied to every provider but had no control in the UI. A start after the end, or a start date in the future, shows a short warning and sends nothing instead of failing the search.

### Fixed
- **Search results said "No preview available" for most hits** — the backend matches text inside tool payloads (command output, file contents, tool inputs), but the preview was built from the message text alone, so a hit that lived in a tool result had no snippet to show. On this machine's transcripts, searching 匿名化 matched 5,651 messages and 4,923 of them (87%) had no preview. Upstream's 1.28.0 fix, already in this build, collects tool payloads too and removed the empty previews, but it stopped at four levels of nesting and joined every string before looking, so 135 hits (2.4%) still showed the start of the message instead of the match. The preview now looks at one string at a time, at any depth, and shows the matched text for every hit (0 misses on the same data, also for two other search terms). "No preview" now appears only when a message has no text at all.
- **Subagent hits were grouped under a project called "subagents"** — a subagent transcript sits two folders below its project, and the search labelled each hit with its immediate parent folder. They now carry their project's name, and the project filter reaches them.
- **A past date range found nothing on non-Claude providers** — those providers keep their newest 250 matches before the date range is applied, so a range further back than 250 newer matches came back empty. While a date range is active they are asked for up to 20,000.
- While the search waits out its 300 ms typing delay, changing a filter now wins over the earlier query's results, and closing the dialog cancels the waiting search. Arrow keys and Enter typed into the date fields, and in the period menu, no longer move the result selection or close the dialog.

### Known limits
- The preview audit covered the Claude search path only. Codex and the other providers match on different text, so a hit there can still show the start of the message rather than the match.
- A combining mark (a base letter plus a separate accent) can still be split at the edge of a preview.

## [1.32.2-fork.2] - 2026-11-12

Fork release: GitHub Copilot messages get a per-message cost estimate in the gutter.

### Added
- **Copilot messages show an estimated cost in the gutter, as Claude Code's do** — upstream deliberately never prices Copilot, because it is billed by subscription and premium requests and token counts cannot reconstruct a charge, and the Analytics views still do not. The message gutter now prices a Copilot turn at the model's published API rate and says so: `~$0.0` in the gutter, the exact figure in the details card, and a note that this is not what Copilot charges. The note also says no cache discount is applied, because Copilot reports cached input only as a share of the prompt. The estimate never reaches the analytics totals (`SOURCE_COST_ONLY_PROVIDER_IDS` is unchanged); the opt-in is `LIST_PRICE_ESTIMATE_PROVIDER_IDS` in `src/utils/messageCost.ts`.
- **A turn that called tools is shown as a lower bound, `≥`** — VS Code records `result.usage` for the last model call of a request, not for the whole request. The one real session on this machine made 21 model calls over 115 seconds and recorded 24,262 prompt and 370 completion tokens, which is the final call's context window. A turn with tool calls therefore reads `≥$0.0` with a note that the real total is higher, rather than a figure that looks complete.
- Copilot spells Claude versions with a dot (`claude-haiku-4.5`) where the price table uses dashes. The dotted form is converted only when the result is an exact table key, optionally with a `-YYYYMMDD` date, so a version the table does not list never inherits the price of its family's base model.

### Fixed
- **Copilot Chat turns from current VS Code builds had no token counts at all** — the provider read a top-level `completionTokens` that those builds do not write. It now reads `result.usage`, then `result.metadata`, with prompt and completion counts falling back independently. Token statistics for Copilot gain input tokens as a result; for turns that used tools they count only the last call, like the gutter.
- **Auto mode hid the model that answered** — a request made in Auto mode recorded `copilot/auto`, so no price could be found. The model named in the turn's result details (for example "Claude Haiku 4.5") is used instead, as `copilot/claude-haiku-4.5`, the same shape an explicitly chosen model has, so per-model statistics do not split in two. "Auto" itself and a trailing "(Preview)" are not taken as a model name.

### Not covered
- **Copilot CLI turns show no cost.** Its sessions record only output tokens (the usage events are not written to disk), and an output-only figure would be a misleading fraction of the real cost.

## [1.32.2-fork.1] - 2026-11-12

Fork release rebased onto upstream **v1.32.2**. The fork was last aligned with upstream 1.26.3; 112 upstream commits came in (see the upstream entries for 1.27.0 through 1.32.2 below), and 38 files conflicted.

### Changed
- **Rebased onto upstream v1.32.2** — the fork gets upstream's Sessions pane, one explorer row per folder across providers, the Temporary locations group, the single header refresh button, the data-driven pricing table, the session minimap, Alt+↑/↓ prompt jumping, new providers (Z Code, Kilo, Cline's current store) and the WebUI hardening. Every fork-only feature was audited against its original commits after the merge and is still in the code, wired and covered by tests. Where upstream rebuilt the same area, the fork's behavior changed in these ways and nowhere else:
  - **Expanded projects stay open inline only where there is no Sessions pane.** From the `lg` breakpoint up, with a project selected, upstream's pane shows that project's sessions and the tree shows nothing under its rows; below `lg`, in Settings/Archive, or with nothing selected, every expanded project still lists its own sessions as before.
  - **Consecutive turns from the same model drop the gutter's time and model lines** (upstream's `hideHeader`). The per-turn cost and the details card stay, and when only the reasoning effort changed the time and model lines stay too, so the change is still flagged.
  - **A `compact_boundary` bar's body moved inside its collapsible**, expanded automatically when a search hits it. The token delta and the duration are still on the bar.
  - **The timed refresh now runs the header's refresh button** (`refreshAllConversations`) because upstream folded the per-session button into it and deleted `refreshCurrentSession`. That is the behavior Settings always described, but one tick now rescans every project rather than only the open one, so a one-minute interval is heavier on a slow network drive.

### Fixed
- **The auto-updater was never actually off.** The 1.26.3-fork.1 entry says it was switched off, and `plugins.updater.active` is indeed `false` — but Tauri v2's updater plugin has no `active` setting and ignores the key. The endpoint and the signature key were still upstream's, and the front end checks at startup by default. Because `1.32.2-fork.1` sorts below upstream's own `1.32.2` (a pre-release is lower than the release it follows), the app would have offered upstream's build as an update, and since it carries upstream's valid signature, accepting it would have replaced this fork. The endpoint now points at this fork's own releases, which publish no `latest.json`, so a startup check finds nothing and a manual check reports a failed check. The configuration test now asserts that the endpoint never names upstream, instead of asserting that it does.
- **First-paint row height for continuation turns.** Upstream subtracts 28px from a continuation row's estimated height because its header is a line above the bubble. In the fork that metadata is in the left gutter, so the row does not shrink; the subtraction made the estimate undershoot and the scrollbar jump as rows were measured. It is removed.

### Internal
- The grouped-project-list tests used `/tmp/...` paths, which upstream's Temporary locations group now folds into a collapsed bucket; they use `/work/...`.
- Six Rust tests fail on this machine and fail identically without any of these changes: they create symbolic links, which Windows refuses without the right privilege (OS error 1314).


## [1.26.3-fork.3] - 2026-09-03

### Added
- **The installer is now signed** — a self-signed Authenticode certificate is generated once, trusted in this machine's own certificate store (Trusted Root + Trusted Publishers), and its thumbprint is wired into `tauri.conf.json`'s `bundle.windows` config. `tauri build` now signs the main executable, every bundled NSIS plugin, and the setup exe itself automatically, which drops the "Unknown Publisher" warning when running the installer on this machine. The trust is local: another machine that downloads the release still sees the warning until it trusts the same certificate, or a certificate from a recognized CA is used instead.
- **Reasoning effort ("Effort") alongside the model** — Claude Code writes `effort` as a top-level field on assistant records (e.g. `"high"`), and Codex carries the same concept in `turn_context.effort`; neither was ever parsed, so the value was silently dropped on every load path. It now rides through `RawLogEntry` → `ClaudeMessage` the same way `model` does, shows up in the gutter's token-usage tooltip, and — since a turn can switch effort while keeping the same model — the gutter's "did this turn change" emphasis now lights up on an effort change too, not only a model change.

## [1.26.3-fork.1] - 2026-08-30

Fork release: a much denser transcript, the `/compact` carried-over context made readable, and the project list filtered by where the work actually ran.

### Added
- **The context carried over by `/compact` is readable instead of clipped** — Claude Code records a `/compact` as two rows: a `compact_boundary` system record and a synthetic `user` turn flagged `isCompactSummary` whose body is the entire rolled-over context, typically around 16k characters and observed up to 31k. The backend never deserialized that flag, so the summary fell through to the ordinary chat bubble and arrived as three clipped lines of plain text in a narrow right-aligned box — the whole point of the record was on screen and unreadable. The flag now rides through `RawLogEntry` and `ClaudeMessage` the way `compactMetadata` already did, and the row gets its own full-width collapsible card that renders the summary as Markdown and expands itself when a search matches inside it. The boundary bar above it now reports pre → post tokens, how long the compact took, and its content line, which the microcompact branch was already showing.
- **A copy button on the compacted-context card** — the only way to get the summary out was to expand the card and drag-select thousands of rendered lines. The header now carries a copy control that hands over the raw Markdown source in one click; it reads the content prop rather than the DOM, so it works while the card is still collapsed. Copy failures surface as a toast rather than a console error and a two-second icon flip, because a silent failure on a 15k-character copy is worth saying out loud.
- **An opt-in timed session refresh, in whole minutes** — the header's refresh button had to be pressed by hand. Settings gains a section that runs the same reload on a timer (1–1440 minutes, default 5, off unless you turn it on). This complements the file watcher rather than replacing it: the watcher only fires on a local filesystem event, so it never sees sessions written to a network drive or any share it cannot subscribe to. A tick is skipped while the previous refresh is still in flight, so a short interval on a large session cannot stack overlapping reloads. The setting lives in user metadata beside the WSL and custom-directory settings, which meant the Rust `UserSettings` struct needed the matching field — without it serde drops the value on save without complaint.
- **Projects say which environment they ran in, and the list can be filtered on it** — the left pane could tell you which provider a project came from, but not where the work ran or whether anyone was sitting there while it ran; with 2,992 scheduled batches in a single project, that distinction is most of the list. A full scan of the history found exactly one field that can answer it, the top-level `entrypoint` — there is no `/routine` marker and no hostname anywhere in the logs — and it separates the projects cleanly, with scheduled Agent SDK batches running as `sdk-cli` and everything else as `claude-desktop` or `cli`. Projects now carry that value, read on the same pass that already opened the newest session files looking for a `cwd`, and decided by majority over the newest handful rather than by the single newest file: one project here holds 2,992 `sdk-cli` sessions next to 18 desktop ones, two of them consecutive, and the newest file alone would have relabelled an automated project as interactive for that stretch. Above the search box there are now two controls: an environment dropdown offering only what the loaded history actually contains, plus any label written by hand, and a routine toggle that defaults to off and hides headless SDK runs. Both the label and the routine flag can be overridden from the per-project menu that already carried hide/unhide, and a hand-set answer always wins — including an explicit "not routine". The two settings live in `user-data.json` next to `hiddenPatterns` and `groupingMode`, since they decide which projects exist in the list and the per-project overrides they work against already live there; a stored environment no project answers to any more, after a rename or a machine whose work is gone, falls back to "All" for the session instead of silently emptying the pane.

### Changed
- **Message frames sit flush against each other** — two passes were needed, and the second found that the first had partly missed. The first tightened the shared message frame padding, the chat bubble margin and the renderer spacing tokens, taking adjacent messages from roughly 28px apart to about 6px. The second discovered that the card renderer it had also edited is rendered by nothing: every card goes through the `Renderer` wrapper in `shared/RendererHeader`, which still opened with a 6px top margin, and that the space still visible on screen was coming from elsewhere entirely — prose overrides giving every markdown block 4.5px above and below with no first/last-child reset, a card header with a 24px floor over roughly 22px of content, and fixed text sizes that set `font-size` only, leaving preflight's 1.5 line-height to put 12px text in an 18px box and charge 6px for every line of dense card text. The row frame now drops its vertical padding and the bubbles their bottom margin, so the separation between messages comes from the bubble's own border and background rather than from whitespace between invisible boxes. The content-array wrapper, which emitted a bare 4px margin on assistant text rows where every entry is skipped because `MessageContentDisplay` already rendered the text, now removes itself when it has no children.
- **Message metadata moved into a left gutter, and now says what the turn cost** — the header sat on its own line above every bubble, so the eye had to travel down through a row of small grey text before reaching the message, and consecutive frames could never touch. The same information now runs down a narrow column beside the bubble, which buys that line back and lines the metadata up in a single vertical rhythm. Its third line is new: the estimated API cost of the turn. Modern Claude Code no longer writes `costUSD` into its JSONL rows at all, so the figure has to be rebuilt from the token counts, and the only code that knew how lived in `AssistantMessageDetails`, which nothing had rendered for some time; that algorithm is now a tested utility and the dead component is gone rather than left to drift. The part worth preserving is the cache-write split — rows report writes both as a flat total and as a 5-minute/1-hour breakdown, the one-hour TTL bills at roughly 1.6x, and real sessions are dominated by one-hour writes, so pricing both at the same rate would be wrong by a wide margin rather than a rounding error. The gutter is too narrow for everything the old header carried, so the role label moves into the timestamp tooltip and the full model id into the details panel, which now opens from the left edge instead of pointing off-screen.
- **The project tree keeps every expanded project open** — expanding a project used to collapse all the others, which was deliberate: the store held one flat session list, always the selected project's, and the grouped list only rendered sessions when a row was both expanded and selected, so leaving siblings open would have shown expanded rows with nothing beneath them. There is now a session page per project path; rows other than the selected one read their own cached page, filled when the row is expanded, while the selected row keeps reading the flat fields that selection and the file watcher keep freshest. Paging requests are keyed per path, because one shared request id let a second expansion cancel the first and leave it permanently empty. Since multi-select can delete sessions and several lists can now be on screen at once, a selection records the project that started it and only that list shows checkboxes. Opening global statistics no longer collapses the tree either — with several projects able to stay open, the expansions are the user's own arrangement rather than incidental state.
- **The auto-updater is switched off in this fork, and no updater artifacts are produced** — the updater endpoint points at the upstream repository's releases, so an installed fork build would quietly replace itself with upstream's next release and lose everything on this branch. The fork also holds none of the signing secrets those artifacts require, so producing them fails regardless. The endpoint and public key are left in the configuration for whenever the updater is turned back on; only the `active` flag and artifact generation are off. Update this build by installing a new one by hand.

### Fixed
- **Search only searches what the visibility toggles keep on screen** — session search ran over the full unfiltered transcript while the renderer skips whole rows (role toggles) and individual blocks (thinking and tool calls). A hit inside hidden content still counted as a match, so the match counter would advance onto a row with no visible `<mark>` and the highlight appeared to vanish. Searchable-text extraction now takes the content-type filter and gates thinking, tool and command blocks the same way the content-array renderer does — only for assistant messages, since that is the only place the renderer skips blocks — and the search runs the shared display filter first, falling back to a linear scan while a filter is active because the Worker index is built from the unfiltered session. Toggling a filter re-runs the active query, so matches never go stale.
- **Hidden projects came back the moment grouping was turned off** — the three grouping modes read three differently shaped inputs and each carried its own copy of the filter predicate, which is why a filter added to only some of them looked broken exactly when the user switched modes. Consolidating them onto one predicate exposed the real bug behind that: the flat list was handed the raw project array and never excluded hidden projects, while the directory and worktree modes got their exclusion from the store getters and were fine. Hidden projects are now dropped in every mode.
- **`sdk-cli` sessions had no source badge and were reachable only under "All"** — entrypoint normalization dropped the value on the floor, which in this history meant 89% of it went uncategorised. It gets its own category rather than being folded into `cli`, since folding would erase precisely the distinction the new environment filter exists to draw.
- **Model names without a trailing date were not shortened** — every branch of the short-name helper required a date suffix, and four of the five model ids in a current log do not have one, so `claude-opus-5` came through untouched and did not fit the new gutter.
- **Session rows overlapped at large app font scales** — the virtualized session list's fixed row height was a hard-coded constant sized for the old roomy metrics. It is recomputed for the tightened row and now scales with the app font scale, which also fixes rows colliding at 130%. (#284)
- **The scrollbar lurched while rows were being measured** — the virtual list's per-type height guesses were sized for the old roomy layout and overshot a real row by two or three times, so the scrollbar jumped as react-virtual measured for real. They are brought down to the compact frame; they remain first-paint estimates only.

### Internal
- The development mock served a single project, one session, and plain-text turns, so none of this work could be seen with `VITE_MOCK=1 pnpm dev`. It now serves a second project, a `compact_boundary` with its `isCompactSummary` turn, an assistant turn carrying thinking and tool blocks, the paginated session and message endpoints the app actually calls, and an in-memory settings round-trip.
- The configuration tests still asserted that the updater and its artifacts were both on, and had been two assertions red since they were turned off. They now assert what the fork ships. The endpoint and public-key assertions are deliberately left alone.
## [Unreleased]

## [1.32.2] - 2026-10-20

Patch release for Recent Edits; upgrade if you use Codex, OpenCode or Kilo.

### Fixed
- **Restore in Recent Edits only writes a recorded whole-file version** (desktop and WebUI). For an edit recorded as a patch or a partial change (Codex patches, OpenCode and Kilo edits, or an edit whose result could not be reconstructed), the Restore button is disabled and says why, and restoring such content is refused instead of writing it over the file. Recorded whole-file versions (Claude edits and writes, OpenCode and Kilo writes) restore as before. (#682, backported; #705)

## [1.32.1] - 2026-10-20

Patch release for the WebUI server mode (`--serve`); upgrade if you run the WebUI.

### Security
- **History readers stay inside the history folders** (desktop and WebUI). The session list, subagent list, project list, message search, recent edits, usage statistics, archives and the list of sessions about to expire no longer read a session or subagent file through a symbolic link inside a Claude history folder. A project folder under `projects/` that is itself a link is no longer counted in the global summary; that project's own statistics are unchanged. (#691, backported; #696)

### Fixed
- **A folder named like a session file no longer stalls loading.** History readers open regular files only: an entry in a history folder that is named like a session but is not a file is skipped by the lists and archives and refused when opened directly, instead of stalling the request. (#696)
- **WebUI: an empty Claude folder means the default one.** Requests that leave the Claude folder empty (project list, search, global statistics) read `~/.claude` instead of a `projects` folder in the server's working directory. (#693)

## [1.32.0] - 2026-10-11

### Added
- **Jump between prompts with Alt+↑ / Alt+↓** (⌥↑ / ⌥↓ on macOS). Moves the message list to the previous or next prompt you typed (slash commands included), with or without the Messages panel open. Ignored in text fields and dialogs, and it also works with focus in the project tree. (#629, #630)
- **Session minimap** (opt-in): a strip beside the message list that shows the whole loaded session as colored blocks by row kind, with a box for the visible part; click or drag to move. Turn it on in the settings menu → View → Show session minimap, or with ⌘/Ctrl+Shift+F. (#599, #634)

### Fixed
- **Restore preview in Recent Edits**: the confirmation now shows what restoring will change in the WebUI too (it read project files through a generic endpoint the WebUI refuses), and opening it no longer crashes when the file differs. (#640, #641, #642)
- **Restore safety**: restore and its preview refuse a symlinked target or parent directory, the preview skips files over 5 MiB and non-regular files, and the restore's temporary file is always created fresh. (#641)
- Restoring from Recent Edits uses the row's current project scope instead of a stale one. (#633)
- **Pricing**: Claude Sonnet 5.5 cache reads are $0.10 per million tokens (lowered by Anthropic on 2026-10-07); Claude Haiku 5.5 is priced, including its higher rate for prompts over 100,000 tokens; Gemini Nano Banana image generation is no longer priced as text. Aggregate stats now apply the long-context rates of GPT-6 Sol / 6.1 Sol / 6 Luna / 6 Astra and Grok 4.7. (#639)

### Internal
- The weekly pricing watch lists feed values already verified as feed artifacts separately instead of re-flagging them. (#638)
- Serena project config moved to the Serena 1.7 schema, with the Rust language server enabled. (#636)

## [1.31.0] - 2026-10-04

### Added
- **Custom arguments for session resume, per CLI.** Settings → Session Resume lets you add extra flags for each assistant's resume command (for example `--dangerously-skip-permissions` for Claude Code). They apply to both "Copy resume command" and "Open in terminal", with a live preview and inline validation. Dangerous flags are highlighted, and resuming several sessions with one asks for confirmation. (#509, #595, #628)

### Fixed
- **Claude Opus 5.5 cost was overstated.** Opus 5.5 sessions were priced at Opus 5 rates; they now use Opus 5.5's own $4 / $20 (cache reads $0.20), including model ids with a `[1m]` suffix. (#625)
- Pricing added for GPT-6 Sol, GPT-6.1 Sol, GPT-6 Luna, GPT-6 Astra, Gemini 3.8 Flash, Grok 4.7 and Claude Sonnet 5.5. Claude Sonnet 4.5 shows its announced retirement on 2026-11-30. (#625)
- The Messages panel marks a row as failed when any of its task notifications failed, not only the first, and ToolSearch's "Tool loaded." note no longer shows as a typed prompt. (#626)
- Windows: file-watch events use plain paths, so the open session refreshes when its file changes; settings and export paths on network shares (UNC) are matched correctly. (#604, #624)

### Internal
- Tests updated for Rust 1.99's `clippy::assert_is_empty` lint. (#627)

## [1.30.0] - 2026-10-01

### Security
- **WebUI server mode (`--serve`) hardening** ([GHSA-j5r9-j75x-wprj](https://github.com/jhlee0409/claude-code-history-viewer/security/advisories/GHSA-j5r9-j75x-wprj)). Upgrade if you run the WebUI.
  - Endpoints that take a session or project path only accept paths under the configured history roots (`~/.claude/projects`, `CLAUDE_CONFIG_DIR`, custom Claude directories, the app archive folder); anything else gets one uniform error. Provider loaders (including Aider and the Cline family) confine path-bearing ids to their own discovery roots. (#617, #620)
  - Project-scoped settings endpoints and the Board's git log only accept project directories recorded in Claude history. In the WebUI, non-Claude providers no longer get git log or project-scoped settings reads. (#618)
  - Custom Claude directories are now server configuration: the WebUI can no longer add, change or remove them. Set them from the desktop app, `CLAUDE_CONFIG_DIR`, or the server's `user-data.json`. (#617)
- **Project settings saves stay inside the project** (desktop and WebUI): a symlinked `.claude` directory or a pre-existing link at the temp-file path is no longer written through. (#618)

### Added
- **Messages panel row kinds:** typed prompts, agent updates, slash commands and injected context get their own icon, and a "Show my prompts only" filter; tool-result rows no longer show as "(user message)". The panel's text filter matches the visible row kind. (#600, #615)
- **Claude Code auto-generated session titles** (`ai-title` records) are used for session names, with the priority custom rename › auto title › legacy summary › first message — in the session list, stats, CLI `--export`, and archives (existing archives update on first open). (#601, #611, #616, #622)

### Fixed
- Codex sessions from models that store reasoning in `content` instead of `summary` (e.g. DeepSeek) now show their reasoning. (#597, #610)
- Task notifications with `killed`, `stopped` or `error` status render as failed instead of "DONE". (#615)
- Refreshing (manual, file watcher, sidechain toggle) keeps the open session and its view in place, including subagent views and sessions beyond the first page of the list; a page loaded during a refresh no longer leaves gaps in the list. (#603, #609, #612, #614, #621)
- Clicking a relative or `file:` link in a transcript no longer navigates the app window away; bare `data:`/`blob:` links are blocked unless they are downloads. (#602, #613)
- Restoring a file from Recent Edits honors `replace_all` edits. (#606)
- Renaming or resetting a session name ends the rewritten JSONL with a newline, so Claude Code's next append isn't glued to the last line. (#607)
- Saving MCP servers refuses to overwrite a config file that fails to parse instead of replacing it with `{}`. (#605)
- Concurrent metadata saves (session/project metadata, settings) no longer lose updates. (#623)
- MCP project entries in `~/.claude.json` are keyed by the canonical project path. (#618)

## [1.29.0] - 2026-09-28

### Added
- **Z Code (Z.ai) provider** — sessions from Z Code's SQLite store (`~/.zcode/cli/db/db.sqlite`, or `ZCODE_HOME`) with titles, tool calls, thinking and token usage, searchable and included in analytics. Brings coverage to 31 assistants. (#573)

### Changed
- **Subagent usage counts toward the session that spawned it.** Under the default *Billing Total* mode, a session's token and cost stats now include the subagent runs it delegated to, and *Conversation Only* still shows the main thread alone. This matches the existing policy that subagent (sidechain) usage is billed usage. (#577)
  - **Claude Code:** transcripts under `<session>/subagents/` are folded into their parent session. In the Token Statistics per-session list, the project summary and session comparison, they no longer appear as separate sessions. Their usage shows in the parent's row, so session counts drop, but project and global totals are unchanged. On a real session with 11 runs, subagents were ~34% of its billed usage. (#594)
  - **Z Code:** subagent runs were previously left out of every stats view. They now count toward their parent session, and toward project and global totals. (#593)
- Redundant Claude predecessor sessions are hidden from the session list when every continuation already contains their history and they have no activity of their own after a branch point. (#572)

### Performance
- **Session lists load much faster on large histories.** The cross-file chain scan skips JSON parsing for transcripts without a `compact_boundary` event, using a memory-mapped prefilter, and runs in parallel. Codex rollouts also load in parallel. Measured on 16k Claude sessions (9.9 GB), the first load dropped from 22 s to 2 s. (#591)

### Internal
- Frontend CI now also runs `vite build`, so bundler and config failures surface on the PR instead of at release time. (#592)

## [1.28.0] - 2026-09-26

### Added
- **Cline's current session store** — recent Cline releases (the VS Code extension included) save sessions under `~/.cline/data/sessions/` instead of the editor's `globalStorage`, so their history was invisible. Those sessions now appear under Cline with titles, full transcripts (thinking, tool calls and results), and token usage and cost in the stats views. (#582, #589)
- **Kilo Code's OpenCode-core store** (`kilo.db`) is read as its own Kilo provider, with live refresh and global stats. Tasks from the older Cline-style Kilo store are still read. (#580)
- **Sessions pane** — from the `lg` breakpoint up, the selected project's sessions open in their own resizable column instead of pushing the other projects out of the sidebar.
- **One row per folder across providers** — a directory used by several tools (Claude Code, Codex, OpenCode, …) is one explorer row, with the other providers shown as chips.
- **Temporary locations group** — projects under OS temp and cache directories collapse into a group instead of crowding the top of the list.
- **Tool calls are summarized in the collapsed row** (command, path, pattern or intent) and expand in one click, including for providers that emit lowercase tool names.
- Cursor Agent sessions show the title set with `/rename` in the CLI. (#571)

### Changed
- **Header:** one segmented view switcher, one refresh button, and the tools moved into the app menu, replacing eleven icon-only buttons.
- Consecutive assistant turns from the same model no longer repeat the role/time/model header on every tool call.
- **Pricing table:** every analytics rate was re-verified against the providers' official pricing pages. Several wrong prices were corrected (GPT-5.6 Sol, Grok Code Fast aliases, MiniMax M3/M2.x, Claude Fable/Mythos 5.1 cache reads, …).
- **Fast / priority tiers are priced.** Retired models keep their last rate and show a "retired / retires {date}" badge with the recommended replacement. The Global Overview adds a "Retiring models" card.
- **The Claude Code transcript-retention setting** (`cleanupPeriodDays`) is now labelled as Claude Code's own setting, and the copy states that this app never deletes sessions. (#587)

### Fixed
- **Output tokens were undercounted by roughly 40%** for Claude Code sessions. A streamed turn is written as several rows with growing `output_tokens`, and only the first row was counted. Each turn now counts its final usage once, in both live and cached stats. Long-context tiers and cache TTL splits stay correct. (#575, #585)
- **Cline, Roo Code and Kilo Code on Windows:** the extensions were never discovered, because no Windows data path was searched. Their project paths also split at the drive-letter colon. Both are fixed. (#582, #586, #588)
- **Transcript retention above 365 days can be set**, as Claude Code's docs recommend (e.g. 3650). A saved value above 365 is no longer shown as 30 days. `0`, which Claude Code rejects, can no longer be written. (#587, #590)
- Plural strings render correctly in every locale ("79 messages", not "79 message").
- User messages are no longer rendered twice for providers that store user turns as content arrays (OpenCode, pi, oh-my-pi). (#567)
- Collapsibles inside one message no longer all toggle together.
- Global search previews show the matched text even when the hit is inside a tool payload.
- Analytics and Global Overview show "All time" when no date filter is set, instead of today's date.
- MCP server, custom directory and WSL failures raise a visible error toast instead of looking like success.
- Light-theme chrome and status colors follow theme tokens, and dark-theme status foregrounds meet contrast.
- KPI cards, Settings Manager and header titles reflow in narrow panes.
- Branched Claude conversations are preserved across session files (#568). Symlinked `.jsonl` files are skipped during cross-file chain scans.
- oh-my-pi sessions parse with the current schema.
- The search worker bundles on macOS x86_64 builds. (#579)

### Internal
- CI's frontend suite runs again: a transitive `nwsapi` bump had made a Radix dropdown test time out on every run since 2026-09-01. (#584)
- `scripts/check-model-pricing.mjs` and a weekly `pricing-watch` workflow flag pricing drift for maintainer review.

## [1.27.0] - 2026-09-01

Minor release: Antigravity desktop sessions have titles and a conversation again, and live refresh works for database-backed providers.

### Added
- **Antigravity desktop sessions now show their real title, step count and last agent message** — the desktop app encrypts its transcripts (`~/.gemini/antigravity/conversations/<uuid>.pb`, byte entropy 8.00/8.00 with no container magic), so the only thing the rpc-cache scan could surface was token counters. Sessions listed as a wall of UUIDs with `0 steps` and opened to a blank conversation. Antigravity also keeps a plaintext mirror of the same sessions in its editor storage, and that is now read: the human title, the true step count, created/updated timestamps, the workspace folder and git remote, and a snapshot of the most recent steps — including the last message the agent sent you and the task it was working on. A session that used to render as `a19930c6-… (0 calls · 0 steps · …)` now reads `Fixing Step Sync Interval (0 calls · 18 steps · …)`. Note the limits: that store keeps only the newest steps, so what you get is the tail of the conversation, not the full history, and a session it holds only metadata for still shows no messages. The rest stays unreadable for as long as Antigravity encrypts it. (#564) — reported by @Bloodborne

### Fixed
- **Live refresh never fired for OpenCode** — OpenCode keeps sessions in SQLite, so a database write cannot be attributed to one project or session and the watcher broadcasts `opencode://*`, meaning "refresh all OpenCode data". The frontend compared that against the selected project and session for exact equality, matched nothing, and dropped every event. Neither the open conversation nor the session list updated while a session was being written to; the header refresh button was the only way to see new messages. Wildcards now resolve against the current selection, and the existing debounce, quiet-period and near-bottom deferral still apply, so a streaming session does not thrash. Provider-agnostic, so any future database-backed provider gets it too. (#566) — reported with a full source diagnosis by @GoldenStain
- **Subagents opened empty for every non-Claude provider** — clicking a subagent or parallel-task chip built a session for the subagent file without carrying the provider over, so the request went out as Claude, looked for the file under the Claude directory, and came back with nothing. (#565) — fixed by @1bosh

### Internal
- Dependencies updated to clear every `pnpm audit` advisory, including rollup's path traversal in output filename generation (CVE-2026-27606, rollup < 4.59.0 → 4.63.1) plus vite 7.3.6, vitest 4.1.11 and the postcss, nanoid, brace-expansion, minimatch, picomatch, js-yaml, flatted, form-data, ws, yaml, ajv, diff and @babel/core chains. (#563) — reported by @begininvoke
- Removed the conversation `.pb` tool-name scan. It byte-scraped encrypted data for overlay phrases, so it could only ever return nothing while implying the transcript was readable — which made the empty Antigravity conversation view look like a parsing bug. The log-based parser, which has a documented plaintext format, is unchanged. (#564)

### Breaking
- None.

## [1.26.3] - 2026-08-29

Patch release: restore is authorised by what the project actually edited.

### Changed
- **Restore now checks the project's edit history instead of the bind address** — restoring a file used to be permitted outright when the server was on loopback *and* authenticated, and otherwise held to the export allowlist, which does not cover project directories. The socket is no longer part of the decision. The only paths restore will write are ones the project's session logs record as edit targets, which is the same set the panel shows you. A project you happened to start Claude in from your home directory therefore grants nothing extra — only the files Claude actually edited there. (#525, #562)

### Breaking
- **`POST /api/restore_file` requires `projectPath`.** Only affects scripts calling the WebUI HTTP API directly; the app and the WebUI frontend pass it themselves. Requests without it are refused, as are paths the named project has no recorded edit for. Add `"projectPath"` — and `"sessionFilePath"` if you want the check narrowed to one session — alongside `filePath` and `content`.

## [1.26.2] - 2026-08-29

Patch release: database-backed providers work again over `--serve`.

### Fixed
- **`--serve` rejected every session that is not a file** — providers that keep sessions in a database rather than on disk identify them with a URI (`opencode://…`, `zed://…`, `forgecode-db://…`, and fourteen more). The WebUI path guard treated those as filesystem paths, failed to resolve a parent directory that does not exist, and answered `Invalid path`. That broke five endpoints for every such provider: the SubAgent panel, session delete, session rename, resetting a native name, and — with some irony — renaming an OpenCode session title. Desktop was unaffected, which is why it went unnoticed. (#560, #561) — reported with a full source diagnosis by @GoldenStain
- **OpenCode subagents never appeared** — OpenCode has no sidechain files; a Task run is a child row in its `session` table. The SubAgent panel scanned the parent's directory for `agent-*.jsonl`, found nothing, and showed an error. It now reads child sessions from the database, and clicking one opens it. (#560, #561)

### Internal
- The Rust suite passes on Windows for the first time and now gates CI, both feature sets. It was 41 failures when the platform was added in #539 — including a lib test binary that had stopped compiling there entirely, so the platform had no coverage at all and nothing said so. (#540, #541, #548, #551, #559)

### Breaking
- None.

## [1.26.1] - 2026-08-28

Patch release: correctness fixes for message ordering, Windows project paths, and the Recent Edits dock.

### Fixed
- **Messages could appear out of order, and older ones appear lost** — opening a session that is only partially loaded sorted the visible window by tree position rather than by time, so a reply could render above the message it answered. Worst observed case put a message twelve days out of place, and the very oldest turns looked absent until the rest of the session loaded. The window is now ordered chronologically. (#535, #542)
- **Windows: project paths shown as their raw storage folder** — the folder-name decoder could not run on Windows at all. Its marker was the literal `.claude/projects/`, which never matches a `…\.claude\projects\…` path; it required a leading dash, which a drive-lettered name does not have; and it rooted every candidate at `/`. With all three, a project whose `sessions-index.json` was missing or stale surfaced as `…\projects\D--OneDrive---…`, and a project that had been moved kept showing its old path. (#548, #549)
- **Recent Edits dock showing stale rows** — deselecting and quickly reselecting the same project produced two requests carrying the same key, and the in-flight guard compared keys for equality, so the first response landed on top of the second. (#538, #543)
- **Recent Edits dock closing on deselect** — clicking the already-selected project in the tree collapsed it, and the dock was gated on a project being selected, so the whole panel unmounted. It is a workspace fixture and now stays put. (#534, #533) — thanks @jprisant

### Breaking
- None.

## [1.26.0] - 2026-08-27

Feature and fix release: Kimi Code sessions, a dockable Recent Edits panel, and a round of correctness work on the file watcher, WebUI file writes, and async runtime behaviour.

### Added
- **Kimi Code sessions** — `~/.kimi-code` sessions are read alongside the legacy kimi-cli store, under the same **Kimi** provider. The per-agent wire journal is replayed and folded (deferred messages, interrupted tool calls, undo anchors, compaction and clear), workspaces are grouped from `workspaces.json`, and VS Code sessions are tagged so the existing source filters apply. `KIMI_CODE_HOME` overrides the root. (#513, #524)
- **Dockable Recent Edits panel** — Recent Edits can sit beside the transcript as a resizable panel instead of taking the whole content area, with a compact row density, a session/project scope toggle, per-file or per-edit grouping, and a missing-on-disk filter. Restoring a file now previews what it will overwrite. (#515)

### Fixed
- **A session being written to no longer closes itself** — any write to an open session's `.jsonl` dropped the app back to the "select a session" empty state, making it impossible to watch a live session. The watcher's project reload also no longer blanks the sidebar on every tick. (#527, #531)
- **WebUI file restore is no longer unrestricted** — over `--serve`, `restore_file` wrote anywhere the process could reach while `read_text_file` beside it enforced an allowlist. Writes now require the allowlist unless the server is both bound to loopback and authenticated. (#520)
- **Recent Edits refetched on every visit** — the fetch cache compared two values that can never be equal, so opening the view re-walked and re-parsed every session file in the project. The cache is now keyed on the requested project, invalidated when the watcher reports a change, and its pagination cursor is replaced together with its rows. (#514, #517, #522)
- **Project tree icons vanishing** — rapidly toggling the provider filter chips dropped chevron and folder icons from some rows under WebKit. (#512)
- **Dangling skip links** — "skip to message navigator" stayed in the tab order pointing at a missing target outside the transcript view, and "skip to project explorer" did the same on mobile with the drawer closed. (#530)
- **Star history chart** in every README language. (#504)

### Performance
- **Heavy reads no longer block the async runtime** — `scan_projects`, `load_project_sessions`, `load_project_sessions_page`, `search_messages` and `get_recent_edits` did entirely synchronous work inside `async fn`, holding the runtime for the length of a scan. They now run on the blocking pool. (#528)

### Breaking
- None.

## [1.25.0] - 2026-08-19

Feature and fix release: LaTeX math in transcripts, more useful Codex global search, and a Linux WebKit crash workaround for non-AppImage builds.

### Added
- **KaTeX math rendering** — `$…$` / `$$…$$` in assistant markdown now render as formulas across message views. (#499)

### Fixed
- **Codex global search ranking** — conversation prompts and replies stay above tool-only matches; JSON-escaped query text is still found. (#506)
- **Linux WebKit DMA-BUF crash** — `WEBKIT_DISABLE_DMABUF_RENDERER=1` is set for all Linux launches when unset, not only AppImage. User override is preserved. (#503)

### Breaking
- None.

## [1.24.1] - 2026-08-16

Patch release: resolves the Rust dependency security audit failure after v1.24.0.

### Fixed
- Updated `tauri-plugin-log` to remove the vulnerable `rkyv 0.7.46` transitive dependency.

## [1.24.0] - 2026-08-16

Feature and fix release: model-aware analytics, corrected token accounting, and more compact window layouts.

### Added
- **Model-aware cost analytics** — model usage, context tiers, cache TTLs, service tiers, provider-reported costs, and separately reported reasoning tokens are represented in project and global statistics.
- **Reasoning-token distribution** — reasoning usage is shown separately in token analytics while remaining included in applicable cost estimates.

### Changed
- **Compact desktop layouts** — the main window can shrink to 380×400 for side-by-side use when the sidebar and navigator are collapsed.
- **Pricing status clarity** — known prices, source-reported costs, unknown models, and subscription/proxy usage are distinguished instead of being presented as one fallback estimate.

### Fixed
- Duplicate token and cost counting across repeated provider usage records.
- Missing cache, reasoning, and cost fields in provider histories, including OpenCode and Gemini-compatible payloads.
- Unknown or unsupported models no longer receive invented token-price estimates.

### Breaking
- None.

## [1.23.0] - 2026-08-16

Feature and fix release: broader provider coverage, deep links, session continuity, and safer project/search workflows.

### Added
- **Cross-file Claude session continuations** — related transcript files are merged into one browsable conversation.
- **Grok CLI support** — browse Grok CLI conversations and attribute their model usage in analytics.
- **Cursor global statistics** — Cursor usage now participates in global analytics.
- **WebUI session and message deep links** — share or restore a direct link to a conversation and message.

### Changed
- **Global search navigation** — selecting a result now expands and selects the owning project/session in the sidebar.
- **Unavailable worktree history** — conversations remain visible and searchable after their last-known worktree is removed, while invalid resume actions are disabled.
- **Windows resume commands** — generated commands work from both CMD and PowerShell.
- **Startup provider discovery** — WSL-only and provider-specific scans avoid unnecessary native Claude assumptions.

### Fixed
- Codex-only global search now works when no Claude data directory exists.
- Windows Claude session rename validation accepts extended-length representations of the default Claude path.
- Pi, oh-my-pi, and Gemini usage is routed correctly through token statistics.

### Breaking
- None.

## [1.22.0] - 2026-07-18

Feature release: multi-session terminal resume, a full Recent Edits diff view, richer in-session search, and two new/expanded providers (Antigravity CLI, VS Code legacy sessions).

### Added
- **Resume multiple sessions in a terminal** — multi-select sessions and open each in a new terminal window; desktop-only (hidden in WebUI `--serve` mode) with a whitelisted, per-OS terminal launcher. (#463, closes #462)
- **Recent Edits diff view** — expand a file edit into a full added/removed diff, with clickable +N/−N stats to jump straight to added or removed lines. (#473)
- **"Reveal in folder" for edited files** — open the containing folder from a Recent Edits row (Finder/Explorer/file manager); shown only for real absolute paths in the desktop app. (#475)
- **Antigravity CLI provider** — reads Google's `~/.gemini/antigravity-cli/` conversation store (history index + per-session transcripts), following its move away from the legacy `gemini-cli`. (#470, closes #452)
- **Structured AskUserQuestion rendering** — the tool now renders CLI-style (question, header, and each option's label/description, single/multi-select) instead of raw JSON. (#481)

### Fixed
- **In-session search misses inside collapsed tool cards** — a match inside a collapsed tool block (e.g. AskUserQuestion) now auto-expands and highlights the matched text, and navigating between occurrences scrolls straight to the match instead of double-scrolling through the message. (#481, #429)
- **Cursor Agent CLI transcript rendering** — strip the `<user_query>`/`<context>` XML envelope from prompts, hide fully-`[REDACTED]` messages (keeping partially-redacted ones), and surface `tool_result` / `command_output` (shell) output that was previously missing. (#482, closes #472)
- **Session rename under symlinked project dirs** — renaming works for sessions in depth-1 symlinked project directories and registered custom Claude directories, with a hardened path validator. (#478)
- **Renames reflected in `claude -r`** — a custom-title event is written so Claude Code 2.x shows renamed sessions on resume. (#477)
- **VS Code legacy sessions** — read legacy `.json` chat sessions and multi-root workspaces. (#469)
- **Folder selector layout** — a long path no longer distorts the folder-select dialog width. (#479)

## [1.21.0] - 2026-07-12

Performance release: a full data-scaling pass for large histories — paginated message loading, cached analytics, and self-validating search caches — plus session multi-select with mass delete.

### Added
- **Session multi-select with mass delete** — Finder-style selection (Shift range, Cmd/Ctrl toggle) with a selection bar for copying session IDs and deleting in bulk; providers that don't support deletion are skipped with a notice. (#456)
- **"Load & select all" for paginated session lists** — select-all now shows exactly how many loaded sessions it covers, warns when more sessions exist on disk than are loaded, and can page in the rest before selecting. (#459)
- **Vibe image attachments** render in session transcripts.
- **Codex zstd-compressed rollouts** (`.jsonl.zst`) are discovered and parsed.

### Performance
- **Messages load in pages** — opening a session fetches the newest ~200 messages instead of the whole transcript (a 47k-message session no longer stalls the app). Scrolling up loads earlier pages with a stable viewport; deep links and search jumps extend the window automatically; export and in-session search still cover the complete conversation. (#458)
- **Project session lists load in pages** with an explicit "load more" control. (#381)
- **Analytics statistics are cached per file** — the global/project dashboards re-parse only files that actually changed instead of the entire corpus on every open and date-filter change, with byte-identical results. (#464)
- **Search results stay cached while sessions are being written** — the search cache validates each file's size/mtime at serve time instead of evicting everything on any file change; filter and limit changes reuse cached matches with zero re-scans. (#467)
- **Global-search result clicks resolve directly** — the clicked result's project is tried first (one request in the common case) and any fallback sweep runs in parallel batches with cancellation, replacing the serial all-projects scan. (#466)
- **The project sidebar stays responsive with large project counts** — search filtering is deferred off the keystroke path and collapsed rows skip offscreen rendering. (#460)
- **Huge tool outputs no longer freeze the viewer** — syntax highlighting is skipped above 50k characters and very large text/JSON blocks render a preview with an explicit "show all". (#461)
- **VS Code-family workspace scans run in parallel** (Cursor, VS Code, Trae, Cline, Crush) on a bounded pool, so locked workspace databases no longer stack 5-second waits serially at startup. (#468)

### Fixed
- **WebUI `--serve` mode**: `detect_claude_config_dir` was missing from the server router — `CLAUDE_CONFIG_DIR` auto-detection silently failed and every session logged a 405 console error. (#465)
- The multi-select session checkbox is keyboard-operable (a11y).
- Codex rollouts without a `session_meta` are identified via `turn_context` cwd and filename id.

## [1.20.0] - 2026-07-12

Feature release: Mistral Vibe provider support (now 28 supported assistants) plus analytics and live-refresh fixes.

### Added
- **Mistral Vibe provider support** — sessions from `~/.vibe/logs/session/` (`meta.json` + `messages.jsonl`, OpenAI-style transcripts with reasoning and tool calls), honoring `$VIBE_HOME`. Implementation verified against the upstream `mistralai/mistral-vibe` source during review. (#438, closes #427)

### Changed
- **Analytics model pricing updated** for the latest Anthropic (Fable 5, Opus 4.8, Sonnet 5) and OpenAI (GPT-5.6 family) models; OpenAI entries keep zero cache-write cost per provider billing. (#457)
- Translated READMEs list all 28 providers (they were missing the Pi/oh-my-pi rows added in 1.19.0).

### Fixed
- **Pi and oh-my-pi sessions live-refresh again** — file-change events under `~/.pi/agent/sessions` and `~/.omp/agent/sessions` were watched but never mapped to a project/session, so the UI ignored them.

## [1.19.0] - 2026-07-12

Feature release: two new providers (now 27 supported assistants), Claude Code Workflow rendering, and a cross-provider parallel-task filter.

### Added
- **Pi and oh-my-pi provider support** — sessions from `~/.pi/agent/sessions` and `~/.omp/agent/sessions`, parsed by one shared store-parameterized core. (#445, closes #359, #279)
- **Claude Code Workflow rendering** — `Workflow` tool calls now render a dedicated card (workflow name, status, run id, collapsible script and result) with the run's agent transcripts listed and navigable in the center panel; workflow sub-agents also appear in the SubAgent panel. (#449)
- **Parallel Tasks filter** — provider-neutral classification of multi-agent history (Claude task groups, Codex `spawn_agent` collaboration, Gemini CLI / Qwen Code agents, OpenCode) with a filter-toolbar toggle and a right-side navigator control. (#446)
- **Global conversation refresh** button in the header — rescans all projects, reloads the current selection when still present, and clears stale selections. (#439)

### Fixed
- **Project tree session counts match the opened session list** — `scan_projects` counts only top-level session files, excluding sidechain/subagent transcripts nested under the session directory. (#450)
- **Forked Codex sessions (`codex fork`) now list under the right project** — the first `session_meta` identifies the file; the source session's replayed meta no longer misfiles the session or re-tags its messages. (#451)
- **Font-size setting now applies to AI tool/thinking boxes and assistant markdown** — the `!important` prose override and hardcoded code-block sizes are scale-aware. (#440, #441, #443)
- **In-session search matches tool arguments** — `tool_use.input` is now indexed. (#437)
- **Vite dev server no longer crashes on Windows** trying to watch locked binaries under `src-tauri/target/`. (#442)

### Changed
- Translated READMEs (한국어, 日本語, 简体中文, 繁體中文) synced to the current English README after five stale releases.

## [1.18.0] - 2026-06-30

Feature and fix release: search/sidebar usability improvements plus a significant startup-performance fix.

### Added
- **Global search results now show which conversation each match belongs to**, so you can tell apart matches that share the same text across sessions. (#426)
- **Collapsible provider-filter panel in the sidebar**, reclaiming vertical space for the session list on narrow sidebars; the collapsed header still surfaces the active filter summary and count. (#431)

### Changed
- **Project identity prefers the verifiable on-disk folder name over a stale `cwd`** embedded in old transcripts, so projects that moved or were recorded by a subagent group correctly. Existing projects may show a corrected display name after the first scan. (#419)

### Performance
- **Startup no longer stalls for tens of seconds.** Provider scanners now run concurrently instead of sequentially, so a locked SQLite database (from a tool running alongside the viewer) no longer stacks its timeout against the others — the worst case drops from a sum of timeouts to a single overlapped wait. (#436, #434)

### Fixed
- **Exporting a subagent session now includes its messages** instead of producing an empty file. The sidechain filter is only applied to parent-session exports now. (#435, #433)
- **OpenCode global sessions are split by directory** into separate virtual projects, and sessions with an empty `directory` value now load correctly (scan and load hash the same raw value). (#432)
- **OpenCode session cache is bounded** (LRU, 10k entries) to prevent unbounded memory growth from the file watcher. (#428)
- **Cline-family truncation is char-safe** and Roo/Kilo summary labels render correctly. (#425)

## [1.17.1] - 2026-06-23

Patch release fixing conversation loading for several assistants added in 1.17.0.

### Fixed
- **Kilo Code conversations now load.** The task index is read from VS Code's `globalState` (the global `state.vscdb`, keyed by extension id) where Kilo actually stores it — previously only the on-disk index files (`state/taskHistory.json` / `tasks/_index.json`) that Kilo never writes were checked, so Kilo always showed zero sessions. (#422)
- **Roo Code projects now group by workspace.** Roo (and Kilo) name the working-directory field `workspace`, not Cline's `cwdOnTaskInitialization`, so every conversation previously collapsed into a single "unknown" project. (#422)
- **Zed tool results render as readable text** instead of raw tagged JSON. Zed stores a tool result's content as `Vec<LanguageModelToolResultContent>` (e.g. `[{"Text":"…"}]`); it is now unwrapped to its text (images become an `[image]` placeholder) rather than shown verbatim. (#423)
- **Zed is now detected on Linux and Windows.** The threads database is read from Zed's real per-OS location — lowercase `~/.local/share/zed` on Linux and `%LOCALAPPDATA%\Zed` on Windows (it was looking under `Zed` / `%APPDATA%`). macOS was already correct. (#424)
- **Zed no longer errors on older thread databases.** Project/session queries adapt to the columns actually present (`folder_paths` / `created_at` are absent on older schemas), so threads from older Zed versions load instead of failing the whole provider. (#424)

## [1.17.0] - 2026-06-22

### Added
- **Eleven new read-only providers**, expanding coverage from 14 to ~25 AI coding assistants:
  - **Continue.dev** (`~/.continue/sessions/*.json`, grouped by `workspaceDirectory`; honors `CONTINUE_GLOBAL_DIR`) and its fork **PearAI** (`~/.pearai/sessions`), sharing a parameterized Continue-family core. (#416)
  - **Kilo Code** — folded into the Cline-family reader (`kilocode.kilo-code` globalStorage; per-task files byte-identical to Cline/Roo). (#416)
  - **Goose** (`<data-dir>/goose/sessions/sessions.db`, SQLite), **Crush** (per-project `./.crush/crush.db`, discovered by scanning common code roots), and **llm** (Simon Willison's `io.datasette.llm/logs.db`, with token counts). (#416)
  - **Amazon Q Developer CLI** (`amazon-q/data.sqlite3` `conversations`), sharing `ConversationState` parsing with the Kiro CLI provider. (#417)
  - **Open Interpreter** (`~/.openinterpreter/sessions/**` — Codex-format rollouts, reusing the Codex parser; `INTERPRETER_HOME` override). (#418)
  - **Qwen Code** (`~/.qwen/projects/<cwd>/chats/*.jsonl`). (#418)
  - **Zed** (Agent Panel threads in `…/Zed/threads/threads.db` — SQLite + Zstd-compressed JSON). (#418)
  - **OpenHands** (classic `~/.openhands/sessions/<id>/events/*.json`). (#418)
  - **Trae** (per-workspace `state.vscdb` icube chat — reverse-engineered, provisional). (#418)

### Fixed
- Kiro CLI database path on Windows now resolves via `data_local_dir()` (`%LOCALAPPDATA%`) instead of the incorrect `AppData\Roaming`. (#417)

## [1.16.0] - 2026-06-21

### Added
- **GitHub Copilot providers** — read-only browsing of GitHub Copilot CLI (`~/.copilot/session-state/<id>/events.jsonl`, tool calls paired via `toolCallId`, resume via `copilot --resume=<id>`), Copilot Desktop (same on-disk format, differentiated via `workspace.yaml::client_name`), and VS Code Copilot Chat (`workspaceStorage/.../chatSessions/*.jsonl` replayed as a `kind:0` snapshot + `kind:1`/`kind:2` patch log; detects Code/Insiders/VSCodium). All three participate in WSL scanning and global search. (#415, rebase of #350)
- **Headless session export** — new `--export <session-id|/abs/path.jsonl> [--format html|json] [--output <file>]` flag renders a report and exits without launching the GUI, for SSH/CI use. HTML output is a Rust port of the in-app exporter (markdown via `comrak`); session ids resolve under `~/.claude/projects` (unambiguous prefix accepted) and the file is written atomically. (#413)
- **Most Used Skills / Most Used Subagents analytics** — tool-usage stats now break Claude `Skill` and `Agent` calls out into dedicated sections keyed by `input.skill` / `input.subagent_type`, at both project and global scope; sections are hidden when empty so non-Claude providers are unaffected. (#414)
- **One-click Full Backup** — an Archive Manager "Full Backup" card copies every session from all Claude Code projects into per-project archives in a single action (with an "Include subagent transcripts" toggle), so history survives Claude Code's automatic cleanup. (#411)

### Fixed
- The font-size setting now applies to the whole app, not just the left panel: ~256 hardcoded `text-[Npx]` classes (and the `prose-xs` markdown variant) were made reactive to the setting, so the message viewer, analytics, session board, and settings dialogs scale together. Pixel-exact at the default scale. (#412)
- Session delete now falls back to a permanent delete when the system trash is unavailable (Windows Recycle Bin disabled, network drives, locked files) instead of surfacing an opaque failure; the delete-confirmation copy reflects this across all 5 locales. (#410)
- Codex session delete removes the orphaned `threads` row left in `state_5.sqlite` by a prior native rename — best-effort, never blocking the delete. (#409)

### New Contributors
- @theontho (#350 → #415)

## [1.15.0] - 2026-06-21

### Added
- **Three new read-only providers**: **Cursor Agent** (`~/.cursor/projects/.../agent-transcripts`, distinct from the Cursor IDE source) (#304, #397), **Kimi CLI** (`~/.kimi` sessions, `kimi -r` resume) (#349), and **Kiro CLI** (SQLite-backed `kiro-cli/data.sqlite3`) (#324).
- **Codex native rename & delete**: rename writes `threads.title` in `state_5.sqlite` (the resume-picker-visible name) while the rollout transcript stays immutable; honors `CODEX_HOME` for both `sessions` and `archived_sessions`; a new in-app delete confirmation dialog replaces the OS-native prompt. (#373)

### Changed
- Codex project-list scans now mmap + memchr-scan only the `session_meta` line instead of fully parsing every rollout, and each provider scans independently so a slow provider no longer blocks fast ones from appearing. (#370)
- In-session search indexing moved to a Web Worker (FlexSearch) so indexing a large session no longer blocks the UI. (#352)
- Claude project name and the `claude --resume` working directory are now resolved from session JSONL metadata instead of the lossy storage-dir encoding. `CACHE_VERSION` bumped to 10 (one-time transparent re-scan on first launch). (#369)

### Fixed
- Removed blank gaps in the virtualized message history and stopped the first rows rendering under the sticky header, while preserving the subagent-crash (#334) and sidechain (#389) handling. (#371)
- Kimi watcher auto-refresh on macOS: canonicalize the event path before base-path matching (`/var` → `/private/var` symlink). (#407)
- Cursor scan no longer panics on multibyte/percent workspace-folder names. (#398)
- Claude native rename uses the correct event format and preserves the first user prompt on title reset. (#368)
- Improved long project-path labels in the project tree. (#354)

### Internal
- Added a frontend CI gate (tsc / eslint / vitest / i18n) on pull requests. (#406)

## [1.14.1] - 2026-06-20

### Fixed
- Global search now matches tool-result content, not just message text. (#394)
- Recognize the `/branch` custom title as a session-rename source. (#395)
- Detect and parse Gemini CLI `.jsonl` sessions. (#348)
- Show the conversation when navigating from a global-search hit. (#390)
- Project-list scrollbar now reaches the bottom (`min-h-0`). (#101)

## [1.14.0] - 2026-06-17

### Added
- **CodeBuddy Code provider** — browse CodeBuddy conversation history alongside the other assistants. (#353)
- **WebUI account login** for `--serve` mode: optional Argon2id account auth + server-side sessions + CSRF, a read-only mode, and base-path support for reverse-proxy hosting. (#384)
- Render advisor tool results instead of the unknown-type fallback. (#380, #386)

### Changed
- Role and content-type message filters now persist across session switches and app restarts. (#363)

### Fixed
- Estimate full height for subagent rows to prevent the React #185 crash when opening large subagent sessions. (#334)
- Map subagent clicks via `meta.json` `toolUseId` for multi-subagent sessions. (#288)
- Include custom Claude directories in the global stats summary. (#362)
- Accept sessions under a symlinked `~/.claude` allowlist root. (#355)
- Configure ibus/fcitx IME env on Linux startup so CJK input works in the search box. (#360)
- Stop a WebUI watcher refresh loop. (#367)
- WSL chat history no longer ignored in project list / global search for Claude-only users. (#347)
- Use the OverlayScrollbars `initialized` event instead of polling. (#351)

## [1.13.0] - 2026-05-25

### Added
- **macOS Custom Overlay Title Bar**: Draggable header with `data-tauri-drag-region`; eliminates the legacy macOS title bar so the app uses screen space more consistently. Linux/Windows behavior unchanged. (#337)
- **Session Source Filter**: Reads the top-level `entrypoint` field (`cli`, `claude-vscode`, `claude-desktop`) in Claude Code JSONL records and exposes a filter to separate sessions by where they were created. Cache version bumped to invalidate stale snapshots. (#330)
- **Codex Resume Command**: Right-click "Copy Resume Command" now supports Codex sessions and prefixes the copied command with `cd '<cwd>' && ` so paste-and-run lands in the session's original directory. SessionId is regex-validated before shell interpolation. (#302)

### Changed
- Sidebar resizable panel `maxWidth` raised from 480 → 800 to fit long project names; deep-path slug parsing delegates to the existing filesystem-check decoder. (#329)
- macOS updater falls back to a native OS-level relaunch (`open -n`) when Tauri v2's `relaunch()` throws on macOS; Windows uses PowerShell `Wait-Process` + `Start-Process` (avoids `cmd /C "start"` `%` corruption); Linux uses `setsid`. All paths use parent-PID polling instead of fixed sleeps. (#325, closes #287)

### Fixed
- **Pricing accuracy**:
  - `claude-opus-4-7` was billed at deprecated Opus 4 rates ($15/$75) via `includes()` match-order — added explicit entry at correct rates ($5/$25/$6.25/$0.50). Prevents 3× overcharge. (#335)
  - Added `gpt-5.4`/`gpt-5.5` pricing rows and refactored Codex token extraction to return `(input, output, cached)` so `non_cached_input = delta_input − delta_cached` splits the two billing tiers correctly. (#336)
- WSL settings no longer crash when partial settings omit `excludedDistros`; defaults-first spread keeps the toggle working. (#309)
- Session delete failures now surface the backend error in the toast description with the session id, so reporters can diagnose. (#310)
- WebUI mode: `get_session_subagents` registered on the Axum router; closes a Tauri↔Axum parity gap (#294). (#311)
- ForgeCode: stricter virtual-path allowlist, env-guarded `FORGE_CONFIG` tests, archive/rename dialog polish. (#312)
- Antigravity stats correctness: 7 follow-ups across stats aggregation, symlink guards on rpc-cache reads, filesystem-only brain session inclusion, refusing to guess root when marker absent, date-filtered tool usage, rpc-cache fallback for usage records, canonicalised `session_path` validation. (#313, #314, #315, #316, #317, #318, #320)
- Codex session summary picker now skips the auto-injected `<environment_context>` so the displayed summary reflects the actual first user message. (#322)
- Global stats aggregate `token_distribution.reasoning` correctly across providers. (#323)

### Internal
- Tauri 2.10.1 → 2.11.2 (+ plugin patches); JS/Rust version alignment preserved.
- `tauriConfig.test.ts` realigned for the new "empty window[0].title, productName as CFBundleName" design.
- Codex `and_then(|v| v.as_u64())` → `and_then(Value::as_u64)` for Rust 1.95 `clippy::redundant-closure-for-method-calls`.

### New Contributors
- @ypoet (#302)
- @xxmy7 (#335, #336)
- @SoraDaibu (#325)
- @ggvswild (#330)
- @mohammedi-haroune (#337)

## [1.12.0] - 2026-05-07

### Added
- **Antigravity Provider**: Sessions loaded through the standard provider pipeline with full project/session views, token stats, analytics, and global search — no separate UI mode (#291)
- **ForgeCode Provider**: SQLite-backed reader for `~/.forge/.forge.db` with multi-provider plumbing for scan, sessions, messages, search, stats, and archive (#295)
- **External Session Launching**: New `--session <uuid-or-prefix>` CLI flag (#261), with single-instance enforcement plus macOS Apple Events for re-invocation (#274), Stage B prefix resolvers and a session picker modal for ambiguous input (#270, #272)
- **Show Sub-agent Messages Toggle**: Header settings dropdown now exposes the existing `excludeSidechain` filter so users can collapse sub-agent clutter without DevTools (#299, addresses #282)
- **Symlink Following at Depth 1**: `scan_projects` follows directory symlinks one level deep with deduplication and tests (#277, #281)

### Changed
- Render context menus in a portal so they anchor precisely to the cursor (#268)
- Clamp context menus to panel bounds and close on outside scroll (#278)
- Apply custom Claude directory selection instantly without restart (#255)
- Bump session list fixed row height to fit 2-line wrapped names (#298)
- Multi-pass scroll to correct TOC click landing position (#303)
- Unified argv parser shared between desktop and `cchv-server` (#271)

### Fixed
- Resolve infinite loading and rendering issues for sub-agent sessions (#258, #264)
- Fall back to estimated cost when `costUSD` is absent in message metadata (#301)
- Boot correctly for setups without `~/.claude` (other-provider-only configurations) (#300)
- Bound graceful shutdown so `cchv-server` exits on Ctrl+C (#297)
- Preserve bubble timestamps in search results (#273)
- Dedupe token usage across split assistant turn rows (#283, #289)

### Internal
- Align `@tauri-apps/api`, `plugin-dialog`, `plugin-updater` JS packages with their Rust crates (`tauri-action` enforces version match)
- Replace `sort_by` + `Reverse` comparator with idiomatic `sort_by_key` (#275)

### New Contributors
- @BenCello (#277)
- @djdarcy (#261)
- @greenbritainclub-ux (#268)
- @isimple4 (#273)

## [1.11.0] - 2026-04-12

### Added
- **Auto-refresh Sessions**: Session list auto-refreshes when underlying files change; auto-scroll to bottom on new messages (#242)
- **Project Panel Search & Horizontal Scrollbar**: Search box plus horizontal scrollbar for long project names (#248)
- **Session Right-click Context Menu**: Copy session ID, resume command, file path; delete session; show JSONL file; native rename with search integration (#251)
- **Sub-agent Conversation History**: View sub-agent (sidechain) conversation history (#252)
- **Custom Claude Config Directories**: Support directories outside `~/.claude` for users with non-default configurations (#254)

### Fixed
- WSL scan toggle not working (#247)
- Docker proxy support and missing runtime libraries for `webui-server` mode (#243)

### New Contributors
- @freekingxx (#243)

## [1.10.0] - 2026-04-10

### Added
- **Monthly Calendar Heatmap**: Activity heatmap split into monthly calendar blocks for clearer visualization (#231)
- **Delete Session**: Move sessions to trash from context menu (#229)
- **Show JSONL File**: Open JSONL file in system file explorer from session context menu (#228)
- **Copy Path**: Copy project path from project context menu (#224)
- **Date Filter for Global Stats**: DatePickerHeader added to GlobalStatsView for date range filtering (#225)
- **Windows Portable Build**: Portable `.zip` distribution added to release artifacts alongside `.exe` installer (#232)
- **OpenCode Step Renderer**: Render OpenCode step-finish events as meaningful step cards (#223)
- **Per-tool Unified Cards**: Split UnifiedToolExecutionRenderer into dedicated cards (Bash, Read, Edit, Glob, Grep, Write, WebFetch, WebSearch, Agent)

### Fixed
- Session ID, resume command, and file path copy failures (#244)
- Codex messages shown twice due to missing deduplication (#227)
- Windows absolute path validation in revealInFinder (#230)
- Docker runtime and remote build issues (libgtk-3-0, corepack, MSRV) (#230)

## [1.6.0] - 2026-03-08

### Added
- **WebUI Server Mode**: Run as a standalone web server with `--serve` flag for remote/headless access
  - Bearer token authentication for secure access
  - SSE real-time file watcher for live session updates
  - Single-binary deployment with embedded frontend via rust-embed
  - Docker and docker-compose support
  - Homebrew formula (`cchv-server`) with auto-update CI
  - Comprehensive server guides (EN + KO)
- **Screenshot Capture**: Long screenshot with range selection, preview modal, and explorer-style multi-selection
- **Archive Management**: Create, browse, rename, delete, and export session archives
  - Name-based archive IDs (e.g., `My-Project_3f8a1b2c`) replacing UUID-only format
  - Per-session and per-subagent inline export buttons
  - Automatic legacy UUID directory migration
- **Accessibility**: Keyboard navigation, screen reader support, and readability improvements across the app
- **Mobile UI**: Comprehensive 390px viewport support with bottom tab bar and responsive layouts
- **External Links**: All links now open in the system default browser instead of WebView (#165)
- **Platform Detection**: `PlatformCapabilities` context for centralized Tauri/WebUI runtime detection

### Changed
- Split `App.tsx` into modular architecture (`AppLayout`, `useAppInitialization`, `useAppKeyboard`)
- Extract shared `Markdown` component with unified remark/rehype config
- Decompose `SessionItem` into sub-components (`SessionHeader`, `SessionMeta`, `SessionNameEditor`)
- Split `useAnalytics` hook into focused modules (`useAnalyticsAutoLoad`, `useAnalyticsComputed`, `useAnalyticsNavigation`)
- Split Vite bundle chunks to eliminate 1.28MB index warning
- Remove markdown export format from archive, keep JSON only

### Fixed
- Multi-byte string panic when slicing token preview in Rust backend
- Focus ring outlines removed from all UI components
- ANSI text rendering applied to all terminal output paths
- Consistent markdown rendering across all content renderers
- Updater UX improved with manual restart fallback state
- Capture font readiness wait with proper timeout
- Mobile renderer layout overflow and navigation dedup for 390px viewport
- 43 security review findings addressed for WebUI server mode
- SHA256 checksum verification added to install script

### Security
- WebUI server mode includes Bearer token authentication
- `rehypeSanitize` added to markdown rendering pipeline
- Archive ID validation hardened against path traversal

## [1.5.3] - 2026-02-22

### Added
- Deep linking from Token Stats view to detailed session conversation
- Brushing UI refinement with single-select brushing and translucent pixel view

### Changed
- Comprehensive type safety improvements with proper type guards for `ClaudeMessage` union type
- Extracted `toolIconUtils.ts` and refactored `toolSummaries.ts` for reduced complexity
- Memoized tool frequency calculations to prevent unnecessary re-renders

### Fixed
- React "Rule of Hooks" violation in `App.tsx`
- Production build failures caused by missing Aptabase environment variables
- Infinite loading when switching sessions from Board view via optimistic store updates

## [1.5.2] - 2026-02-21

### Added

- Update Notes in Modal: Auto-update modal now shows release name and release notes from updater metadata.
- One-click Issue Report from Update Failure: Failure state now opens the feedback modal with updater diagnostics prefilled for faster bug reporting.

### Changed

- Updater Stage UX: Download, install, and restart stages are separated and reflected in UI states for clearer progress feedback.

### Fixed

- Updater Error Mapping: Distinguishes install-stage and restart-stage failures to avoid misleading `Download failed` messages after successful payload download.
- Release Workflow Auth: Split GitHub token usage between main repository and tap repository access in updater release workflow.

## [1.0.0-beta.4] - 2025-12-21

### Added

- Global Aggregated Dashboard: View aggregated statistics across all projects in a single dashboard
- Accurate Session Time Calculation: Session duration now calculated precisely from message timestamps
- Accurate Pricing Information: Token usage cost calculation with accurate pricing model
- Linux Build Support: Added comprehensive Linux build support with cross-platform automation
- Unit Tests: Added Vitest unit tests for tauri.conf.json validation and importability
- Update Check Caching: Added update check result caching utility and force update check feature

### Changed

- Default Language: Changed default language from Korean to English for better international accessibility
- Search Performance: Optimized search performance for large JSONL files with improved indexing
- JSONL Loading Optimization: Analyzed and optimized batch size for better loading performance
- Build System: Enhanced build system with multi-package-manager support

### Fixed

- Complete i18n Coverage: Removed all hardcoded Korean text that was ignoring language settings
- Auto Language Detection: App automatically detects and displays in user's system language on first launch
- Security Patches: Applied critical security patches and code quality improvements

## [1.0.0-beta.3] - 2025-07-03

### Added
- Multi-language support: 5 languages (Korean, English, Japanese, Simplified/Traditional Chinese)
- Feedback system: Category-based feedback submission with GitHub integration
- Language selection menu: Real-time language switching in settings

### Changed
- File reading performance improvements with file size estimation
- Library consolidation: Unified syntax highlighting library
- README simplified: 46% reduction focused on core features

## [1.0.0-beta.2] - 2025-07-02

### Added
- Analytics Dashboard: Usage patterns, token usage, activity heatmap
- Auto-update system: Priority-based update notifications
- Thinking content display: Formatted Claude thinking process

### Changed
- Pagination: Fast initial loading with 100-message batches
- HeadlessUI replaced with Radix UI
- Lucide React icon library adopted

## [1.0.0-beta.1] - 2025-06-30

### Added
- Project/session browser: Hierarchical tree structure for Claude Code conversations
- Full-text search across all conversation history
- Syntax highlighting for all programming languages
- Token usage statistics: Per-project, per-session analysis and visualization
- Dark mode support: Dark, light, and system mode
- Virtual scrolling for large message lists
- Image rendering support
- Diff viewer for file changes
