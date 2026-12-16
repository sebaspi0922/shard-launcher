# Motion vocabulary for prompting an AI

Don't write "animate it": name the technique. Adapted from Amish Gadhia's post (@ux.amish, *Stop telling AI to
"animate it"*, Dec 2026, https://www.instagram.com/p/Dgqj0JIllbl/), with the numbers checked against Material 3,
Apple HIG, Motion and web.dev (links below). The durations are Material-style starting points to test, not
accessibility requirements; Motion documents one implementation, and native toolkits (Slint, Flutter, Compose,
SwiftUI) apply the same ideas with their own animation APIs.

Every motion request: **trigger → object → change → end state**. If the motion clarifies nothing, leave it out.

| Technique | Use it for | Starting values |
|---|---|---|
| Enter / exit | Something local appears or leaves | Enter 200 ms decelerating; exit 150 ms accelerating. Never block interaction |
| Shared element | The same object moving between views | Stable ID on both sides, ~300 ms, same path back |
| Layout | Neighbours reflow after an insert, remove or resize | ~200 ms; move boxes, don't scale text |
| Morph | Same control, new state (button → spinner → check) | ~150 ms. The real event drives it; never fake success |
| Spring | Releasing a gesture (drag, flick, sheet) | No fixed duration. In Motion try mass 1, stiffness 400, damping 40; 28 if a bounce fits |
| Stagger | Presenting a group for the first time | 40 ms between starts, 120 ms max total delay; only on first presentation |
| Rolling numbers | Summary figures that change | ~150 ms; summaries only, never numbers the user is typing or capturing |

## Reduced motion
- Respect the system setting, including changes while the page or app is open.
- Under reduced motion: no travel, zoom, line drawing, bounce, rolling digits or cascades. Show the end state
  at once or with a fade ≤ 100 ms.
- Keep focus, text and progress feedback; reduced motion is not "no feedback".
- Never depend on an animation finishing to complete an action.

## Example prompt
> When the user taps "Add to list" (trigger), the new row (object) enters from 8 px below with a 200 ms
> decelerating fade (change) and the rows below shift down with a 200 ms layout animation (end state: row in
> place, focus on its name field). With reduced motion, show the row immediately.

## Sources
- Material 3, applying easing and duration — https://m3.material.io/styles/motion/easing-and-duration/applying-easing-duration
- Material 3, motion tokens — https://m3.material.io/styles/motion/easing-and-duration/tokens-specs
- Apple HIG, Motion — https://developer.apple.com/design/human-interface-guidelines/motion
- Motion: transitions and springs — https://motion.dev/docs/react-transitions · stagger — https://motion.dev/docs/stagger ·
  layout and shared elements — https://motion.dev/docs/react-layout-animations · exit — https://motion.dev/docs/react-animate-presence ·
  accessibility — https://motion.dev/docs/react-accessibility
- web.dev, `prefers-reduced-motion` — https://web.dev/articles/prefers-reduced-motion
