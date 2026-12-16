# Copy-paste prompts

Prompts marked "official" or "published" are quoted from their source (see `sources.md`); the rest are templates
built from those sources. Fill in the `[brackets]`.

## 1. Designer's brief (template; what worked best in Floo's test)
In Floo's test (Opus 5.5, Nov 2026) a ~250-word brief produced the shortest, most restrained page (10 colors
against 88 for the bare prompt) and the only one without an invented testimonial.
```text
Build [what] for [product], [what it does] for [whom].
The person's main task on this screen: [one sentence].
Tone: [2-3 concrete words from the subject]. Mood: [one physical scene: place, time, material].
Colors with jobs: [background], [surface], [text], [secondary text], [accent: what it is for].
Type: [heading family] for [role]; [text family] for [role].
The main area / hero shows: [the real object, the figure, the interaction].
Sections or screens, in order: [closed list]. Don't add others.
Don't: [3-4 concrete things, e.g. invented testimonials, eyebrows, gradients].
Data: use only [real data]; if something is missing, leave the gap instead of inventing it.
When done, open it in a browser at 390 px and 1440 px, critique what you see and fix it.
```

## 2. Three moods, drop the first instinct (from Floo's guide, run C)
```text
Before designing, write three moods for this product taken from a real physical scene in its world (place,
materials, time of day, trade). Note what your first instinct was and whether any product in the category would
use it; if so, drop it. Pick one, explain why in a comment at the top of the file, and derive palette and type
from that scene.
```

## 3. Plan, then review against the average (paraphrased from Anthropic's official `frontend-design` skill)
```text
Work in two passes. First a plan: 4-6 named colors with hex, typefaces and their roles, a one-sentence layout
concept and an ASCII wireframe, and the principles that make this page unique.
Review the plan against the brief: if any part is what you'd do for any similar page, change it and say what you
changed and why. Only then write the code. Spend your boldness in one place.
```

## 4. `frontend_aesthetics` block (official, Anthropic, ~400 tokens)
```text
<frontend_aesthetics>
You tend to converge toward generic, "on distribution" outputs. In frontend design, this creates what users call the "AI slop" aesthetic. Avoid this: make creative, distinctive frontends that surprise and delight.

Focus on:
- Typography: Choose fonts that are beautiful, unique, and interesting. Avoid generic fonts like Arial and Inter; opt instead for distinctive choices that elevate the frontend's aesthetics.
- Color & Theme: Commit to a cohesive aesthetic. Use CSS variables for consistency. Dominant colors with sharp accents outperform timid, evenly-distributed palettes. Draw from IDE themes and cultural aesthetics for inspiration.
- Motion: Use animations for effects and micro-interactions. Prioritize CSS-only solutions for HTML. Use Motion library for React when available. Focus on high-impact moments: one well-orchestrated page load with staggered reveals (animation-delay) creates more delight than scattered micro-interactions.
- Backgrounds: Create atmosphere and depth rather than defaulting to solid colors. Layer CSS gradients, use geometric patterns, or add contextual effects that match the overall aesthetic.

Avoid generic AI-generated aesthetics:
- Overused font families (Inter, Roboto, Arial, system fonts)
- Clichéd color schemes (particularly purple gradients on white backgrounds)
- Predictable layouts and component patterns
- Cookie-cutter design that lacks context-specific character

Interpret creatively and make unexpected choices that feel genuinely designed for the context. Vary between light and dark themes, different fonts, different aesthetics. You still tend to converge on common choices (Space Grotesk, for example) across generations. Avoid this: it is critical that you think outside the box!
</frontend_aesthetics>
```
Note: it dates from 2025. Anthropic's current skill already lists as new clichés what this block pushed
(atmospheric backgrounds, cream/serif, near-black with an accent). Use it for expressive landings, not product UI.

