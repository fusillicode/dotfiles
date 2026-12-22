# Publish a reviewed set

Assume one publisher per set. Resume from its index. After insertions preview only new or changed items and links. Keep existing mappings.

1. Confirm the destination, capabilities and existing items. Before the first publication preview, check the set reference across the destination. If another set owns it, append the first free suffix (`_002`, `_003`, …) and save the reference in the index. On retry or resume reconcile using the saved reference. Stop if ownership is unclear.
   In the remote preview replace local links with remote URLs or plain decision and slice IDs. Exclude private context. Preserve dependencies in text and use native links where supported.
2. Preview exact writes in blocker order. Record destination, preview and explicit approval in the index immediately before writing. Renew approval for changes. If later writes need remote IDs, approve separate batches.
3. Recheck each target before writing. Include stable set and ticket references. Verify exactly one remote match per local ID by reading back destination, content and dependencies. Save mappings and progress after each success.
4. On failure or uncertainty stop. Reconcile by remote ID or unique set and ticket reference before retrying. Skip verified writes. Ask if identity or creation remains uncertain.

If publication is unavailable, keep local tickets usable. Never update external items automatically after reopening.
