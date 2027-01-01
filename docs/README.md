# Engineering documentation

These documents follow the `dev` branch. The latest release is **0.17.0**, and the [v0.17.0 documentation tree](https://github.com/jscott3201/rusty-bacnet/tree/v0.17.0/docs) is the copy that matches it. A `dev` checkout may hold later changes while its version still reads 0.17.0, so record the source revision when using these APIs. The [website](https://jscott3201.github.io/rusty-bacnet/) gives a shorter task-oriented path for the release: its `start/` pages install and make a first read, and its `integrate/` guides lead to these contracts.

## Start with your question

| Question | Canonical document |
|---|---|
| Which crates, owners and packet paths compose the stack? | [Architecture](architecture.md) |
| What is the exact Rust API or feature boundary? | [Rust API](rust-api.md); [encoding into caller-owned storage](encoding-sinks.md) |
| How do I configure and close a Python owner? | [Python API](python-api.md) |
| Which CLI arguments does the current checkout accept? | [CLI reference](CLI.md) |
| How does an AI agent host use the stack, and what may it do? | [MCP server](mcp.md); [design](design/mcp.md) |
| Should I use a shared endpoint or a standalone owner? | [Endpoint roles and scope](rust-api.md#bacnet-endpoint) |
| Is a Network Port registered, or is its number passively learned? | [Registration and local Number controls](rust-api.md#registered-bip-network-port) |
| What does the stack support? | [What's supported](https://jscott3201.github.io/rusty-bacnet/project/support/#whats-supported), on the website's support page |
| Which checks are required before merge? | [CI and merge evidence](ci.md) |

## Policy and resource contracts

- [Server authorization policy](mutation-policy.md) (mutations, LifeSafetyOperation, Audit receipt, SC principals), [Device Communication Control](dcc-policy.md) and [time synchronization](time-sync-policy.md).
- [Completed local access authorization](local-access-authorization.md) documents terminal event publication, diagnostic-only outcomes and cancellation boundaries.
- [Request admission](request-admission.md), [ReadPropertyMultiple budgets](rpm-budget.md), [ReadRange budgets](read-range-budget.md) and [full-server segmentation timing](server-segmentation.md).
- [AtomicReadFile](atomic-read-file-budget.md), [AtomicWriteFile](atomic-write-file-budget.md), [alarm summary](alarm-summary-budget.md), [enrollment summary](enrollment-summary-budget.md) and [event information](event-information-budget.md) response budgets.
- [Target Audit Reporters](target-audit-reporters.md), [Device Audit recipient](device-audit-recipient.md), [delayed target Audit](delayed-target-audit.md) and [Audit Log forwarding](audit-log-forwarding.md).
- [MS/TP qualification](mstp-qualification.md) separates simulator evidence from serial hardware acceptance.
- Offline BACnet/SC credential checks: the [`bacnet sc-check` guide](sc-check.md) and [local credential inspection](sc-offline-inspection.md) from Rust and Python.
- BACnet/SC key exchange: the dated [post-quantum implementation note](sc-post-quantum.md), with the standards, drafts and library versions it follows and what is not done yet.

## Design

- [Terminal UI](design/tui.md): the `bacnet` TUI's architecture, screens, safety model and test strategy.
- [MCP server](design/mcp.md): the `bacnet-ops` and `bacnet-tool` core, the `bacnet-mcp` tool surface, its safety model and phases (#2064).
- [`bacnet-objects` without std](design/objects-no-std.md): the `alloc` build for bare-metal targets with an allocator, what it drops and why (#1615).
- [Device core](design/device-core.md) (approved): a sans-IO request core that serves an `ObjectDatabase` for firmware and the hosted server, its API, error map, PR plan and size budget (#2178).
- [Events, alarms and faults in the device core](design/device-core-events.md): how the core evaluates and reports them (#2303).
- [Appending to a log's storage](design/log-append-persistence.md): the image slots and journal the logs keep their records in (#2921).
- [One node](design/node-facade.md): the `Node` and `NodeBuilder` that replaced the endpoint sessions (#2617).
- [Request settings](design/request-settings.md): one set of settings for a client's requests.
- [BACnet/SC Network Port](design/sc-network-port.md): the port's rows, its certificates and the changes a peer can make (#2852).
- [Rules for sans-IO cores](design/sans-io-cores.md): what every I/O-free core follows (time, effects, storage, errors, counters, crate shape) and the CI each new one adds (#2995).
- [Website audit for 0.15.0](design/website-audit-0.15.md): page inventory, sample verification, and the task sitemap and PR plan the maintainer approved for the 0.15 site.
- [Conformance and support reporting](design/conformance-reporting.md): how the website shows support: capability tables generated from the code and a sample PICS (#1496).

## Website and engineering docs

The website explains tasks and summarizes what is supported; these references define the engineering contracts. Keep related updates together without duplicating full API tables. Examples and source inspection establish their stated scope, not hardware interoperability or certification.

## Source, issues and contribution

Source, releases and issues are on [GitHub](https://github.com/jscott3201/rusty-bacnet). Report issues on [GitHub](https://github.com/jscott3201/rusty-bacnet/issues) with a revision, transport, platform and sanitized reproduction.

The [website maintenance guide](../website/README.md) covers Astro content, exports and local browser checks. Website validation, Rust runtime evidence, installed Python tests and publication are separate operations.
