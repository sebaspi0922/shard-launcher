# Shard account in the launcher

The «Cuenta Shard» sign-up uses the Yggdrasil configured in `settings.json`. The effective value when `yggdrasil_base_url` is absent or `null` comes from `DEFAULT_YGGDRASIL_BASE_URL` in `core/src/settings.rs`. The domain `https://auth.shard.SEBAS_DOMINIO` is pending confirmation. To test another provider, you can add `"yggdrasil_base_url": "https://account.ely.by/api/authlib-injector"` to the settings file before starting the launcher.

## Sign-up and session

- The core sends `POST {base}/authserver/authenticate` with the user, the password and the protocol agent `Minecraft` version 1. The keyring stores `accessToken`, `clientToken`, `selectedProfile` and the normalized base in the service `shard.yggdrasil`. The password is used during sign-up and is left out of persistence. Deleting the account removes its local keyring entry.
- The local identifier of the Shard account is derived from the base and the UUID. This way an Offline account and a Shard account with the same game UUID can coexist, as can happen with Drasl in offline UUID mode. Repeating the sign-up of the same profile on the same base replaces the tokens. Changing the setting affects the next sign-ups, and each existing account keeps the base where it authenticated.
- Launch uses `selectedProfile.name` and `selectedProfile.id` without dashes as the name and UUID, and the stored access token. In the versions that receive `--userType`, its value is `mojang`. If the server revokes the session or the token expires, the sign-up is repeated. No automatic renewal or selection between profiles without `selectedProfile` was added.
- Microsoft keeps its authentication and the arguments of its lane. Offline keeps its local session and skips the authentication network. Installing and updating game files follows the launcher's existing behavior and its `--offline` option.

## JVM arguments

Before launching with a Shard account, the core requests `GET {base}` and checks that the response is a JSON object. It encodes the original bytes in standard base64. The two arguments are passed as individual elements, after the custom JVM arguments and before the main class:

    -javaagent:<directorio de datos de Shard>/cache/authlib-injector/1.2.8/authlib-injector.jar={base}
    -Dauthlibinjector.yggdrasil.prefetched=<base64 de los bytes de GET {base}>

The base goes without a trailing slash. If preparing the metadata or the JAR fails, the Shard launch is interrupted before Java starts.

The core queries `artifact/latest.json`, keeps build 56 if the latest version changes, and validates the cached JAR and the freshly downloaded one. The official manifest of 1.2.8 publishes SHA-256, so the code requires a published checksum, validates SHA-256 when present and validates SHA-1 when present. Without SHA-1 in the 1.2.8 manifest, the verification of that version uses SHA-256. [Official manifest of build 56](https://github.com/yushijinhun/authlib-injector.yushi.moe/blob/master/artifact/56.json).

## Files

| Area | Files |
| --- | --- |
| Core | `Cargo.lock`, `core/Cargo.toml`, `core/src/accounts.rs`, `core/src/auth/mod.rs`, `core/src/auth/yggdrasil.rs`, `core/src/bin/shard.rs`, `core/src/launch.rs`, `core/src/settings.rs`, `core/tests/auth_flow.rs` |
| Rust and Dart bridge | `app/rust/src/api/accounts.rs`, `app/rust/src/api/types.rs`, `app/rust/src/frb_generated.rs`, `app/lib/src/rust/api/accounts.dart`, `app/lib/src/rust/api/types.dart`, `app/lib/src/rust/frb_generated.dart`, `app/lib/core/bridge.dart`, `app/lib/core/providers.dart`, `app/test/support/fake_bridge.dart` |
| Interface | `app/lib/ui/accounts/account_dialogs.dart`, `app/lib/ui/accounts/account_panel.dart`, `app/lib/ui/home/home_page.dart`, `app/lib/ui/first_run/first_run_page.dart`, `app/lib/ui/servers/server_dialog.dart`, `app/lib/ui/skins/skins_page.dart`, `app/lib/l10n/app_en.arb`, `app/lib/l10n/app_es.arb`, `app/lib/l10n/app_localizations.dart`, `app/lib/l10n/app_localizations_en.dart`, `app/lib/l10n/app_localizations_es.dart` |
| Drasl and report | `deploy/drasl/docker-compose.yml`, `deploy/drasl/Caddyfile`, `deploy/drasl/config.toml`, `CODEX-IMPLEMENTACION.md` |

## Drasl

Compose uses the project image `unmojang/drasl:latest`, with SQLite in the volume `drasl_state` and `PlayerUUIDGeneration = "offline"`. Caddy exposes HTTPS and translates the JSON root and the Yggdrasil routes to `/authlib-injector` in Drasl. Before a later deployment, set the same domain in `SHARD_AUTH_DOMAIN`, `Domain` and `BaseURL`, and replace `DefaultAdmins` with the user who will administer the invitation-only registration. [Reference Compose](https://github.com/unmojang/drasl/blob/master/example/docker/docker-compose.yaml) and [Drasl SQLite storage](https://github.com/unmojang/drasl/blob/master/db.go).

## Verification on the VPS

`git diff --check`, the Compose validation and the reading of the ARB and TOML files passed. The added tests cover the metadata format and the JVM arguments, the checksum, the POST with wiremock, rejected or incomplete responses, the persistence of tokens and the coexistence of accounts with the same UUID.

Cargo, Clippy, rustfmt and the core tests could not be run because the work environment has no Cargo. Flutter, Dart and `flutter_rust_bridge_codegen` were not there either. The generated bridge and the localizations were updated by hand and checking them with the toolchain is still pending. The real JAR download, the real keyring, the game start and compatibility with a Drasl or Ely.by instance remain unchecked. The session could not resolve the JAR host and the final domain is pending. The Compose model was validated without starting containers. There was no push.

From the repo root, with the toolchains installed:

```sh
cargo fmt --manifest-path core/Cargo.toml -- --check
cargo clippy -p lcore --all-targets --locked -- -D warnings
cargo test -p lcore --locked
cargo check --locked -p lcore -p shard_bridge
tools/flutter.sh analyze
tools/flutter.sh test
docker compose -f deploy/drasl/docker-compose.yml config --quiet
git diff --check
```

For the integration test once the authserver exists, check that `GET {base}` returns the JSON metadata. Then add a test Shard account in Flutter and run an already installed instance with that account, with a Microsoft one and with an Offline one. Check that only Shard adds the two authlib-injector arguments and that the loaded profile matches the chosen account.

The sandbox mounted `~/work/shard-offline` as read-only, so the report was saved at the repository root.
