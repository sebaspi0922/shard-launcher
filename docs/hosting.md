# Hosting and domain (plan for H5, 2026-10-12)

Full research: `target/agents/hosting/informe.md` (not versioned). Prices in USD, checked on 2026-10-11.

## Domain

`shard.com` has been registered since 1995 and is not for sale; we would have to make an offer with no reference price. `shard.gg`, `shard.app`, `getshard.com` and `shardmc.com` are also taken.

Available:

| Domain | Cloudflare (1st year / renewal) | Note |
|---|---|---|
| shardlauncher.com | 10.46 / 10.46 | The most recognizable. |
| shardlauncher.app | 8.20 / 14.20 | HTTPS only (HSTS preload). |
| shardlauncher.dev | 8.20 / 12.20 | HTTPS only. |
| shardlauncher.net | 11.86 / 11.86 | |

Cloudflare Registrar sells at cost and does not support `.gg` (at Porkbun, 51.80 a year).

## Proposed architecture (Cloudflare, except downloads)

| Service | Product | Cost |
|---|---|---|
| Web | Worker with static assets (repo `shard-web`) | 0 |
| Downloads and the updater's `latest.json` | GitHub Releases, outside Cloudflare (D8) | 0 |
| API (`api.`): friends, presence, shared instances, closing reports | Worker + D1 + R2 + one Durable Object per room | 0 (free plan) or 5 USD/month |
| LAN over the internet | Prototype: TCP tunnel over WebSocket in a Durable Object. Alternative: e4mc-style relay on a VPS (~6 EUR/month) | 0 to 6 EUR/month |

- **Identity without our own passwords:** the launcher does `join` on the Mojang sessionserver with a `serverId` given by the API. The API checks `hasJoined` and issues its own token. The API never receives the Minecraft token. The verification must be cached, because Mojang limits requests per IP and Workers share IPs.
- **Ruled out for LAN:**
  - Spectrum: arbitrary TCP only on Enterprise.
  - Cloudflare TURN: it does not do TCP.
  - Tunnel + `cloudflared`: it forces installing it at each end.
- **Updates (D8):** `latest.json` is an asset of each GitHub release, with version, URL, SHA-256 and a minisign signature per package. The launcher reads it from `releases/latest/download/latest.json` and verifies the signature with the built-in public key. `release.yml` publishes it when a `v*` tag is pushed; there is no bucket and no manual upload.

## Steps

1. Choose the domain and buy it at Cloudflare (needs the user's account and payment).
2. Publish the web (repo `shard-web`, Astro) with `wrangler`.
3. Downloads and updates on GitHub Releases (D8): done. The minisign key is in the `MINISIGN_KEY` secret.
4. Updater in the app with signature verification: done (D8).
5. API with identity through `hasJoined`; then friends and presence.
6. LAN prototype on Durable Objects; measure with 3-4 players.
7. Record the decision in `docs/decisiones.md` before starting H5.
