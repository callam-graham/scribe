# Scribe

A Rust reader for agents working with public documentation and articles. Scribe
fetches UTF-8 HTML, Markdown or text without running JavaScript. It can also
convert saved HTML offline. No model, browser or database is required to read.

## Quick start

```sh
mkdir -p target/tmp
export TMPDIR="$PWD/target/tmp" CARGO_BUILD_JOBS=2
cargo build --locked
cargo test --locked --offline
export PATH="$PWD/target/debug:$PATH"
scribe convert tests/fixtures/docs.html --base https://example.org/docs/
scribe read https://doc.rust-lang.org/book/ch01-01-installation.html --outline
scribe read https://doc.rust-lang.org/book/ch01-01-installation.html --section 2
scribe read https://doc.rust-lang.org/book/ch01-01-installation.html \
  --query rustup --max-tokens 80 --json
```

Pipe HTML into `scribe convert -`. Use `--selector 'main .content'` to choose
the first matching element after boilerplate removal. The Rust library exposes
`extract`, `render` and `tokens`. To repeat the fixture measurement run
`cargo test --offline focus -- --nocapture`.

- Section IDs count Markdown ATX headings in document order. Section 0 is
  introductory text before the first heading. IDs may change after a refresh.
- Query mode ranks matching blocks with BM25 using up to 32 distinct terms
  from the first 32 query words. Selected blocks return in document order.
  No matching words or no complete block that fits can yield empty output.
- Budgets apply to the returned Markdown string in cl100k_base tokens. JSON
  metadata, tool envelopes and the CLI trailing newline are outside the budget.
  Other tokenizers differ. Compact mode removes repeated blocks within a section.
- Input is capped at 2 MiB after decompression. Links resolve against the
  document base. Treat all page text and links as untrusted input.

## Shared reads and site tuning

Optional SurrealDB 3 storage uses HTTP RPC with a database-level EDITOR user.
Provision the namespace, database and user all named `scribe` following the
[ruix app manual](https://callam-graham.github.io/ruix/building-apps.html).
Use a dedicated secret file. No root credentials are needed by Scribe.

```sh
export SCRIBE_DB=http://127.0.0.1:8000
export SCRIBE_PASSWORD_FILE=/run/secrets/scribe/db
scribe sites
scribe tune docs.example.org 'main .manual'
scribe tune docs.example.org
scribe search rustup
scribe diff https://doc.rust-lang.org/book/ch01-01-installation.html
```

Agents sharing a database contribute to the same top 100 host report.
Reads include cache hits. Failed requests and thin extractions (warnings or
under 150 bytes) are counted separately. Crawls don't inflate popularity.
Use these signals to pick a busy host, inspect representative pages and add
a small regression fixture before setting a rule. Omit the selector to clear
it. A rule change bypasses earlier cached output. A selector that matches
nothing reports an error. Rules apply to the requested hostname. There is
no network snooping or automatic rule generation.

Site counters contain no prompts. The separate snapshot table retains the
latest eligible page per URL, including Markdown, links and source URL.
Treat it as private. Query-string URLs and responses marked private,
no-store or no-cache skip snapshot writes. Reads reuse snapshots for 15
minutes unless given --refresh. Expiration doesn't delete stored pages.
Search scans saved Markdown for a substring. Diff compares the previous
snapshot to a live fetch and advances the snapshot on eligible writes.
Database errors during reads are logged and subsequent requests retry.

## Agent interfaces

```sh
export SCRIBE_HOSTS=doc.rust-lang.org,docs.rs
scribe serve --listen 127.0.0.1:8787
# Alternatively use --listen unix:/run/scribe/http.sock
```

```sh
curl http://127.0.0.1:8787/v2/scrape -H 'Content-Type: application/json' \
  -d '{"url":"https://doc.rust-lang.org/book/ch01-01-installation.html","query":"rustup","max_tokens":80}'
```

The HTTP endpoint implements a Markdown-only subset of the Firecrawl response
shape. HTTP requires an exact, comma-separated host allowlist including
redirect destinations. Two active requests are allowed, with HTTP 429 on
overflow. Use a trusted authenticated proxy for network agents. The service
has no built-in authentication. For MCP stdio, launch `scribe mcp` and use
the `read` tool with the same fields. Set SCRIBE_HOSTS for MCP to limit scope.
The CLI and MCP otherwise permit public domains on standard HTTP(S) ports.

## Bounded crawling

```sh
scribe crawl https://doc.rust-lang.org/book/ --depth 1 --limit 5 > book.jsonl
```

Checks robots.txt, follows same-origin links breadth-first, skips redirects,
waits one second per page and tracks up to 1,000 URLs. The limit counts
attempts. Each successful page yields one JSON line. Use a canonical start URL.

## Scope

This first release targets common static content. No browser, PDF/OCR,
scheduled monitoring, sitemap discovery or semantic index is included.
Future rendering work should evaluate Ladybird. Keep browser automation optional.
