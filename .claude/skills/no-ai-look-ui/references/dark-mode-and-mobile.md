# Dark mode and mobile apps

## Why dark UIs read as AI
- **Near-black + one bright accent + monospace labels + hairlines** is one of the 2026 model-default clusters
  (Anthropic's `frontend-design` skill lists "tinted near-black (#0B0B0B, #111) standing in for black; a monospace
  face for small data labels"). Mowgli calls it "Near-black with one neon accent".
- **Aurora glow** (radial gradient behind content), multi-color neon and decorative status dots (The Fountain Institute).
- **Dominant slate/blue-grey**: OpenAI's frontend prompt asks to limit "dark blue/slate" and one-hue palettes.
- Dark made by inverting light: accents that work on white "vibrate" on near-black.

## How good products do it
| Product | What it does | Source |
|---|---|---|
| Linear | Generates the whole theme from **3 variables** (base, accent, contrast) in LCH; reduced how much blue goes into neutrals for a "more neutral and timeless" look; raised text contrast | linear.app/now/how-we-redesigned-the-linear-ui |
| Linear (site) | Canvas `#010102`, surfaces `#0f1011 → #141516 → #18191a → #191a1b`, lines `#23252a`, text `#f7f8f8`/`#8a8f98`, accent `#5e6ad2` only on brand, focus and a few CTAs | VoltAgent/awesome-design-md (linear.app) |
| Raycast (site) | Ladder `#07080a → #0d0d0d → #101111`, lines `#242728`, 6–10 px radii, strong color only in category illustrations; white CTA | VoltAgent/awesome-design-md (raycast) |
| Apple (iOS/macOS) | Two background sets: **base** (dimmer, recedes) and **elevated** (brighter, for what sits on top: sheets, popovers). Prefer system colors | Apple HIG, Dark Mode |
| Material (Android) | Depth through surface **tone**, not shadow: `#121212` base with white overlaid at 5/9/12/16 % for card/app bar/menu/dialog (M2); M3 generates 26 color roles from one source color | m3.material.io color system |

## Recipe (contrast computed)
1. **Background**: near-black (not `#000` in layered apps). Tinting it slightly toward the brand hue
   (OKLCH L 0.15–0.19, C 0.008–0.014) adds character; a neutral `#121212`–`#161616` also works for work UIs
   (no judge flagged it in our A/B). What gives it away is pairing it with neon, glow and monospace.
2. **A 3–4 step surface ladder** (+0.04 L each). Higher layers are lighter. Separate with surface before borders;
   borders only where needed, shadows almost never in dark.
3. **Text**: primary ~0.93–0.95 L (not pure white), secondary ~0.75, tertiary ≥ 4.5:1 on the surface it sits on.
   Three roles, not ten greys.
4. **Recalibrated accent**: same hue, more lightness and less chroma than in light mode so it doesn't vibrate.
   Use it with meaning (primary action, selection, what needs attention), not on borders or decorative fills.
5. **Status color without containers**: a real state (damage, missing) goes in the sentence, with color on the
   word or a small mark, always with text. In our A/B, the version with tonal chips, progress rings and a tinted
   banner was the one two blind judges called "AI-made".
6. `color-scheme: dark`, `meta theme-color` equal to the background; on Android, status and navigation bars match.

Example with a warm amber accent, computed from OKLCH with WCAG contrast:

```css
:root {
  --bg: #130f0a;        /* oklch(0.17 0.012 70) */
  --surface-1: #1c1712; /* 0.21 */
  --surface-2: #25211c; /* 0.25, sheets and menus */
  --line: #37322c;
  --text: #efebe4;      /* 16.1:1 on --bg */
  --text-2: #b2ada6;    /* 8.6:1 */
  --text-3: #908b84;    /* 5.7:1 on --bg, 4.7:1 on --surface-2 */
  --accent: #f9ae24;    /* 10.1:1 on --bg; text on it #1a1408 (9.7:1) */
}
```
A recipe, not a universal palette: the hue comes from each product's brand or subject.

## Mobile apps (Android / iOS)
- **Material 3 Expressive** (Google, May 2025; 46 studies, 18,000+ participants): in expressive versions people
  spotted key elements **up to 4× faster**; the example is a larger Send button near the thumb with its own color.
  Takeaway: on mobile, **the primary action** is large, low and colored. That does not license filling the screen
  with tonal containers, chips and rings: expressiveness goes into one thing.
- Use system components (navigation bar, FAB/extended button, bottom sheets, real filter chips) before inventing
  cards. In Compose: `MaterialTheme` with your own scheme, not the default purple.
- Targets ≥ 48 dp (Android) / 44 pt (iOS). Primary action in the thumb zone.
- Real photos of the object (the camera is content, not decoration): fixed-ratio thumbnails so nothing jumps.
- Field-work states: offline, uploading photos, saved locally, sync error.
- Real screen references: Mobbin and Refero (see `references.md`), filtered by pattern (inventory, checklist,
  inspection, long form, camera).
