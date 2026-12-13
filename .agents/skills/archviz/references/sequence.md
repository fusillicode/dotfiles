# Sequence markup

```html
<div class="sequence" style="--actors: 2">
  <div class="participants"><b class="participant">Client</b><b class="participant">API</b></div>
  <div class="timeline">
    <div class="exchange" style="--columns: 1 / 3; --span: 2">
      <div class="message call"><span class="message-label">Submit</span><span class="arrow" aria-hidden="true"></span></div>
    </div>
  </div>
</div>
```

- Set actor count. Order exchanges by time. Span both endpoints. Self-calls use `.exchange.self` spanning one lane.
- Use `.message` for async, `.call` for sync, `.reply` for responses. Add `.reverse` for leftward arrows.
- For payloads use disclosure controls and `details.message`. Set `--start` to the leftmost payload lane.
- Label uncertain semantics. Show execution bars only for known intervals. Guard each alt, opt or loop outside the lane grid.
