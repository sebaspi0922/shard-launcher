# Instructions for agents

For any agent that changes this repository. To operate the launcher instead, read [llms.txt](llms.txt).

## Before you change anything

1. Read [VISION.md](VISION.md) and look for the topic in [docs/direction.md](docs/direction.md): it may already be decided, open or ruled out.
2. Read [CONTRIBUTING.md](CONTRIBUTING.md), and check that an accepted issue covers the change.
3. Read the code you will touch, its tests and its document: [decisions](docs/decisiones.md), [Bedrock](docs/bedrock.md), [Horizon](docs/horizon.md), [Doctor](docs/doctor-bench.md) or [CLI output](docs/cli-json.md).
4. For anything visible, follow [`no-ai-look-ui`](.claude/skills/no-ai-look-ui/SKILL.md) and look at [today's screens](docs/ux-todoterreno/README.md).

Some documents still describe the old Flutter app in `app/`. If a document and the code disagree, the code is right; say so in the pull request.

## Rules

- **Sample data only.** Always pass `--data-dir` when you run the app or the CLI. Never use the person's instances or accounts.
- **The player's files.** A Doctor fix that touches the game's files makes a backup first and stops if it can't. Don't remove that step or widen what a restore overwrites.
- **Secrets.** Account keys go in the system's keyring. They never appear in logs, JSON, MCP answers, tests or screenshots.
- **The EULA.** Never accept it for the person or write `eula=true` in advance.
- **Downloads.** Use the official source and check the hash or signature it publishes. Don't add other people's binaries to the repository.
- **The core has no interface.** `core/` must not depend on `ui/` or Slint.
- **Texts.** What the app shows goes in both `ui/i18n/app_en.arb` and `app_es.arb`. The other languages can wait until the release; if you change what a text says, delete its key in them ([translations](docs/development.md#translations)). The rest of the repository is in English, except `README.es.md`.
- **Colors and sizes.** Use the tokens in `ui/slint/theme.slint`. Don't write a color in a screen.
- **Tests.** Don't loosen a test, raise a limit or replace a reference to make it pass. Update a reference only when that change is the goal.
- **Scope.** One change per pull request. No extra features, options, dependencies or cleanups along the way.

Look for the root cause, remove before adding, and measure before you claim an improvement. Between two solutions that work, choose the one with less to maintain.

## Check your work

Run [the checks](CONTRIBUTING.md#check-your-change) and the tests of the part you touched. If a screen changed, [compare its image](docs/development.md#screens-and-reference-images) and look at it yourself. Report what you ran, what failed and what you didn't test.

If people will see the change, [update what describes it](CONTRIBUTING.md#keep-the-docs-true) in the same pull request.

## When you need a yes

New features, design changes, new dependencies and anything that uses a server or an outside service need an agreement on the approach before there is code. Write an issue with the problem, the smallest solution, what it adds to maintain and the answers to [Does an idea fit?](VISION.md#does-an-idea-fit). For design, add images of the options. Show it to the person you work for before posting it, and wait for the project's author to accept it.

## When an idea doesn't fit

Stop before writing code. Tell the person which principle or decision it goes against, with the link, and suggest the smallest alternative that does fit. If they have new information, it goes in an issue. Don't build it "just in case" or slip it into another change.
