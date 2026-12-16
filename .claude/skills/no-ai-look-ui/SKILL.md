---
name: no-ai-look-ui
description: Use whenever you create or polish a web page, UI, mobile app screen, landing, dashboard, form or visual component (HTML/CSS, React, Tailwind, Compose) so it does not look AI-generated. Brief and art direction from the subject, real references, variants, screenshot critique loop, the current "model default" clusters and a final checklist.
license: MIT
---

# UI without the AI look

With no direction, a model returns the average of what it has seen ("distributional convergence", Anthropic).
**Banning clichés is not enough**: the model jumps to the next one. First it was Inter + a violet gradient; in
2026 it is cream + serif + terracotta, and near-black + one accent + monospace labels + hairlines. Published tests
show that character comes from **a brief with positive direction, real references, exploring variants and looking
at screenshots**. And what keeps the "AI kit" away is still **removing**: in our own A/B test, the more
"expressive" version (chips, progress rings, a summary card) was the one judged AI-made. You need both.
Sources and tests: `references/sources.md`.

New UI: steps 1–6. Existing UI: "Review mode". Dark screens or mobile apps: `references/dark-mode-and-mobile.md`.
Copy-paste prompts: `references/prompts.md`. Motion vocabulary: `references/motion.md`.

## 1. Brief (written, before opening the editor)
- **Concrete subject, audience and main task** in one sentence. If the request doesn't say, propose one.
- **Surface type.** Product (operate, monitor, configure) or persuasion (landing, portfolio). Product UI has no
  hero, no brochure lines and no decorative cards: it opens straight into the work, dense but organized.
  Heroes belong to persuasion surfaces only.
- **Real content**: which data, names, states and text it really shows. List the sections or screens; anything
  not on the list is not added. No invented testimonials, customer logos or numbers.
- **What rules**: if there is a brand, `DESIGN.md`, tokens or components in the repo, read and respect them.
  The brief's own words always win.

## 2. Real references (5 minutes; don't skip it for anything new)
- Collect 3–5 screenshots of real products or sites that already solved **the same problem** (same screen,
  industry or tone). Where to look, by product type: `references/references.md`.
- Take **one** concrete decision from each (how it groups, how it uses color, how big the main thing is).
  Mix several sources; never clone a brand.
- To turn a reference into words, use the "extract visual language" prompt in `references/prompts.md`.

## 3. Art direction (before code)
1. **Three moods taken from the subject's physical world** (materials, place, time of day, trade). Write down
   your first instinct and drop it if any product in the category would land there (tech teal, artisanal cream, gamer neon).
2. **Token plan**: 4–6 named colors with roles, 1–2 families with roles, a type scale with one big jump, radii,
   spacing and one motion idea. Layout as ASCII or one sentence, with alignment.
3. **One memorable thing** specific to this product (the photo of the real object, an interaction, a typographic
   move). Everything else stays quiet: spend boldness in one place. In product UI the memorable thing is usually
   how the content itself reads, not a new widget: "big number + small label + stats" is exactly the default
   treatment Anthropic asks to avoid.
4. **Test against the average**: "would I land here for any similar request?" If yes, change that part and say
   what you changed. Check the "Model defaults" table below.

## 4. Explore before choosing (anything new or not yet approved)
- 3 variants in separate files: **conservative** (close to what exists), **best reading of the brief**,
  **divergent** (more risk). Or an intensity spectrum of one idea, from minimal to outlandish.
- They must differ in composition, type and use of color, not only hue. Screenshots side by side; the owner picks.
- Keep the versions (`v1`, `v2`…): a piece of a discarded variant can be rescued later.
- To tune color or type, an in-page "playground" with controls beats asking for changes one by one.

## 5. Build
- **Remove before adding.** Every box, chip, icon, border, label and color must earn its place; if deleting it
  loses no information, it goes. Hierarchy through size, weight, space and order, not containers. Don't swap one
  ornament for another (glass for chips, shadows for rings). In product UI this matters more than being "expressive".
- Tokens first (`:root`/`@theme`, or the toolkit theme). No loose hex values or stock palette classes.
- Type chosen for the subject. Avoid Inter/Roboto/Arial/system-ui "just because" and the reflex replacements
  (Space Grotesk, Geist, Fraunces). Two families max; figures with `tabular-nums`, not a third monospace face.
- With shadcn, Tailwind or Lovable, **replace** the theme instead of extending it: their stock values (indigo,
  `shadow-sm`, `rounded-xl` and, in Lovable's system prompt, `--primary-glow`, `--gradient-primary`,
  `--shadow-glow`, `transition: all`) are where several tells come from.
