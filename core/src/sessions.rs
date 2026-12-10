//! Registro de la última partida de cada instancia (`instances/<id>/.last_launch.json`).
//!
//! Sirve para dos cosas: sumar el tiempo de juego de partidas que terminaron sin
//! que el núcleo lo viera (launcher cerrado durante la partida o `--detach`) y
//! que Doctor mire solo los crash reports de la última partida.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::fsutil::{now_secs, read_json, write_json};
use crate::launcher::Core;

const RECORD_FILE: &str = ".last_launch.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaunchRecord {
    pub started_at: i64,
    #[serde(default)]
    pub pid: Option<u32>,
    pub running: bool,
    #[serde(default)]
    pub ended_at: Option<i64>,
}

impl Core {
    pub async fn last_launch(&self, instance_id: &str) -> Result<Option<LaunchRecord>> {
        read_json(&self.instance_dir(instance_id)?.join(RECORD_FILE)).await
    }

    pub(crate) async fn write_launch_record(
        &self,
        instance_id: &str,
        record: &LaunchRecord,
    ) -> Result<()> {
        write_json(&self.instance_dir(instance_id)?.join(RECORD_FILE), record).await
    }

    /// Marca la partida como terminada (el tiempo ya lo sumó quien la vigilaba).
    pub(crate) async fn finish_launch_record(
        &self,
        instance_id: &str,
        pid: Option<u32>,
    ) -> Result<()> {
        if let Some(mut record) = self.last_launch(instance_id).await?
            && record.running
            && record.pid == pid
        {
            record.running = false;
            record.ended_at = Some(now_secs());
            self.write_launch_record(instance_id, &record).await?;
        }
        Ok(())
    }
    /// `true` si hay una partida de la instancia abierta: lanzada por este proceso
    /// o, según `.last_launch.json`, por otro (`--detach`, otra CLI, la app).
    pub async fn is_instance_running(&self, instance_id: &str) -> bool {
        if self
            .inner
            .games
            .lock()
            .await
            .values()
            .any(|g| g.instance_id == instance_id)
        {
            return true;
        }
        let Ok(Some(record)) = self.last_launch(instance_id).await else {
            return false;
        };
        let Ok(game_dir) = self.instance_game_dir(instance_id) else {
            return false;
        };
        record.running && record.pid.is_some_and(|pid| process_alive(pid, &game_dir))
    }

    /// Suma el tiempo de las partidas que quedaron abiertas en el registro y cuyo
    /// proceso ya no existe. El final se estima con la última escritura del log
    /// del juego. Devuelve cuántas se cerraron.
    pub async fn reconcile_sessions(&self) -> Result<usize> {
        let mut closed = 0;
        for instance in self.list_instances().await? {
            let Some(mut record) = self.last_launch(&instance.id).await? else {
                continue;
            };
            if !record.running {
                continue;
            }
            // Las que vigila este proceso las cierra su tarea al terminar.
            if self
                .inner
                .games
                .lock()
                .await
                .values()
                .any(|g| g.instance_id == instance.id)
            {
                continue;
            }
            let game_dir = self.instance_game_dir(&instance.id)?;
            if record.pid.is_some_and(|pid| process_alive(pid, &game_dir)) {
                continue;
            }
            let ended_at = log_mtime(&game_dir.join("logs").join("latest.log"))
                .await
                .filter(|t| *t >= record.started_at)
                .unwrap_or(record.started_at);
            let seconds = (ended_at - record.started_at).max(0) as u64;
            self.update_instance(&instance.id, |i| {
                i.playtime_seconds += seconds;
                i.last_played = Some(ended_at.max(i.last_played.unwrap_or(0)));
            })
            .await?;
            record.running = false;
            record.ended_at = Some(ended_at);
            self.write_launch_record(&instance.id, &record).await?;
            closed += 1;
        }
        Ok(closed)
    }
}

