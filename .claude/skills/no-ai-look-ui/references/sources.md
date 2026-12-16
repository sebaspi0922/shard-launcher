# Sources (checked 2026-12-15) and what the skill takes from each

| Source | Date | What it contributes |
|---|---|---|
| Anthropic, *Improving frontend design through Skills* — https://claude.com/resources/articles/improving-frontend-design-through-skills | Nov 2025 | Distributional convergence; the `frontend_aesthetics` block; the model jumps to another default (Space Grotesk) |
| Anthropic, `frontend-design` skill — https://github.com/anthropics/skills/tree/main/skills/frontend-design | current `main` | The 5 clusters of 2026 (cream/terracotta, near-black + accent, broadsheet, card kit, template chrome); plan → review against the average → build; one bold move; copy |
| OpenAI, *Frontend prompt instructions* (GPT-5.5) — https://developers.openai.com/api/docs/guides/frontend-prompt | 2026 | Quiet product UI; cards ≤ 8 px; no nested cards, orbs or gradient heroes; one-note palettes banned |
| OpenAI, *Designing delightful frontends with GPT-5.4* + `frontend-skill` — https://developers.openai.com/blog/designing-delightful-frontends-with-gpt-5-4 | 2026 | Mood boards/screenshots as guardrails; tokens; real content; low/medium reasoning often better; Playwright verification |
| OpenAI, *Introducing GPT-6.3 Astra* — https://openai.com/index/introducing-gpt-6-3-astra/ | 2026-12-11 | Demo prompt "Rebuild our platform…"; preferred in ~4 of 5 of 855 website comparisons vs 6.2 |
| Google, `gemini-frontend-design` skill — https://github.com/google-gemini/demolab/blob/main/skills/gemini-frontend-design/SKILL.md | current `main` | Palette from the subject's materials; no eyebrows, chips or fake numbering; ≤ 2 families, ≤ 3 body sizes; 390×844 screenshots |
| Google AI Studio, *8 ways to make vibe-coded apps look better* — https://aistudio.google.com/learn/ai-ui-design-google-ai-studio | 2026 | Prompt to extract visual language from a screenshot; "lots of chips" as the fastest vibe-coded tell |
| Railcode, *How our vibe coded website looks like a designer made it* — https://railcode.dev/blog/vibe-coded-website (HN: https://news.ycombinator.com/item?id=49901973) | ~2026-09-30 | Real case: site references, many variants, "go wild", intensity spectrum, forks, playgrounds |
| Floo, *Same landing page brief four ways* — https://floo.design/blog/claude-code-landing-page-experiment | 2026-11-26 | Designer brief > skill > bare prompt for restraint; "three moods" gave the most memorable idea; bans change the look, not the habits |
| Floo, *Does Claude Code need to see its own UI?* — https://floo.design/blog/claude-code-screenshots | 2026-11-26 | Screenshots catch cut-off text and collisions the code doesn't show |
| muz.li, *Opus 5.5 builds Muzli Picks-level websites* — https://muz.li/blog/claude-opus-5-5-for-designers/ | 2026-09-28 | Full demo briefs; the model set type specimens before choosing |
| Mowgli, *15 tells and fixes* — https://mowgli.ai/blog/why-ai-built-apps-look-the-same | 2026-10-01 (upd. 12-04) | 15 tells with causes (Tailwind/shadcn); "a prohibition list is not a direction" |
| The Fountain Institute, *7 Tells that a UI is AI-Generated* — https://pages.thefountaininstitute.com/posts/7-tells-that-a-ui-is-ai-generated | n.d. | Neon, aurora glow in dark mode, status dots |
| Lovable system prompt (leaked) — https://github.com/x1xhlol/system-prompts-and-models-of-ai-tools/blob/main/Lovable/Agent%20Prompt.txt | n.d. | Asks for `--primary-glow`, `--gradient-primary`, `--shadow-glow`, `transition: all` |
| aymu.dev, *Screenshot review loop* — https://aymu.dev/blog/screenshot-critique-fix-loop | 2026 | Critique without editing, 3 passes, turn repeated problems into rules |
| Linear, *How we redesigned the Linear UI (part II)* — https://linear.app/now/how-we-redesigned-the-linear-ui | 2024 | Theme from 3 variables in LCH; less blue in neutrals |
| VoltAgent `awesome-design-md` — https://github.com/VoltAgent/awesome-design-md | 2026 | Real surface ladders and hex values of dark sites |
| Apple HIG, Dark Mode — https://developer.apple.com/design/human-interface-guidelines/dark-mode | current | Base and elevated backgrounds |
| Material 3, color system — https://m3.material.io/styles/color/system/how-the-system-works | current | Tone-based color roles |
| Google Design, *Expressive design research* — https://design.google/library/expressive-material-design-google-research | May 2025 | 46 studies, 18,000+ participants; key elements spotted up to 4× faster |
| UX Brainy, *Dark mode color systems* — https://brainy.ink/paper/dark-mode-color-systems | 2026 | `#121212` ladder (M2), desaturate accents, off-white text |
| Vercel, *Web Interface Guidelines* — https://vercel.com/design/guidelines | current | Inputs ≥ 16 px, 44 px on mobile, `:focus-visible`, `tabular-nums` |
| Amish Gadhia (@ux.amish), *Stop telling AI to "animate it"* — https://www.instagram.com/p/Dgqj0JIllbl/ | Dec 2026 | Name the motion technique (shared element, spring, morph, stagger…); values checked against Material 3 motion, Apple HIG Motion, motion.dev and web.dev `prefers-reduced-motion` (`references/motion.md`) |
| Mobbin MCP — https://mobbin.com/mcp · Refero MCP — https://refero.design/mcp | 2026 | Real screen references for agents |

## Our A/B test (2026-12-15)
Same brief (an in-progress property inspection screen, Android, dark mode), generated with Claude Code (Opus) in
fresh sessions, judged blind by Claude and Codex with the X/Y order swapped. A first draft of this version, which
pushed "expressive" (tonal status containers, Material 3 Expressive), lost 2/2 against the previous version: tonal
chips, progress rings, a giant-number summary card and a tinted banner read as AI. After adding "remove before
adding" and the "dashboard kit" cluster, it won 3 of 4 judgments. One run per version: a signal, not proof.

Licenses: ideas adapted from unslop (https://github.com/heydamir/unslop, CC BY 4.0, © heydamir), with changes.
Official prompts are quoted verbatim with attribution; the rest is original writing.
