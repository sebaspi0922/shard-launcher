# Guide: Azure app, access to the Minecraft API and optional keys (2026-10-11)

Shard uses its own Microsoft Entra (Azure) application with access to `api.minecraftservices.com`. [Decision on accounts](decisiones.md#d3--accounts-without-own-server-2026-10-11).

If you already have the approved client ID for Shard, go straight to [configuring it](#configure-the-client-id-in-shard).

The client ID is not a secret (it ships inside any launcher). You can send it to me by chat or by Telegram. **No secret or password is needed** and you must not share any.

The portal menus change often: if a name does not match, look for the equivalent.

## 1. Register the app in Microsoft Entra

1. **Tenant.** Sign in at <https://entra.microsoft.com> with your Microsoft account (it can be the same one you use for Minecraft or another).
   - If you see "Entra ID → App registrations", you already have a directory: go on to step 2.
   - If it says the account has no directory or asks for a subscription, create a free Azure account at <https://azure.microsoft.com/free>. It asks for a card to verify identity, but registering apps costs nothing. Do not turn on paid services.
2. **New app.** Entra ID → App registrations → **New registration**.
   - **Name**: whatever you want, without "Roxy" (e.g. the launcher's provisional name). You will see it yourself when you accept permissions.
   - **Supported account types**: **"Personal Microsoft accounts only"**.
   - **Redirect URI**: leave it empty.
   - Click **Register**.
3. **Copy the "Application (client) ID"** from the Overview screen (a UUID). That is the value I need. The "Directory (tenant) ID" is not needed: the login uses the `consumers` tenant.
4. **Enable the public client flow** (the device code uses it): **Authentication** menu → **Advanced settings** → **Allow public client flows** = **Yes** → **Save**.
   - If a "Live SDK support" option appears, turn it on too; if it does not exist, nothing happens.
5. **(Optional, for the future)** In Authentication → **Add a platform** → **Mobile and desktop applications** → check or add `http://localhost`. This will later allow a browser login without copying codes. It is not needed to start.
6. **Do nothing else**: no "Certificates & secrets", no "API permissions". The launcher requests the `XboxLive.signin` permission at sign-in; it is not added from the list.

## 2. Request access to the Minecraft API

1. Open the Mojang/Microsoft review form: <https://aka.ms/mce-reviewappid> (related help article: <https://help.minecraft.net/hc/en-us/articles/16254801392141>).
2. Fill it in with real data. What they usually ask for: a contact email, the **Application (client) ID** from step 1.3, the app name and a description. An honest and sufficient description:
   > Minecraft: Java Edition launcher for personal, non-commercial use. It signs in with Microsoft accounts that own the game through the device code flow (tenant consumers, scope XboxLive.signin) to obtain the Minecraft token and launch the official game. It is not distributed publicly and does not store credentials outside the user's machine.
3. Submit it and keep the confirmation email if one arrives.
4. **Timeframe**: none is published. There are reports of days to weeks, and of requests that got no answer; some Microsoft forum also suggests the Xbox developer program, but that is not an official answer. Meanwhile:
   - The launcher is developed with simulated tests and tested for real up to the Xbox step (XSTS), which does not depend on the approval.
   - Games are tested with offline accounts (a single player and servers in offline mode).

### Configure the client ID in Shard

`shard settings set msa-client-id <UUID>` saves the identifier in the settings. For a temporary test, set `SHARD_MSA_CLIENT_ID` in the environment you start Shard with. The variable takes priority over the saved setting. [Validation from the app](plan.md#next-step-2026-11-20).

**Errors you may see afterwards:**
- `403 Invalid app registration` in `login_with_xbox`: the app is not approved yet.
- XErr `2148916233`: the account has no Xbox profile (it is created by signing in once at xbox.com).
- XErr `2148916238`: minor's account that must belong to a Microsoft family (this happens more with your own apps than with the official launcher).

## 3. (Optional) Discord Rich Presence

1. <https://discord.com/developers/applications> → **New Application** with the name you want to appear as "Playing …".
2. Copy the **Application ID** (public) and send it to me.
3. Under **Rich Presence → Art Assets** upload your own images (e.g. `launcher`, `minecraft`); do not use Roxy's art.

## 4. (Optional) CurseForge API key

1. <https://console.curseforge.com> → sign in → request an API key for a personal project (it also goes through review).
2. This key **is** secret: do not paste it in the chat. The launcher will ask for it in Settings (or with `shard settings set-curseforge-key`) and will store it in the keyring.

Without a key, the launcher works with Modrinth only.
