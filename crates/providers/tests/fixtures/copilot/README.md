# Copilot fixtures

- `individual-education-live.json`: a live `api.github.com/copilot_internal/user` answer recorded on
  2026-12-05 from the owner's Copilot login (free educational quota, plan `individual`). The login, id,
  tracking id and endpoint hosts are replaced; every quota field is as received.
- `pro-partial.json`: a paid plan with part of its credits used (shape from OpenUsage's mapper tests).
- `free-limited.json`: a Copilot Free plan that reports `limited_user_quotas` / `monthly_quotas`.

Expected values sit in `tests/copilot_differential.rs`, worked out by hand from each body.
