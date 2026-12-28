# Scribe on ruix

Follow the [ruix app contract](https://callam-graham.github.io/ruix/building-apps.html).
Target a native unprivileged container with host networking, a private runtime
directory for the Unix socket, ruix-proxy for ingress and a separate SurrealDB
service. Declare exact outbound hosts with SCRIBE_HOSTS and configure the
database and password file as documented in README.md. Allow two Tokio workers
plus the main thread, DNS and blocking tasks. No WASM component or browser is
required. Packaging belongs in the ruix channel.

Keep builds small and tests offline. Use the disk-backed TMPDIR and two Cargo
jobs from README.md. Commit Cargo.lock. Prefer small representative fixtures
for commonly visited sites. Verify preservation of relevant passages alongside
token counts. Never put private snapshots or credentials in fixtures.
