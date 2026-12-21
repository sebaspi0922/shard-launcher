# Shard's UI, December 2026

Every screen of the app as it is on `main` at `b319251`, after the design pass of December
2026 (#472, #473, #475 and #501). Each one comes from the windowless test harness with
the sample data, at 1280 × 800 and scale 1, so they show what the parity tests check:

```sh
PARIDAD_OUT=out PARIDAD_SCENES=all cargo test -p shard-ui --locked --test paridad
```

The names end in `_es` or `_en` for the UI language. To see a screen at another window
size or system scale, use `tools/capturas-adaptable.sh` (see `docs/capturas/1c/`).
What Shard does and does not do yet for Horizon players is in
[horizon-parity.md](horizon-parity.md).

## First run

**Welcome: language and what Shard offers** (`first_run_welcome_es`)

![Welcome: language and what Shard offers](screens/first_run_welcome_es.webp)

**Import: instances found in other launchers** (`first_run_import_es`)

![Import: instances found in other launchers](screens/first_run_import_es.webp)

**Account: Microsoft or offline (English UI)** (`first_run_account_en`)

![Account: Microsoft or offline (English UI)](screens/first_run_account_en.webp)

**Done: what was set up** (`first_run_done_es`)

![Done: what was set up](screens/first_run_done_es.webp)

## Home

**Home with the last instance played** (`home_es`)

![Home with the last instance played](screens/home_es.webp)

**No instances yet (English UI)** (`home_empty_en`)

![No instances yet (English UI)](screens/home_empty_en.webp)

**Installing the game, with progress** (`home_downloading_es`)

![Installing the game, with progress](screens/home_downloading_es.webp)

**The game failed to start** (`home_error_es`)

![The game failed to start](screens/home_error_es.webp)

**Crash notice that opens the Doctor** (`crash_banner_es`)

![Crash notice that opens the Doctor](screens/crash_banner_es.webp)

**A new Shard version is available** (`update_banner_es`)

![A new Shard version is available](screens/update_banner_es.webp)

**Background style: Graphite** (`home_style_graphite_es`)

![Background style: Graphite](screens/home_style_graphite_es.webp)

**Background style: sebaspi** (`home_style_sebaspi_es`)

![Background style: sebaspi](screens/home_style_sebaspi_es.webp)

**Background style: Landscape** (`home_style_landscape_es`)

![Background style: Landscape](screens/home_style_landscape_es.webp)

**Background style: Aurora** (`home_style_aurora_es`)

![Background style: Aurora](screens/home_style_aurora_es.webp)

**Home with the background image turned off** (`web_home_graphite_es`)

![Home with the background image turned off](screens/web_home_graphite_es.webp)

## Instances

**Grid** (`instances_grid_es`)

![Grid](screens/instances_grid_es.webp)

**List (English UI)** (`instances_list_en`)

![List (English UI)](screens/instances_list_en.webp)

**Search** (`instances_search_es`)

![Search](screens/instances_search_es.webp)

**Search with no results** (`instances_noresults_es`)

![Search with no results](screens/instances_noresults_es.webp)

**No instances** (`instances_empty_es`)

![No instances](screens/instances_empty_es.webp)

**New instance** (`create_instance_es`)

![New instance](screens/create_instance_es.webp)

**Instance menu** (`instance_menu_es`)

![Instance menu](screens/instance_menu_es.webp)

**Trash (English UI)** (`trash_en`)

![Trash (English UI)](screens/trash_en.webp)

## Instance detail

**Content: mods, packs and shaders** (`instance_content_es`)

![Content: mods, packs and shaders](screens/instance_content_es.webp)

**Worlds** (`instance_worlds_es`)

![Worlds](screens/instance_worlds_es.webp)

**Screenshots** (`instance_screenshots_es`)

![Screenshots](screens/instance_screenshots_es.webp)

**Backups** (`instance_backups_es`)

![Backups](screens/instance_backups_es.webp)

**Restoring a backup** (`backup_restore_es`)

![Restoring a backup](screens/backup_restore_es.webp)

**Logs** (`instance_logs_es`)

![Logs](screens/instance_logs_es.webp)

**Settings: memory, JVM arguments, window** (`instance_settings_es`)

![Settings: memory, JVM arguments, window](screens/instance_settings_es.webp)

**Changing the Minecraft version or loader** (`change_version_es`)

![Changing the Minecraft version or loader](screens/change_version_es.webp)

**Doctor: diagnoses and fixes** (`doctor_es`)

![Doctor: diagnoses and fixes](screens/doctor_es.webp)

## Content

**Search on Modrinth and CurseForge** (`content_search_es`)

![Search on Modrinth and CurseForge](screens/content_search_es.webp)

**Choosing the instance to install into** (`content_target_es`)

![Choosing the instance to install into](screens/content_target_es.webp)

**Project page with its versions** (`project_sheet_es`)

![Project page with its versions](screens/project_sheet_es.webp)

**Installing a modpack** (`modpack_installing_es`)

![Installing a modpack](screens/modpack_installing_es.webp)

## Servers and skins

**Servers** (`servers_es`)

![Servers](screens/servers_es.webp)

**Adding a server (English UI)** (`server_dialog_en`)

![Adding a server (English UI)](screens/server_dialog_en.webp)

**Skins with the 3D preview** (`skins_es`)

![Skins with the 3D preview](screens/skins_es.webp)

**Skins on an offline account (English UI)** (`skins_offline_en`)

![Skins on an offline account (English UI)](screens/skins_offline_en.webp)

## Accounts

**Account switcher** (`accounts_panel_es`)

![Account switcher](screens/accounts_panel_es.webp)

**Microsoft sign-in with a device code** (`ms_login_es`)

![Microsoft sign-in with a device code](screens/ms_login_es.webp)

**Adding an offline account (English UI)** (`offline_account_en`)

![Adding an offline account (English UI)](screens/offline_account_en.webp)

## Settings

**General** (`settings_es`)

![General](screens/settings_es.webp)

**Appearance** (`settings_appearance_es`)

![Appearance](screens/settings_appearance_es.webp)

**Java** (`settings_java_es`)

![Java](screens/settings_java_es.webp)

**Integrations** (`settings_integrations_es`)

![Integrations](screens/settings_integrations_es.webp)

**Updates and the update channel (English UI)** (`settings_update_en`)

![Updates and the update channel (English UI)](screens/settings_update_en.webp)
