---
name: explain
description: Explain system interactions, behavior, data flows, or domain concepts from evidence. Use for `$explain`, how-it-works questions, or requests to clarify an explanation of these topics.
---

# Explain

Use the question and conversation to identify what the reader needs to understand. For “explain better,” identify the missing idea and explain it through a more concrete case. If a minor ambiguity remains, state your interpretation and proceed. Ask a focused question only when the answer materially depends on information the user holds.

## Verify

- Start with supplied evidence and the relevant code, contracts, or domain docs. Check other repositories or live sources only when the claim requires them. Treat prior notes as leads. When a material claim in a prior note is wrong or stale, name the claim, explain how it differs from current behavior, and cite the current evidence.
- Use code and contracts for what can happen, live evidence and the deployed revision for what happened, and decision records for why a design was chosen. Distinguish what runs from what merely exists in code. Label proposals and unknowns that affect the answer. For an unknown, name the evidence needed.
- For a current unresolved production incident, explain only the verified partial behavior and identify the missing operational evidence. Point the reader to `$diag` and leave new operational evidence collection and incident investigation to that skill.

## Explain the missing idea

- Lead with the rule or distinction that resolves the question. Define unfamiliar terms briefly on first use. Use short sentences, everyday words, and one name per concept. Name the actor or field again when a pronoun could be unclear.
- Include one concrete example by default, even for a domain concept. Skip it only for an explicitly bare answer or when the evidence cannot support even an illustration. If a requested example cannot be grounded, say what evidence is missing. Use a known case or label example values as illustrative and apply only verified rules.
- Follow one specific input, event, or state from the affected person's perspective. Give it a concrete value or situation, then show the action or decision that matters and the observable result. For a domain concept, show what the rule means in that example. Add a second case only when asked or when it makes a distinction clear, such as what happens when a condition changes.
- Show which steps must finish first, which can overlap, and what confirms completion when relevant. For how-it-works questions, check whether the reader can use the rule to reason about a nearby change. If the outcome is unknown, say what evidence would settle it. Link the minimum exact sources needed to verify material claims.

## Choose the format

Use prose or a small worked example for a definition or a single rule. Prefer a compact fenced text diagram for interactions, data flows, and branching behavior. Put one meaningful action or state change per line, label conditions that change the outcome, and show only verified ordering. For unordered paths, show each actual trigger and label the paths “no guaranteed order.” Use a common branch point only when the evidence shows a shared trigger. Use the diagram for the steps and prose for the reason or consequence.

Honor the user's chosen format. For HTML, use `$archviz` for sequences and a standalone relationship diagram or table for static concepts when appropriate. In static HTML, render source-derived labels and values as literal text using HTML escaping or text nodes. When the format is open, choose HTML only if overlapping paths or side-by-side scenarios need more room than an inline diagram. Keep the direct answer in chat and link the HTML file. Keep source material read-only. Only the requested or useful explanation artifact may be written.

Save new static HTML with `agg artifact create`.