- Cards only for repeated or tappable items. Sections as bands or flat layout; never a card inside a card.
- Complete states: loading, empty, error, success, offline. Visible focus, targets ≥ 44 px (48 dp on Android),
  AA contrast in both modes, inputs ≥ 16 px on mobile web.
- Motion: one orchestrated entrance or none; everything else answers an action (open, confirm, drag). Explicit
  properties (never `transition: all`), 140–240 ms, respect `prefers-reduced-motion`. Ask for each animation by
  name (enter/exit, shared element, layout, morph, spring, stagger, rolling numbers); vocabulary and values in
  `references/motion.md`.

## 6. Look (mandatory): screenshot → critique → fix
Reading the code finds structural bugs; **screenshots find the rest** (cut-off text, collisions, overflow,
hierarchy). Procedure, commands and craft checklist: `references/visual-review.md`.
1. Screenshot at 390 px and 1440 px (or the real device size), light and dark if both exist.
2. **Critique without editing**: at most 8 problems, worst first, each with what you see and the rule it breaks.
3. Fix that list and screenshot again. Three passes: structure → type and spacing → AI tells.
4. If a problem comes back twice, write it down as a project rule (`AGENTS.md`/`DESIGN.md`).

## Model defaults (don't use them unless the brief asks)
| Cluster | What it looks like | Instead |
|---|---|---|
| SaaS 2023-25 | Inter, violet/indigo gradient, centered hero + 3 icon cards, stats strip, glass, blobs | Palette and type from the subject; the real product as the lead; one real number or none |
| Card kit | Everything in identical cards, same radius and soft shadow, icon in a colored square | Flat layout, one lead piece, space or lines to group |
| Template chrome | UPPERCASE eyebrow, "New" pill above the H1, `01/02/03` on non-sequences, "A · B · C", → on every button, "LIVE" dot | Start with the heading; metadata in a sentence; number only real steps |
| Editorial cream (2026) | ~`#F4F1EA` background, high-contrast serif, one italic or colored word, terracotta accent ~`#D97757` | Only if the subject calls for it |
| "Tech" dark (2026) | Near-black + acid or neon accent, labels and codes in monospace, hairlines everywhere, glow or aurora behind | Surface ladder, accent with meaning and no glow, mono only for code; tinting neutrals toward the brand is optional |
| Dashboard kit (in apps) | Summary card with a giant number + mini chart + dot legend; status chips or pills ("Damage", "Next", "New"); progress rings; tinted alert banner; label/value metadata columns; the same figure repeated 3 times | The list or the content leads. State in the sentence, color only on the word ("Missing: stove knob, burner 3"). Each figure once |
| Brochure copy | "Supercharge", "Unlock", "seamless", "Welcome back", invented numbers and testimonials | What it does, for whom, with real data; if the data is missing, remove it |
| Template motion | Fade-up on every section, hover-lift on every card, `transition-all` | One entrance or none; motion that answers actions |

These are not absolute bans: any of them is fine if the subject justifies it and the plan says so.

## Copy inside the UI
- Concrete verbs on buttons ("Save report", not "Submit"); the confirmation reuses the verb ("Report saved").
- In product UI, headings say what the area is ("Pending rooms"), not slogans.
- Errors say what happened and how to fix it, without apologizing. Empty states invite the next action.
- Sentence case, no exclamation marks or emojis, no em-dash habit or "It's not X. It's Y." sentences.

## Review mode (existing UI)
1. Screenshot before touching anything (step 6.1).
2. Critique without editing against the defaults table, the brief and `references/visual-review.md`.
   - Many tells: the problem is almost always composition or direction. Do steps 1–3 for that screen instead of
     recoloring: new colors on a template layout don't fix it.
   - Few, and there is a real brand: fix only what you detected. None: say so and stop.
3. Fix in this order: composition → spacing → color → copy and real content → type → details → motion.
4. Screenshot after and compare with the list. Short report: before/after and what changed.
Keep features, real content and section order.

## Final checklist (on the screenshot, not the code)
- [ ] Is it clear in 3 seconds what matters and what to do?
- [ ] If I swap the product name, would the screen fit another product? If yes, direction is missing.
- [ ] Is there exactly one memorable thing, with everything else quiet?
- [ ] Does it fall into a cluster from the table without the brief asking for it?
- [ ] Real content, with no invented numbers, logos, testimonials, names or feature promises?
- [ ] Does each figure appear once? Do frequent actions have text, not just an icon?
- [ ] States covered; visible focus; ≥ 44 px; AA in light and dark; no overflow at 360 px; nothing cut off.
- [ ] Did you look at a screenshot after the last change?

Includes ideas adapted from unslop (github.com/heydamir/unslop), CC BY 4.0, © heydamir; with changes.
Sources and license notes in `references/sources.md`.
