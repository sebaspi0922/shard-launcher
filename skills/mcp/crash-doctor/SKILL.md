---
name: crash-doctor
description: Find out why a Minecraft instance in Shard crashed or does not start, and fix it with Shard's doctor (diagnose, apply_fix). Use after a crash or a failed start.
---

# Crash doctor

1. If `launch_instance` itself failed, its error is the answer: `diagnose` reads the last run of
   the game, not a failed launch.
2. Call `diagnose` with `instance`. Read `doctor.healthy` and `doctor.diagnoses`, each with
   `{id, title, explanation, culprit, fix}`, then `crash_report` and `latest_log` for context.
3. Act on the result:
   - **A diagnosis with a `fix`.** Explain `title` and `explanation` in one or two sentences and
     propose the fix. Only after the user agrees, call `apply_fix` with the diagnosis `id` as
     `diagnosis_id` and `confirm: true`.
   - **A diagnosis with `fix: null` and a `culprit`.** Usually a mod. Propose turning it off
     with `set_content_enabled` (`enabled: false`), which is backed up and can be undone. Use
     `remove_content` only if the user asks to delete it.
   - **A diagnosis with neither.** Explain the cause and what the user can do about it.
   - **`healthy: true` and no diagnoses.** The doctor knows no cause. Look for the first
     exception in `crash_report` or `latest_log` and the mods in its stack trace, and explain
     what you see without inventing a fix.
4. `diagnose` keeps showing the old run until the game runs again. After a fix, ask the user to
   play again (call `launch_instance` only if they ask) and call `diagnose` once more.

## What each fix does

`apply_fix` diagnoses again first, so the `id` must come from a recent `diagnose`.

- `disable_mod`, `delete_instance_file`, `select_resource_pack`, `set_shader_pack`,
  `install_dependency` and `update_mod` change files. Shard backs up the instance first and
  returns that `backup`; `restore_backup` with its id as `backup_id` and `confirm: true` puts
  everything back.
- `set_memory`, `remove_jvm_arg`, `clear_jvm_args` and `update_loader` only change the
  instance's settings.
- `clear_world_locks`, `reinstall_loader` and `install_java` make no backup.

Fixes that touch files fail with `instance_running` while the game is open. `install_java`,
`install_dependency`, `update_mod` and `update_loader` need a connection. For only the log, without
diagnoses, use `read_logs`.
