# Frame loop and input

A `Session` is one running window: engine, JavaScript runtime and input state. It is platform independent.
The window driver (winit) and the headless driver both feed it the same calls, so headless tests exercise
the real input path.

## One frame

1. **Input.** `pointer_move`, `pointer_down`, `key_down`, `wheel`, `text_commit`, touch, gamepad, `resize`.
2. **Events.** The session hit-tests against the previous frame's geometry and dispatches DOM events with
   capture, target and bubble phases. Default actions (focus, click activation, label and form submit, caret
   placement, drag selection, Tab traversal, text editing, scrolling) run only if no handler called
   `preventDefault()`.
3. **Tasks.** Due timers, completed fetches and microtasks run, then `requestAnimationFrame` callbacks.
4. **Engine update.** `Engine::update(now)`:
   * rebuilds stylesheet rules if `<style>`, `<link>` or the media context changed;
   * restyles only dirty subtrees;
   * starts and samples transitions and keyframe animations;
   * stops here if nothing visible changed;
   * on paint-only changes, patches the affected boxes and reuses the previous layout solution;
   * otherwise patches the box tree and runs incremental layout;
   * repeats (at most 8 passes) if `@container` sizes changed;
   * paints a display list and, in the same traversal, the hit-test list.
5. **After layout.** Observers that depend on geometry are fed, and worker messages are pumped (at most 16
   per frame).
6. **Render.** The renderer turns the display list into GPU instances and draws it.

An idle app does no work: with no timer, animation or pending change there is no frame.

## Limits that protect the loop

* A single JavaScript task is interrupted after 5 seconds and reported as an error.
* JavaScript memory is capped at 1 GiB, with a 2 MiB stack.
* WebSocket and Worker delivery is capped at 16 messages per frame; the rest waits for the next one.

## Input details

* A finger that travels more than 10 CSS px becomes a pan; a still touch held 500 ms fires `contextmenu`.
* `:focus-visible` follows the input method: keyboard and programmatic focus show it, pointer focus does not.
* Scrollbars are overlay indicators and cannot be dragged.
