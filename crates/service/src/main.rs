use file_index_core::ipc::{ServiceEvent, PIPE_NAME};
use ntfs_index_service::ntfs::{
    enumerate_fixed_ntfs_volumes, estimate_mft_record_count, query_or_create_journal,
    read_usn_batch, scan_mft, NtfsVolumeInfo, UsnReadStatus, VolumeHandle,
};
use ntfs_index_service::pipe_server::{
    run_pipe_server, ServerContext, DEFAULT_RESCAN_COOLDOWN_SECS, PIPE_SDDL,
};
use ntfs_index_service::store::{MultiVolumeStore, VolumeStore};
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SetNamedSecurityInfoW, SDDL_REVISION_1,
    SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    GetSecurityDescriptorDacl, ACL, DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
};
use windows_service::service::{
    ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

const SERVICE_NAME: &str = "NtfsIndexService";
const SERVICE_DISPLAY_NAME: &str = "NTFS File Index Service";
const DATA_DIR_SDDL: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn data_dir_path() -> PathBuf {
    let base = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    base.join("NtfsFileSearch")
}

fn apply_data_dir_acl(path: &Path) -> windows::core::Result<()> {
    std::fs::create_dir_all(path).map_err(|e| windows::core::Error::from_hresult(windows::core::HRESULT(e.raw_os_error().unwrap_or(1))))?;
    unsafe {
        let wide_sddl = to_wide(DATA_DIR_SDDL);
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(wide_sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )?;
        let mut dacl_present = false.into();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut dacl_defaulted = false.into();
        let res = GetSecurityDescriptorDacl(sd, &mut dacl_present, &mut dacl, &mut dacl_defaulted);
        if res.is_ok() && dacl_present.as_bool() {
            let wide_path = to_wide(&path.to_string_lossy());
            let _ = SetNamedSecurityInfoW(
                PCWSTR(wide_path.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(dacl),
                None,
            );
        }
        if !sd.0.is_null() {
            let _ = LocalFree(HLOCAL(sd.0));
        }
    }
    Ok(())
}

fn cmd_install() -> Result<(), Box<dyn std::error::Error>> {
    let data_dir = data_dir_path();
    apply_data_dir_acl(&data_dir)?;

    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )?;
    let exe_path = std::env::current_exe()?;
    let service_info = ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from(SERVICE_DISPLAY_NAME),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe_path,
        launch_arguments: vec![OsString::from("run")],
        dependencies: vec![],
        account_name: None, // LocalSystem
        account_password: None,
    };
    let service = manager.create_service(
        &service_info,
        ServiceAccess::CHANGE_CONFIG | ServiceAccess::START,
    )?;
    let _ = service.set_description("Indexador NTFS ($MFT + USN Journal) para búsqueda local de archivos.");
    // Native Windows SCM recovery: restart automatically in 2s on unexpected exit.
    let restart_action = ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: Duration::from_secs(2),
    };
    let _ = service.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(86_400)),
        reboot_msg: None,
        command: None,
        actions: Some(vec![
            restart_action.clone(),
            restart_action.clone(),
            restart_action,
        ]),
    });
    let _ = service.set_failure_actions_on_non_crash_failures(true);
    let _ = service.start(&[OsStr::new("run")]);

    println!("Servicio '{SERVICE_NAME}' instalado con arranque automático (SERVICE_AUTO_START).");
    println!("Directorio de índice protegido: {}", data_dir.display());
    println!();
    println!("AVISO (equipos compartidos): el índice se construye desde la $MFT de NTFS sin filtrar");
    println!("por permisos ACL de usuario. Los nombres de archivos de otros perfiles pueden aparecer");
    println!("en los resultados, aunque Windows denegará el acceso al intentar abrirlos.");
    Ok(())
}

fn cmd_uninstall(purge_config: bool) -> Result<(), Box<dyn std::error::Error>> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    if let Ok(service) = manager.open_service(
        SERVICE_NAME,
        ServiceAccess::STOP | ServiceAccess::DELETE | ServiceAccess::QUERY_STATUS,
    ) {
        let _ = service.stop();
        std::thread::sleep(Duration::from_millis(500));
        service.delete()?;
    }
    let data_dir = data_dir_path();
    if data_dir.exists() {
        let _ = std::fs::remove_dir_all(&data_dir);
    }
    if purge_config {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let dir = PathBuf::from(appdata).join("NtfsFileSearch");
            let _ = std::fs::remove_file(dir.join("config.toml"));
            let _ = std::fs::remove_file(dir.join("config.toml.bak"));
            let _ = std::fs::remove_file(dir.join("history.txt"));
            let _ = std::fs::remove_file(dir.join("app_usage.txt"));
            let _ = std::fs::remove_file(dir.join("crash.log"));
            let _ = std::fs::remove_file(dir.join("crash_restarts.txt"));
        }
        unsafe {
            let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
            .is_ok()
            {
                let val = to_wide("DesktopSearchUI");
                let _ = RegDeleteValueW(hkey, PCWSTR(val.as_ptr()));
                let _ = RegCloseKey(hkey);
            }
        }
    }
    println!("Servicio '{SERVICE_NAME}' desinstalado y datos eliminados.");
    Ok(())
}

