# Headroom

A desktop tray app that shows how much of each AI subscription's usage is left, and when each limit resets.

## Language

**Provider**:
A company or product that sells a metered AI subscription, such as Anthropic (Claude) or OpenAI (ChatGPT/Codex).
_Avoid_: Service, vendor, platform

**Account**:
One login with a **Provider**. A **Provider** can have several **Accounts**.
_Avoid_: Profile, user, credential

**Subscription**:
The paid plan that an **Account** is on, such as Claude Max or ChatGPT Plus.
_Avoid_: Sub, plan, tier

**Usage Window**:
A limit that a **Provider** puts on an **Account** over a span of time, such as a 5-hour or weekly limit. It shows how much has been used and has a **Window Reset**.
_Avoid_: Quota, rate limit, bucket

**Window Reset**:
The moment a **Usage Window** fills back up. The **Provider** reports it.
_Avoid_: Refresh, rollover

**Pinned Account**:
An **Account** the user chose to show in the tray item's text (up to 3, in the order pinned). With none pinned, the tray shows the tightest **Usage Window** across all shown **Accounts**.
_Avoid_: Favourite, starred account, pinned provider

**Reset Credit**:
A credit that a **Provider** gives an **Account**, banked or paid for, which can be spent to force an early **Window Reset**.
_Avoid_: Boost, top-up, refill

**Priority**:
The popup tab that lists only the **Usage Windows** that need the user, in sections: Pinned, Running Out, Use It or Lose It, All Clear, Needs Attention, Used Up.
_Avoid_: Urgent view, alerts tab

**Unified Account**:
Several **Accounts** of one **Provider** (Claude or Codex) shown as one card, when the user turns Unify Accounts on for that **Provider**. Spending a **Reset Credit** still targets one named **Account**.
_Avoid_: Merged account, combined account

**Privacy Mode**:
A setting that hides **Account** names and e-mails while the screen is shared or recorded.
_Avoid_: Streamer mode, incognito

**Account Source**:
Where an **Account**'s login comes from: signed in inside Headroom, detected from this machine, or read through a **Proxy Hub**.
_Avoid_: Auth method, connector

**Proxy Hub**:
A CLIProxyAPI server that holds logins for several **Accounts** and can answer usage requests for them.
_Avoid_: Proxy, cliproxy, gateway

**Usage Feed**:
A read-only, local copy of Headroom's current usage data that other tools on the same machine can read.
_Avoid_: API, export, bridge

**Detected Account**:
An **Account** that Headroom found from an existing login on this machine, not one the user added.
_Avoid_: Auto account, local account