async fn log_mtime(path: &Path) -> Option<i64> {
    let modified = tokio::fs::metadata(path).await.ok()?.modified().ok()?;
    modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

/// `true` si el proceso existe y es el juego de esa instancia (el pid pudo reutilizarse).
fn process_alive(pid: u32, game_dir: &Path) -> bool {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let pid = Pid::from_u32(pid);
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let Some(process) = sys.process(pid) else {
        return false;
    };
    let needle = game_dir.as_os_str();
    process.cmd().iter().any(|arg| arg == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Options;
    use crate::instance::{GameVersion, LoaderKind, NewInstance};
    use crate::secrets::MemoryStore;
    use std::sync::Arc;

    async fn core_vacio(dir: &Path) -> Core {
        Core::open(Options {
            data_dir: Some(dir.to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap()
    }

    async fn nueva_instancia(core: &Core, name: &str) -> String {
        core.create_instance(NewInstance {
            name: name.into(),
            game: GameVersion {
                mc: "1.20.1".into(),
                loader: LoaderKind::Vanilla,
                loader_version: None,
            },
        })
        .await
        .unwrap()
        .id
    }

    /// Pid que ningún sistema asigna en la práctica (Linux no pasa de 2^22 y Windows
    /// usa múltiplos de 4 pequeños). No vale `u32::MAX`: sysinfo lo convierte en -1.
    const NO_EXISTE: u32 = i32::MAX as u32 - 3;

    fn abierta(started_at: i64, pid: Option<u32>) -> LaunchRecord {
        LaunchRecord { started_at, pid, running: true, ended_at: None }
    }

    /// Escribe `logs/latest.log` con la fecha de modificación indicada.
    fn log_con_mtime(core: &Core, id: &str, secs: i64) {
        let logs = core.instance_game_dir(id).unwrap().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let file = std::fs::File::create(logs.join("latest.log")).unwrap();
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64);
        file.set_modified(t).unwrap();
    }

    #[tokio::test]
    async fn suma_partidas_huerfanas() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_vacio(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        // Un pid que no es el juego (el de este test) no cuenta como vivo.
        let started = now_secs() - 600;
        core.write_launch_record(&id, &abierta(started, Some(std::process::id()))).await.unwrap();
        let logs = core.instance_game_dir(&id).unwrap().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("latest.log"), "x").unwrap();

        assert!(!core.is_instance_running(&id).await);
        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        let after = core.get_instance(&id).await.unwrap();
        assert!(
            (590..=700).contains(&after.playtime_seconds),
            "{}",
            after.playtime_seconds
        );
        let record = core.last_launch(&id).await.unwrap().unwrap();
        assert!(!record.running);
        assert_eq!(record.pid, Some(std::process::id()), "el pid se conserva");
        assert_eq!(after.last_played, record.ended_at);
        // Segunda pasada: nada que hacer.
        assert_eq!(core.reconcile_sessions().await.unwrap(), 0);
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, after.playtime_seconds);
    }

    #[tokio::test]
    async fn sin_registro_o_sin_proceso_no_esta_en_marcha() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_vacio(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        assert!(!core.is_instance_running(&id).await, "sin registro");
        assert!(!core.is_instance_running("no-existe").await, "instancia inexistente");

        // Pid que no existe y registro sin pid.
        for pid in [Some(NO_EXISTE), None] {
            core.write_launch_record(&id, &abierta(now_secs() - 60, pid)).await.unwrap();
            assert!(!core.is_instance_running(&id).await, "{pid:?}");
        }
        // Consultar no cierra el registro: eso solo lo hace la reconciliación.
        assert!(core.last_launch(&id).await.unwrap().unwrap().running);
        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        assert!(!core.last_launch(&id).await.unwrap().unwrap().running);
    }

    #[tokio::test]
    async fn la_partida_vigilada_por_este_proceso_cuenta_y_no_se_reconcilia() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_vacio(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        core.write_launch_record(&id, &abierta(now_secs() - 60, Some(NO_EXISTE))).await.unwrap();
        core.inner.games.lock().await.insert(
            7,
            crate::launch::GameInfo { game_id: 7, instance_id: id.clone(), pid: Some(NO_EXISTE), started_at: 0 },
        );
        assert!(core.is_instance_running(&id).await);
        // La cierra la tarea que la vigila, no la reconciliación.
        assert_eq!(core.reconcile_sessions().await.unwrap(), 0);
        assert!(core.last_launch(&id).await.unwrap().unwrap().running);
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 0);
    }

    #[tokio::test]
    async fn log_anterior_al_inicio_cierra_sin_sumar_tiempo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_vacio(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let started = now_secs() - 600;
        core.write_launch_record(&id, &abierta(started, None)).await.unwrap();
        // El log es de una partida anterior: el juego murió antes de escribirlo.
        log_con_mtime(&core, &id, started - 3600);

        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        let record = core.last_launch(&id).await.unwrap().unwrap();
        assert_eq!(record.ended_at, Some(started));
        let after = core.get_instance(&id).await.unwrap();
        assert_eq!(after.playtime_seconds, 0);
        assert_eq!(after.last_played, Some(started));
    }

    #[tokio::test]
    async fn sin_log_cierra_en_el_inicio() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_vacio(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let started = now_secs() - 600;
        core.write_launch_record(&id, &abierta(started, None)).await.unwrap();

        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        assert_eq!(core.last_launch(&id).await.unwrap().unwrap().ended_at, Some(started));
        assert_eq!(core.get_instance(&id).await.unwrap().playtime_seconds, 0);
    }

    #[tokio::test]
    async fn last_played_no_retrocede_y_el_tiempo_se_acumula() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_vacio(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let started = now_secs() - 600;
        // Una partida posterior (p. ej. desde otra app) ya dejó last_played más adelante.
        let later = now_secs() + 3600;
        core.update_instance(&id, |i| {
            i.playtime_seconds = 1000;
            i.last_played = Some(later);
        })
        .await
        .unwrap();
        core.write_launch_record(&id, &abierta(started, None)).await.unwrap();
        log_con_mtime(&core, &id, started + 300);

        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
        let after = core.get_instance(&id).await.unwrap();
        assert_eq!(after.playtime_seconds, 1300);
        assert_eq!(after.last_played, Some(later));
        assert_eq!(core.last_launch(&id).await.unwrap().unwrap().ended_at, Some(started + 300));
    }

    #[tokio::test]
    async fn reconcilia_varias_instancias_a_la_vez() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_vacio(dir.path()).await;
        let a = nueva_instancia(&core, "A").await;
        let b = nueva_instancia(&core, "B").await;
        let cerrada = nueva_instancia(&core, "Cerrada").await;
        let _sin_registro = nueva_instancia(&core, "Sin registro").await;
        let started = now_secs() - 1000;
        core.write_launch_record(&a, &abierta(started, None)).await.unwrap();
        log_con_mtime(&core, &a, started + 100);
        core.write_launch_record(&b, &abierta(started, Some(NO_EXISTE))).await.unwrap();
        log_con_mtime(&core, &b, started + 200);
        let terminada = LaunchRecord { started_at: started, pid: None, running: false, ended_at: Some(started + 50) };
        core.write_launch_record(&cerrada, &terminada).await.unwrap();
        log_con_mtime(&core, &cerrada, started + 900);

        assert_eq!(core.reconcile_sessions().await.unwrap(), 2);
        assert_eq!(core.get_instance(&a).await.unwrap().playtime_seconds, 100);
        assert_eq!(core.get_instance(&b).await.unwrap().playtime_seconds, 200);
        // La que ya estaba cerrada no se toca ni suma otra vez.
        assert_eq!(core.get_instance(&cerrada).await.unwrap().playtime_seconds, 0);
        assert_eq!(core.last_launch(&cerrada).await.unwrap().unwrap(), terminada);
    }

    /// Un proceso vivo cuya línea de comandos lleva el `--gameDir` de la instancia
    /// cuenta como partida abierta, y deja de contar al terminar. Solo en Unix:
    /// hace falta un proceso que espere con un argumento arbitrario, y con `sh`
    /// es trivial; en Windows `cmd /C` mezcla los argumentos en una sola línea.
    #[cfg(unix)]
    #[tokio::test]
    async fn el_juego_vivo_bloquea_y_al_morir_se_reconcilia() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_vacio(dir.path()).await;
        let id = nueva_instancia(&core, "X").await;
        let game_dir = core.instance_game_dir(&id).unwrap();
        // `; :` evita que el shell haga exec de sleep y pierda el argumento.
        // Se mata al salir aunque falle una aserción (no queda vivo 30 s).
        struct Hijo(std::process::Child);
        impl Drop for Hijo {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let child = Hijo(std::process::Command::new("sh").args(["-c", "sleep 30; :"]).arg(&game_dir).spawn().unwrap());
        // `spawn` vuelve antes de que el kernel publique los argumentos del exec:
        // durante un instante la línea de comandos del hijo sale vacía.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !process_alive(child.0.id(), &game_dir) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let started = now_secs() - 60;
        // Un registro ya cerrado no cuenta aunque su pid siga vivo con el game_dir.
        let cerrada = LaunchRecord { running: false, ended_at: Some(started + 1), ..abierta(started, Some(child.0.id())) };
        core.write_launch_record(&id, &cerrada).await.unwrap();
        assert!(!core.is_instance_running(&id).await, "un registro cerrado no está en marcha");
        core.write_launch_record(&id, &abierta(started, Some(child.0.id()))).await.unwrap();

        let vivo = core.is_instance_running(&id).await;
        let cerradas = core.reconcile_sessions().await.unwrap();
        drop(child);
        assert!(vivo);
        assert_eq!(cerradas, 0, "no se cierra una partida en marcha");
        assert!(core.last_launch(&id).await.unwrap().unwrap().running);

        assert!(!core.is_instance_running(&id).await);
        assert_eq!(core.reconcile_sessions().await.unwrap(), 1);
    }
}
