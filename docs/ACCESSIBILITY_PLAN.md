# Accessibility plan

## Status

**Tree and focus behaviour covered by tests; manual verification pending.** `rendrix-js` builds an
AccessKit tree from the DOM: role from tag/`role`, name from `aria-label`/`aria-labelledby`/`<label>`/
`alt`/text, and state from both the element's own attributes and ARIA —
`aria-checked`/`aria-pressed` (including `mixed`), `aria-selected`, `aria-expanded`,
`aria-disabled`, `aria-required`, `aria-invalid`, `aria-live` (plus the implicit politeness of
`status`/`alert`), `aria-level`, `aria-setsize`/`aria-posinset`, `aria-current`, `aria-haspopup` —
with `aria-labelledby`/`aria-describedby`/`aria-controls`/`aria-activedescendant` exposed as node
relations and the description text carried separately. Bounds come from layout.
`accesskit_winit` bridges it to UIA on Windows, NSAccessibility on macOS and AT-SPI on Linux, and
routes Click/Focus/Blur/SetValue/ReplaceSelectedText actions back through `Session` entry points.

Updates are incremental: the window keeps the tree it last pushed and only sends nodes whose
semantics changed (plus the focus), so a repaint that changes nothing sends nothing and an
`aria-expanded` flip sends one node. The tree is still rebuilt from the DOM on a repainted frame —
the traversal is cheap next to the platform hop, and skipping it would need per-node invalidation
inside the engine, which is not implemented.

Focus: Tab order follows document order with positive `tabindex` first, `tabindex="-1"` takes
programmatic focus but is not a tab stop, `aria-modal="true"` traps Tab/Shift+Tab and pulls focus
inside when it opens, and a structural change that removes the focused element (or the dialog
holding it) returns focus to the control that held it before. The engine-painted select popup and
date picker are keyboard operable (arrows/Home/End/Enter/Space/Escape) and carry listbox/option or
dialog/live-region semantics. Escape dismisses the validation bubble, which is an assertive `alert`
in the tree and marks its field invalid.

`matchMedia('(prefers-reduced-motion)')` and `(prefers-contrast)` read the environment variables
`RENDRIX_REDUCED_MOTION` and `RENDRIX_CONTRAST_MORE` on all native targets; real per-OS preference
queries are not implemented on any platform yet.

**No manual assistive-technology pass has been performed or recorded.** [A11Y_CHECKLIST.md](A11Y_CHECKLIST.md)
splits what a test verifies from what still needs a human with a screen reader. Do not claim
screen-reader support until that procedure has been executed and logged.

## Remaining work

1. **Manual verification.** Narrator / NVDA on Windows, VoiceOver on macOS and Orca on Linux,
   following [A11Y_CHECKLIST.md](A11Y_CHECKLIST.md). Record date, build, OS/AT versions and
   pass/fail per step.
2. **Preference parity.** Implement real per-OS reduced-motion and contrast queries on
   Windows/macOS/Linux, and push browser preferences through on the wasm target.
3. **Tree pruning.** Exclude `display:none`/`visibility:hidden` subtrees and map `aria-owns` and
   radio groups, so a hidden control is not announced and grouped radios read as one set.
4. **Text geometry.** Per-line geometry for text runs (the current nodes borrow their element's
   bounds), which is what makes review modes read a paragraph in place.
5. **Contrast.** A measured contrast check the checklist can assert instead of leaving it to a human.
