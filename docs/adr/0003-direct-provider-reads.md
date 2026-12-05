# Read usage directly from providers

Headroom asks each provider for usage itself, like OpenUsage does. The herdr usage-limits mod gets most of its data through a local CLIProxyAPI server instead. Reading directly means Headroom works without a proxy running. A **Proxy Hub** is still supported, but only as one optional **Account Source**.

## Consequences

- Each provider needs its own sign-in and its own usage request. Many of these endpoints are internal and can change without notice.
- For a **Detected Account**, Headroom reads the token another tool saved but never refreshes it. Refreshing it could log that tool out.
- Spending a **Reset Credit** always asks the user to confirm first.
