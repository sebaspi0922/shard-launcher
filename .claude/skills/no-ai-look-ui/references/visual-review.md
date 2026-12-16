# Visual review with screenshots

Why: in Floo's test (Nov 2026), reading the code was enough for the structural bug, but only the agents that
looked at screenshots avoided cut-off names ("Maya Rey…") and labels jammed against counts ("Unassigned5").
OpenAI's and Google's guides ask for the same: desktop and 390×844 screenshots before finishing.

## Capture
Any machine with Chromium or Playwright:
```sh
chrome --headless=new --hide-scrollbars --force-device-scale-factor=2 \
  --window-size=390,844 --screenshot=mobile.png file:///path/page.html
npx playwright screenshot --viewport-size "1440,900" --full-page http://localhost:4321 desktop.png
```
Also capture: the page scrolled (not just the first screen), dark and light, and states (empty, error, loading).

## Three passes (critique first, no edits)
Critique prompt in `prompts.md`. Each pass: at most 8 problems, worst first, then fix, then re-capture.
1. **Structure**: what is it and what do I do, in 3 s? One visible primary action. Nothing badly stacked on mobile, nothing cut.
2. **Type and spacing**: clear scale, headings closer to their content than to the previous block, rhythm in multiples of 4.
3. **AI tells**: the clusters table in SKILL.md, plus the "swap the product name" test.

## Craft checklist (each point has a source)
- Figures with `tabular-nums` and one format (Gemini demolab skill; Vercel guidelines).
- Inputs ≥ 16 px on mobile web, otherwise iOS Safari zooms (Vercel guidelines).
- Targets ≥ 44 px on mobile; visible focus with `:focus-visible` (Vercel; Apple HIG).
- No UI text < 13 px above the fold (Gemini demolab skill).
- Card radius ≤ 8 px unless the design system says otherwise (OpenAI frontend prompt). Nested radius = outer − padding.
- No `transition: all`; animate transform, opacity or clip-path (Gemini demolab skill).
- Text measure ≤ 65–80 characters (Gemini; Anthropic).
- Sentence case for labels and buttons; no tracked ALL-CAPS labels (Anthropic; Gemini).
- Nothing overlaps or overflows its container at any width (OpenAI).
- Stable dimensions for boards, lists and counter buttons so nothing jumps while loading (OpenAI).
- Monospace only for code: a slashed zero in addresses or dates read as "technical and out of place" to both
  judges in our A/B.

## When sources disagree
- Tracking: OpenAI says 0 always; Google allows −0.02 to −0.05em on large display type. Use 0 below 16 px; for big
  headings decide on the screenshot.
- Backgrounds: OpenAI's GPT-5.4 guide asked for "atmosphere" (gradients, patterns); the GPT-5.5 prompt bans orbs
  and gradient heroes. Atmosphere only if it comes from the subject (a photo, a material texture), never a generic gradient.
