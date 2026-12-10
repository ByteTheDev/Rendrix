# Accessibility checklist

Status: **no manual assistive-technology pass has been performed or recorded.** What follows is
split into two columns, and the split is the point:

- **Verified by test** — a headless test asserts the tree or the focus behaviour. These claims are
  about the *tree Rendrix builds and the keys Rendrix handles*, not about what a screen reader says.
- **Needs a human** — only a person driving Narrator, NVDA, VoiceOver or Orca on a built app can
  confirm it. Nothing in this column has been run. Do not claim screen-reader support until it has.

The tests live in `engine/crates/rendrix-runtime/tests/a11y.rs` (ARIA mapping, incremental pushes,
focus order/trap/restore), `tests/platform.rs` and `tests/regression.rs` (tree shape, AT actions).

## Verified by test

| Claim | Where |
|---|---|
| Roles come from the tag (`button`, `input[type=…]`, `select`, `textarea`, `img`, headings, tables, lists, `dialog`, `video`, `audio`, `canvas`) | `tests/platform.rs::a11y_snapshot_lists_roles_names_and_focus` |
| An explicit `role=` overrides the tag for every WAI-ARIA 1.2 role the mapping table knows | `tests/a11y.rs::aria_states_reach_the_tree` |
| Accessible name: `aria-label` → `aria-labelledby` → `<label for>` / wrapping `<label>` → `alt` → text content → `title` | `tests/regression.rs::a11y_tree_shape` |
| `aria-describedby`/`aria-description` become the node description, and the ids become real `DescribedBy` relations | `tests/a11y.rs::aria_states_reach_the_tree` |
| `aria-controls`, `aria-labelledby`, `aria-activedescendant` are exposed as node relations (dangling ids are dropped) | `tests/a11y.rs::aria_states_reach_the_tree` |
| `aria-expanded`, `aria-checked` (incl. `mixed`), `aria-pressed`, `aria-selected`, `aria-disabled`, `aria-required`, `aria-invalid`, `aria-level`, `aria-setsize`, `aria-posinset`, `aria-current`, `aria-haspopup` reach the tree | `tests/a11y.rs::aria_states_reach_the_tree` |
| `aria-live` is honoured (`off`/`polite`/`assertive`) and the live roles (`status`, `alert`, `alertdialog`) get their implicit politeness | `tests/a11y.rs::a_live_region_announces_its_text_and_an_alert_is_assertive` |
| An `<img alt="">` is decorative and is not announced | `tests/a11y.rs::an_image_without_alt_is_not_announced` |
| A repaint that changes no semantics pushes nothing; an attribute change pushes only the changed node | `tests/a11y.rs::a_repaint_that_changes_nothing_sends_nothing` |
| A removed node leaves the tree through its parent's child list; a focus move alone is pushed | `tests/a11y.rs::a_removed_node_reaches_the_tree_through_its_parent`, `::focus_change_alone_is_pushed` |
| Tab order follows document order with positive `tabindex` first; `tabindex="-1"` is programmatically focusable but not a tab stop | `tests/a11y.rs::tabindex_minus_one_is_focusable_but_not_a_tab_stop` |
| Tab and Shift+Tab are trapped inside an `aria-modal="true"` container, and opening a modal pulls focus into it | `tests/a11y.rs::tab_is_trapped_inside_a_modal_dialog`, `::focus_outside_a_new_modal_is_pulled_into_it` |
| Removing the focused element (or the dialog holding it) returns focus to the control that held it before | `tests/a11y.rs::focus_survives_removal_of_the_focused_element`, `::closing_a_dialog_returns_focus_to_its_opener` |
| The validation bubble is an assertive `alert` in the tree, its field is marked invalid, and Escape dismisses it | `tests/a11y.rs::escape_dismisses_the_validation_bubble` |
| The select popup is a `listbox` with `option` children; arrows/Home/End move `aria-activedescendant`, Enter commits, Escape closes, Tab closes and moves on | `tests/a11y.rs::the_select_popup_is_keyboard_operable`, `::the_select_popup_closes_on_escape_without_committing` |
| The date picker is a modal `dialog`, focuses the selected day, moves with the arrow keys, Enter picks and Escape closes (focus returns to the field both ways) | `tests/a11y.rs::the_date_picker_is_a_modal_dialog_driven_by_the_keyboard`, `::the_date_picker_closes_on_escape` |
| `<input type=range>` is a slider with min/max/step and Increment/Decrement/SetValue actions | `tests/session.rs` (slider node) |
| A `role="button"` element takes Enter and Space | `tests/a11y.rs::a_role_button_takes_enter_and_space` |
| One AT action (`Click`) drives the same `Session` entry points real input uses | `tests/regression.rs::a11y_tree_shape` |

