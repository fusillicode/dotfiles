# Comparisons

- Compare each unchecked-by-default option independently against the named baseline. Follow [example](sequence.fragment.html) controls. Match checkbox order and lettered slugs in panels.
- Put `.payload-current` before `.option-panel` panes. Keep full JSON envelopes and nesting. Omit absent payloads. Label partial examples.
- Mark structural differences with `.diff-added`, `.diff-changed` and `<del class="diff-removed">`. Include obsolete commas inside `<del>`. Ignore object key order. Compare arrays by index. Treat moves and renames as removal plus addition.
- Gate option panels, exchanges and frame operands with `data-options` (space-separated keys, any selected). Use `.option-guard` for labels. Give fully gated frames the union of operand keys.
- Keep baseline messages visible. Mark added and removed interactions separately. Leave shared arrows unchanged for payload-only differences.