## 5. Hard rules for landings (official, OpenAI GPT-5.4 guide; excerpt)
```text
- One composition: The first viewport must read as one composition, not a dashboard (unless it's a dashboard).
- Brand test: If the first viewport could belong to another brand after removing the nav, the branding is too weak.
- Hero budget: brand, one headline, one short supporting sentence, one CTA group, and one dominant image.
- Cards: Default: no cards. If removing a border, shadow, background, or radius does not hurt interaction or understanding, it should not be a card.
- One job per section. Real visual anchor: imagery should show the product, place, atmosphere, or context.
- Reduce clutter: Avoid pill clusters, stat strips, icon rows, boxed promos.
- Color & Look: Choose a clear visual direction; define CSS variables; avoid purple-on-white defaults. No purple bias or dark mode bias.
```
And before building (OpenAI's `frontend-skill`): a "visual thesis" (one sentence of mood, material and energy),
a "content plan" (hero, support, detail, final CTA) and an "interaction thesis" (2-3 motion ideas).

## 6. Product UI (official, OpenAI GPT-5.5 frontend prompt; excerpt)
```text
SaaS, CRM, and other operational tools should feel quiet, utilitarian, and work-focused rather than illustrative
or editorial: avoid oversized hero sections, decorative card-heavy layouts, and marketing-style composition, and
instead prioritize dense but organized information, restrained visual styling, predictable navigation, and
interfaces built for scanning, comparison, and repeated action.
Use segmented controls for modes, toggles for binary settings, sliders/steppers for numeric values, menus for
option sets, tabs for views. Cards are kept at 8px border radius or less. Do not put UI cards inside other cards.
Do not use visible, in-app text to describe the application's features or how to use it.
Avoid one-note palettes: purple/purple-blue gradients, beige/cream/sand/tan, dark blue/slate, brown/orange/espresso.
```

## 7. Extract the visual language of a screenshot (official, Google AI Studio)
```text
Analyze this website screenshot and describe its visual design system in 5-6 concise sentences. Return your
answer as a prompt that I can directly put into an AI coding tool like AI Studio. Include specific details on
its color palette (with hex approximations), typography hierarchy, card border treatments, spacing density, and
overall aesthetic mood (e.g., editorial minimalist, dark glassmorphism, or neo-brutalist).
```

## 8. Variants and intensity spectrum (Railcode's process)
```text
Take this idea: [seed]. Make [4-6] versions in separate files, from minimal to outlandish in intensity. Follow
these guidelines for half of them: [guidelines]; go wild with the other half. Put them in an index page with a
screenshot and the prompt that produced each one.
```
To fine-tune: "Build an in-page playground with controls for [accent color, background, heading font, size] and
show the result live."

## 9. Screenshot critique without editing (published, aymu.dev)
```text
Read [mobile.png] and [desktop.png].
Critique the page for [structure and hierarchy only | type and spacing | AI tells]. Ignore [the rest] for now.
For each problem, give: the section, what you see in the screenshot, which rule it breaks,
and the smallest fix. List at most 8 problems, worst first.
Do not change any files yet.
```

## 10. A whole new look (official GPT-6.3 Astra demo line; context added by The AI Leverage)
```text
Rebuild our platform. Give us a completely new look.
It's [what it is, for whom]. Keep every feature: [list].
Make it feel [2-3 concrete traits: theme, one accent, big numbers].
Build it as a working web app with realistic sample data, make it fully responsive, then open it and fix anything that looks off.
```
Short edits afterwards: OpenAI showed 4-word edits ("make this claymation").

## 11. A long demo brief (published, muz.li with Opus 5.5: "Lenn")
A model of what a brief that produces award-level work looks like: concrete subject, mood, "the one memorable
thing", sections, motion rules and a quality bar.
```text
Build a one-page website for Lenn, a two-person sea salt harvest on the salt marshes of Guérande, in Brittany.
Visitors are chefs and food lovers who might order a tin or come and visit.
Mood: quiet, tidal, tactile. Grey Atlantic light, not beach kitsch. Pick distinctive type, one or two families.
The one memorable thing: the hero is water. A real-time WebGL water surface fills the screen and ripples where the
cursor moves, with the Lenn wordmark under the surface, refracting. As you scroll, the tide drains away and salt
crystals appear on the clay.
After that: how the salt is raked by hand (a short scroll-driven story in three moments), the three salts and
what to cook with each, visiting the marsh, and ordering.
Motion: one orchestrated page load, then scroll-linked scenes with GSAP ScrollTrigger and Lenis. No fade-up on
every section. Respect prefers-reduced-motion. It must work on a phone. Quality bar: a site we would feature on
Muzli Picks. Single HTML file, libraries from a CDN.
```