## Needs a human

These are not verified by any test in this repository. Run them on a built app (`rendrix package`,
or `rendrix run` so the native bridge is active) and record the result in the log at the bottom.

Test app: `examples/app-counter` has labelled buttons but no text input or checkbox. For a full pass,
build an app with a `<label>`-associated text input, a checkbox, a `role="button"` div, a `select`
opened with `showPicker()`, an `<input type=date>`, a range, and a form whose `reportValidity()`
fails. Record which app and build was used.

### Narrator (Windows)

1. Update Windows; note the build number.
2. Start the app, then Narrator (`Win+Ctrl+Enter`).
3. `CapsLock+Right/Left`: every button, input, checkbox, listbox option and calendar day is announced
   with its label and role, in visual order.
4. Enter/Space on a focused button activates it; the state change is announced.
5. Type into the text input: characters and the final value are announced; the caret follows.
6. Toggle the checkbox: checked/unchecked is announced.
7. Open the select popup: the expanded state, the active option and the committed value are
   announced. Same for the date picker and the validation message ("alert").
8. Record: Narrator version (Settings → Accessibility → Narrator shows the Windows build), pass/fail
   per step, anything announced as "unknown" or skipped.

### NVDA (Windows)

1. Install the current NVDA release; note the version (`NVDA+N` → Help → About).
2. Start the app with NVDA running.
3. `Tab`/`Shift+Tab`: focus moves in visual order; each announces role + name; `NVDA+Tab`
   re-announces the focused control.
4. Browse mode (`NVDA+Space`): arrows walk static text and headings in reading order.
5. Open a modal dialog: Tab stays inside it, and closing it returns focus to the opener.
6. `NVDA+F1` (log viewer) on any mis-announced control; record the object properties shown.
7. Record: NVDA version, pass/fail per step.

### VoiceOver (macOS)

1. Note the macOS version; enable VoiceOver (`Cmd+F5`).
2. Start the `.app` bundle produced by `rendrix package` on macOS.
3. `VO+Right/Left`: walk the interface; every control announces role + label, in visual order.
4. `VO+Space` activates; type in the text input; toggle the checkbox; open the pickers.
5. `VO+F1` details on any control that announces incorrectly.
6. Record: macOS + VoiceOver versions, pass/fail per step. A macOS run has never been performed
   (see [RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md)).

### Orca (Linux)

1. Note the desktop and AT-SPI version; start Orca (`orca --replace`).
2. Flat review and focus tracking over every control listed above.

## Not addressed yet (known gaps)

- **Contrast and reduced motion** are not measured or announced: `prefers-reduced-motion` and
  `prefers-contrast` read `RENDRIX_REDUCED_MOTION` / `RENDRIX_CONTRAST_MORE`, not the OS preference,
  and nothing verifies contrast ratios.
- **Text geometry.** Text runs borrow the nearest element's bounds; per-line/per-word geometry that
  makes screen-reader review modes pleasant is not implemented.
- **`visibility:hidden` / `display:none` subtrees** are not pruned from the tree (only `hidden` and
  `aria-hidden="true"` are). A hidden control is still announced until it is removed.
- **`aria-owns`** (reparenting for AT) is not mapped.
- **Radio groups** are not exposed as a single `radiogroup` relation.

## Results log

| Date | Build (`rendrix --version` + git sha) | OS / version | AT / version | Steps pass/total | Notes |
|---|---|---|---|---|---|
| — | — | — | — | — | No pass recorded yet |
