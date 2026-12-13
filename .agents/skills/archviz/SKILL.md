---
name: archviz
description: Create standalone HTML sequence diagrams with expandable payloads and optional comparisons.
---

Verify material claims. Label uncertainty and examples.

1. Read [sequence](references/sequence.md) and, for comparisons, [diffs](references/diffs.md). Read only needed [sample](references/sequence.fragment.html) lines (controls 4–14, payload 21–58, variants 64–89).
2. Generate escaped `title` and inner `main` only. Match `h1` to title (ticket if known, subject and focus). Link multiple scenarios.
3. For new files only, set `t` to the resolved [template](assets/template.html) path. Pipe this block to `agg arty` without reading CSS or scripts into context:

```sh
{
  sed '/^  <title>/,$d' "$t"
  printf '  <title>%s</title>\n' "$title"
  sed -n '/^  <style>$/,/^  <main>$/p' "$t"
  cat <<'HTML'
<!-- Replace with main content -->
HTML
  sed -n '/^  <\/main>$/,$p' "$t"
}
```

- Escape source text. Preserve JSON line breaks. Use fragment links internally and `target="_blank" rel="noopener"` externally.
- On reruns, edit the existing file directly by default. Preserve unrelated content and option defaults.
- Check diagrams and controls. Parse JSON locally after excluding `<del>` elements. Link the file and report gaps or errors without dumping payloads.