fn run_volume_worker(
    vol_info: NtfsVolumeInfo,
    data_dir: PathBuf,
    ctx: Arc<ServerContext>,
    rescan_epoch: Arc<AtomicU64>,
) {
    let mut last_seen_epoch = rescan_epoch.load(Ordering::Acquire);
    let vol_handle = match VolumeHandle::open_read(&vol_info.device_path) {
        Ok(h) => h,
        Err(e) => {
            ctx.broadcast(ServiceEvent::Error {
                message: format!("No se pudo abrir volumen {}: {e}", vol_info.drive_letter as char),
            });
            return;
        }
    };

    let journal = match query_or_create_journal(&vol_info.device_path, &vol_handle) {
        Ok(j) => j,
        Err(e) => {
            ctx.broadcast(ServiceEvent::Error {
                message: format!("Error consultando USN Journal en {}: {e}", vol_info.drive_letter as char),
            });
            return;
        }
    };

    let persisted = VolumeStore::open_persisted(&data_dir, vol_info.volume_guid).ok().flatten();
    let needs_full_scan = match &persisted {
        Some(st) => st.usn_journal_id != journal.UsnJournalID,
        None => true,
    };

    let prev_estimate = persisted.as_ref().map(|st| st.total_entries());
    if let Some(st) = persisted {
        if !needs_full_scan {
            let mut guard = ctx.store.write().unwrap();
            guard.upsert_volume(st);
            let total = guard.total_entries();
            let gen = guard.index_gen;
            drop(guard);
            ctx.broadcast(ServiceEvent::IndexChanged {
                total_entries: total,
                index_gen: gen,
            });
        }
    }

    let do_full_scan = |j_id: u64, next_usn: i64| {
        let _scan_guard = ctx.store.read().unwrap().begin_scan();
        let drive = vol_info.drive_letter;
        let ctx_ref = &ctx;
        let estimated_total = prev_estimate
            .filter(|&n| n > 1_000)
            .or_else(|| estimate_mft_record_count(&vol_handle));
        let mut last_pct = 0u8;
        let res = scan_mft(&vol_handle, next_usn, &ctx.stop, |count| {
            let pct = match estimated_total {
                Some(est) if est > 0 => ((count.saturating_mul(98)) / est).clamp(1, 98) as u8,
                _ => {
                    // Graceful asymptotic fallback if volume IOCTL is unavailable
                    let p = (count / 15_000).clamp(1, 95) as u8;
                    p.max(last_pct)
                }
            };
            let monotonic_pct = pct.max(last_pct).min(98);
            last_pct = monotonic_pct;
            ctx_ref.broadcast(ServiceEvent::ScanProgress {
                drive,
                percent: monotonic_pct,
                entries: count,
            });
        });
        match res {
            Ok(items) => {
                if let Ok(built) = VolumeStore::build_from_items(
                    &data_dir,
                    drive,
                    vol_info.volume_guid,
                    j_id,
                    next_usn,
                    5,
                    &items,
                ) {
                    let mut guard = ctx.store.write().unwrap();
                    guard.upsert_volume(built);
                    let total = guard.total_entries();
                    let gen = guard.index_gen;
                    drop(guard);
                    println!(
                        "[service] Volumen {}: escaneo completo ({} entradas)",
                        drive as char, total
                    );
                    ctx.broadcast(ServiceEvent::ScanProgress {
                        drive,
                        percent: 100,
                        entries: total,
                    });
                    ctx.broadcast(ServiceEvent::IndexChanged {
                        total_entries: total,
                        index_gen: gen,
                    });
                }
            }
            Err(e) => {
                ctx.broadcast(ServiceEvent::Error {
                    message: format!("Error escaneando MFT de {}: {e}", drive as char),
                });
            }
        }
    };

    if needs_full_scan {
        do_full_scan(journal.UsnJournalID, journal.NextUsn);
    }

    let mut cur_journal_id = journal.UsnJournalID;
    let mut cur_usn = {
        let guard = ctx.store.read().unwrap();
        guard
            .volumes
            .iter()
            .find(|v| v.volume_guid == vol_info.volume_guid)
            .map(|v| v.last_usn)
            .unwrap_or(journal.NextUsn)
    };

    while !ctx.stop.load(Ordering::Relaxed) {
        let cur_epoch = rescan_epoch.load(Ordering::Acquire);
        if cur_epoch != last_seen_epoch {
            last_seen_epoch = cur_epoch;
            if let Ok(j) = query_or_create_journal(&vol_info.device_path, &vol_handle) {
                cur_journal_id = j.UsnJournalID;
                cur_usn = j.NextUsn;
                do_full_scan(cur_journal_id, cur_usn);
            }
            continue;
        }

        if ctx.paused.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }

        match read_usn_batch(&vol_handle, cur_journal_id, cur_usn, 1) {
            Ok(UsnReadStatus::Records { next_usn, records }) => {
                cur_usn = next_usn;
                if !records.is_empty() {
                    let mut guard = ctx.store.write().unwrap();
                    if let Some(v) = guard
                        .volumes
                        .iter_mut()
                        .find(|v| v.volume_guid == vol_info.volume_guid)
                    {
                        for (act, rec) in records {
                            v.apply_usn(act, rec.frn, rec.parent_frn, rec.name, rec.is_dir, rec.usn);
                        }
                        if v.should_compact() {
                            let _ = v.compact();
                        }
                    }
                    guard.index_gen += 1;
                    let total = guard.total_entries();
                    let gen = guard.index_gen;
                    drop(guard);
                    ctx.broadcast(ServiceEvent::IndexChanged {
                        total_entries: total,
                        index_gen: gen,
                    });
                }
            }
            Ok(UsnReadStatus::JournalResetNeeded) => {
                if let Ok(j) = query_or_create_journal(&vol_info.device_path, &vol_handle) {
                    cur_journal_id = j.UsnJournalID;
                    cur_usn = j.NextUsn;
                    do_full_scan(cur_journal_id, cur_usn);
                }
            }
            Err(_) => {
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }

    vol_handle.cancel_pending();
}

fn run_service_body(stop: Arc<AtomicBool>, console_mode: bool) {
    let data_dir = data_dir_path();
    let _ = std::fs::create_dir_all(&data_dir);
    let store = Arc::new(RwLock::new(MultiVolumeStore::default()));
    let rescan_epoch = Arc::new(AtomicU64::new(0));
    let rescan_bump = Arc::clone(&rescan_epoch);

    let ctx = ServerContext::new(
        Arc::clone(&store),
        Arc::clone(&stop),
        Duration::from_secs(DEFAULT_RESCAN_COOLDOWN_SECS),
        Arc::new(move || {
            rescan_bump.fetch_add(1, Ordering::Release);
        }),
    );

    let volumes = enumerate_fixed_ntfs_volumes();
    let volume_count = volumes.len();
    let mut workers = Vec::new();
    for v in volumes {
        let c = Arc::clone(&ctx);
        let d = data_dir.clone();
        let re = Arc::clone(&rescan_epoch);
        workers.push(std::thread::spawn(move || run_volume_worker(v, d, c, re)));
    }

    // Always apply PIPE_SDDL so standard-user desktop-search-ui can connect even when
    // ntfs-index-service runs elevated in `console` mode.
    let sddl = Some(PIPE_SDDL.to_string());
    if console_mode {
        println!("[service] Named Pipe listo en {PIPE_NAME} ({volume_count} volúmenes NTFS fijos)");
    }
    let _ = run_pipe_server(PIPE_NAME.to_string(), sddl, Arc::clone(&ctx), None);

    stop.store(true, Ordering::Relaxed);
    for w in workers {
        let _ = w.join();
    }
    store.write().unwrap().compact_all(true);
}

define_windows_service!(ffi_service_main, service_main);

fn service_main(_args: Vec<OsString>) {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_handler = Arc::clone(&stop);

    let status_handle = match service_control_handler::register(SERVICE_NAME, move |control| {
        match control {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                stop_handler.store(true, Ordering::Relaxed);
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        }
    }) {
        Ok(h) => h,
        Err(_) => return,
    };

    let _ = status_handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::Running,
        controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    });

    run_service_body(stop, false);

    let _ = status_handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::Stopped,
        controls_accepted: ServiceControlAccept::empty(),
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    });
}

fn main() {
    tracing_subscriber::fmt::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("install") => {
            if let Err(e) = cmd_install() {
                eprintln!("Error instalando servicio: {e}");
                std::process::exit(1);
            }
        }
        Some("uninstall") => {
            let purge = args.iter().any(|a| a == "--purge-config");
            if let Err(e) = cmd_uninstall(purge) {
                eprintln!("Error desinstalando servicio: {e}");
                std::process::exit(1);
            }
        }
        Some("run") => {
            if let Err(e) = service_dispatcher::start(SERVICE_NAME, ffi_service_main) {
                eprintln!("Error iniciando dispatcher SCM: {e}");
                std::process::exit(1);
            }
        }
        Some("console") => {
            println!("Ejecutando ntfs-index-service en modo consola (Ctrl+C para salir)...");
            let stop = Arc::new(AtomicBool::new(false));
            run_service_body(stop, true);
        }
        _ => {
            eprintln!("Uso: ntfs-index-service <install | uninstall [--purge-config] | run | console>");
            std::process::exit(2);
        }
    }
}
