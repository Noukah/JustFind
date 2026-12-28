use file_index_core::ipc::{
    read_frame, write_frame, ClientRequest, FilterKind, ServiceEvent, SortColumn, SortOrder,
    MAX_FRAME_BYTES,
};
use ntfs_index_service::ntfs_parse::{
    classify_usn_reason, encode_usn_v2_record, parse_usn_v2_buffer, ParsedUsnRecord, UsnAction,
    USN_REASON_CLOSE, USN_REASON_DATA_OVERWRITE, USN_REASON_FILE_CREATE, USN_REASON_FILE_DELETE,
    USN_REASON_RENAME_NEW_NAME, USN_REASON_RENAME_OLD_NAME,
};
use ntfs_index_service::pipe_server::{run_pipe_server, ServerContext};
use ntfs_index_service::store::{MultiVolumeStore, RawMftItem, VolumeStore};
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tempfile::tempdir;

#[test]
fn ntfs_parse_filters_metadata_and_classifies_reasons() {
    let mut buf = vec![0u8; 8]; // 8-byte next-USN header
    let rec_mft = ParsedUsnRecord {
        frn: 0,
        parent_frn: 5,
        usn: 10,
        reason: USN_REASON_FILE_CREATE | USN_REASON_CLOSE,
        is_dir: false,
        name: "$MFT".into(),
    };
    let rec_rename = ParsedUsnRecord {
        frn: (1u64 << 48) | 100,
        parent_frn: 5,
        usn: 20,
        reason: USN_REASON_RENAME_NEW_NAME | USN_REASON_CLOSE,
        is_dir: false,
        name: "nuevo_nombre.rs".into(),
    };
    buf.extend_from_slice(&encode_usn_v2_record(&rec_mft));
    buf.extend_from_slice(&encode_usn_v2_record(&rec_rename));

    let parsed = parse_usn_v2_buffer(&buf, 8);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].name, "nuevo_nombre.rs");

    assert_eq!(
        classify_usn_reason(USN_REASON_FILE_CREATE | USN_REASON_FILE_DELETE | USN_REASON_CLOSE),
        Some(UsnAction::Delete)
    );
    assert_eq!(
        classify_usn_reason(USN_REASON_RENAME_NEW_NAME | USN_REASON_CLOSE),
        Some(UsnAction::Rename)
    );
    assert_eq!(classify_usn_reason(USN_REASON_RENAME_OLD_NAME), None);
    assert_eq!(
        classify_usn_reason(USN_REASON_DATA_OVERWRITE | USN_REASON_CLOSE),
        None
    );
}

#[test]
fn store_deltas_compaction_and_usn_mismatch_recovery() {
    let dir = tempdir().unwrap();
    let guid = [9u8; 16];
    let root = (1u64 << 48) | 5;
    let items = vec![
        RawMftItem {
            frn: (1u64 << 48) | 20,
            parent_frn: root,
            name: "Docs".into(),
            is_dir: true,
        },
        RawMftItem {
            frn: (1u64 << 48) | 21,
            parent_frn: (1u64 << 48) | 20,
            name: "alpha.txt".into(),
            is_dir: false,
        },
    ];
    let mut vol = VolumeStore::build_from_items(dir.path(), b'C', guid, 100, 500, root, &items)
        .unwrap();

    // Create + Rename + Delete via USN deltas
    vol.apply_usn(
        UsnAction::Create,
        (1u64 << 48) | 22,
        (1u64 << 48) | 20,
        "beta.rs".into(),
        false,
        510,
    );
    vol.apply_usn(UsnAction::Delete, (1u64 << 48) | 21, (1u64 << 48) | 20, "alpha.txt".into(), false, 520);

    let mut multi = MultiVolumeStore::default();
    multi.upsert_volume(vol);
    let gen = AtomicU64::new(1);
    let (total, rows) = multi
        .query("beta", FilterKind::All, SortColumn::None, SortOrder::Asc, &[], 0, 10, 1, &gen)
        .unwrap();
    assert_eq!(total, 1);
    assert_eq!(rows[0].name, "beta.rs");
    assert_eq!(rows[0].parent_path, r"C:\Docs");

    let (alpha_total, _) = multi
        .query("alpha", FilterKind::All, SortColumn::None, SortOrder::Asc, &[], 0, 10, 1, &gen)
        .unwrap();
    assert_eq!(alpha_total, 0);

    // Compact and reopen persisted
    multi.compact_all(true);
    let reopened = VolumeStore::open_persisted(dir.path(), guid)
        .unwrap()
        .expect("persisted store should open");
    assert_eq!(reopened.last_usn, 520);

    // Corrupt mft_map last_usn mismatch -> open_persisted cleans up and returns None
    let (_, mft_path) = VolumeStore::paths_for(dir.path(), &guid);
    drop(reopened);
    drop(multi);
    std::fs::write(&mft_path, b"bad").unwrap();
    assert!(VolumeStore::open_persisted(dir.path(), guid)
        .unwrap()
        .is_none());
}

#[test]
fn named_pipe_roundtrip_rescan_cooldown_and_oversized_rejection() {
    let dir = tempdir().unwrap();
    let guid = [3u8; 16];
    let root = (1u64 << 48) | 5;
    let items = vec![RawMftItem {
        frn: (1u64 << 48) | 30,
        parent_frn: root,
        name: "hello_world.txt".into(),
        is_dir: false,
    }];
    let vol =
        VolumeStore::build_from_items(dir.path(), b'C', guid, 1, 10, root, &items).unwrap();
    let mut multi = MultiVolumeStore::default();
    multi.upsert_volume(vol);

    let store = Arc::new(RwLock::new(multi));
    let stop = Arc::new(AtomicBool::new(false));
    let rescan_count = Arc::new(AtomicU64::new(0));
    let rc_clone = Arc::clone(&rescan_count);
    let ctx = ServerContext::new(
        store,
        Arc::clone(&stop),
        Duration::from_secs(60),
        Arc::new(move || {
            rc_clone.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }),
    );

    let pipe_name = format!(r"\\.\pipe\ntfs_index_test_{}", std::process::id());
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let srv_pipe = pipe_name.clone();
    let srv_ctx = Arc::clone(&ctx);
    let srv_handle = std::thread::spawn(move || {
        let _ = run_pipe_server(srv_pipe, None, srv_ctx, Some(ready_tx));
    });
    ready_rx.recv_timeout(Duration::from_secs(3)).unwrap();

    // Connect client (standard user, no admin)
    let mut client = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&pipe_name)
        .unwrap();

    // Status
    write_frame(&mut client, &ClientRequest::Status).unwrap();
    let ev: ServiceEvent = read_frame(&mut client).unwrap();
    assert!(matches!(ev, ServiceEvent::StatusReply { total_entries: 2, .. }));

    // Query
    write_frame(
        &mut client,
        &ClientRequest::Query {
            gen_id: 1,
            text: "hello".into(),
            offset: 0,
            limit: 20,
            filter: FilterKind::All,
            sort_col: SortColumn::Name,
            sort_order: SortOrder::Asc,
            omit_patterns: Vec::new(),
        },
    )
    .unwrap();
    let q_ev: ServiceEvent = read_frame(&mut client).unwrap();
    match q_ev {
        ServiceEvent::QueryResult {
            gen_id: 1,
            total_matches: 1,
            rows,
        } => assert_eq!(rows[0].name, "hello_world.txt"),
        other => panic!("unexpected event: {other:?}"),
    }

    // Rescan cooldown
    write_frame(&mut client, &ClientRequest::Rescan).unwrap();
    let r1: ServiceEvent = read_frame(&mut client).unwrap();
    assert!(matches!(r1, ServiceEvent::StatusReply { .. }));
    write_frame(&mut client, &ClientRequest::Rescan).unwrap();
    let r2: ServiceEvent = read_frame(&mut client).unwrap();
    assert!(matches!(r2, ServiceEvent::Error { .. }));

    // Oversized frame rejected
    let huge = ((MAX_FRAME_BYTES + 10) as u32).to_le_bytes();
    client.write_all(&huge).unwrap();
    client.flush().unwrap();
    let err_ev: ServiceEvent = read_frame(&mut client).unwrap();
    assert!(matches!(err_ev, ServiceEvent::Error { .. }));

    drop(client);
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = srv_handle.join();
}

#[test]
fn deep_scroll_past_8192_returns_rows_never_blank() {
    let dir = tempdir().unwrap();
    let root_frn = 5u64;
    let mut items = Vec::with_capacity(9_500);
    for i in 0..9_500u64 {
        items.push(RawMftItem {
            frn: 100 + i,
            parent_frn: root_frn,
            name: format!("img_{i:05}.png"),
            is_dir: false,
        });
    }
    let vol = VolumeStore::build_from_items(dir.path(), b'C', [7u8; 16], 1, 1, root_frn, &items)
        .unwrap();
    let mut store = MultiVolumeStore::default();
    store.upsert_volume(vol);
    let active_gen = AtomicU64::new(1);

    // Unsorted / deep relevance scroll past 8,192
    let (total_u, rows_u) = store
        .query(
            ".png",
            FilterKind::All,
            SortColumn::None,
            SortOrder::Asc,
            &[],
            8_500,
            20,
            1,
            &active_gen,
        )
        .unwrap();
    assert_eq!(total_u, 9_500);
    assert_eq!(rows_u.len(), 20);

    // Sorted by Name past 8,192
    let (total_n, rows_n) = store
        .query(
            ".png",
            FilterKind::All,
            SortColumn::Name,
            SortOrder::Asc,
            &[],
            8_500,
            20,
            1,
            &active_gen,
        )
        .unwrap();
    assert_eq!(total_n, 9_500);
    assert_eq!(rows_n.len(), 20);
    assert_eq!(rows_n[0].name, "img_08500.png");

    // Sorted by Name Desc past 8,192
    let (_, rows_nd) = store
        .query(
            ".png",
            FilterKind::All,
            SortColumn::Name,
            SortOrder::Desc,
            &[],
            9_490,
            20,
            1,
            &active_gen,
        )
        .unwrap();
    assert_eq!(rows_nd.len(), 10);
    assert_eq!(rows_nd[0].name, "img_00009.png");
}

#[test]
fn ntfs_metadata_keeps_dollar_user_files_and_excludes_extend_subtree() {
    use ntfs_index_service::ntfs_parse::is_internal_ntfs_metadata;

    // Reserved 0..=15 except 5 (root) are excluded even with sequence numbers
    assert!(is_internal_ntfs_metadata(1u64 << 48, "$MFT"));
    assert!(is_internal_ntfs_metadata((2u64 << 48) | 11, "$Extend"));
    assert!(is_internal_ntfs_metadata((1u64 << 48) | 15, "$Reserved"));
    assert!(!is_internal_ntfs_metadata((1u64 << 48) | 5, "."));

    // Legitimate '$' files with rec >= 16 are preserved
    assert!(!is_internal_ntfs_metadata((1u64 << 48) | 40, "$Recycle.Bin"));
    assert!(!is_internal_ntfs_metadata((1u64 << 48) | 41, "$schema.json"));

    // $Extend subtree (`$UsnJrnl` and nested `$RmMetadata\$TxfLog\container`) is excluded in store
    let dir = tempdir().unwrap();
    let root = (1u64 << 48) | 5;
    let extend = (1u64 << 48) | 11;
    let rm_meta = (1u64 << 48) | 250;
    let items = vec![
        RawMftItem {
            frn: extend,
            parent_frn: root,
            name: "$Extend".into(),
            is_dir: true,
        },
        RawMftItem {
            frn: (1u64 << 48) | 240,
            parent_frn: extend,
            name: "$UsnJrnl".into(),
            is_dir: false,
        },
        RawMftItem {
            frn: rm_meta,
            parent_frn: extend,
            name: "$RmMetadata".into(),
            is_dir: true,
        },
        RawMftItem {
            frn: (1u64 << 48) | 251,
            parent_frn: rm_meta,
            name: "$TxfLog".into(),
            is_dir: false,
        },
        RawMftItem {
            frn: (1u64 << 48) | 300,
            parent_frn: root,
            name: "$Recycle.Bin".into(),
            is_dir: true,
        },
        RawMftItem {
            frn: (1u64 << 48) | 301,
            parent_frn: (1u64 << 48) | 300,
            name: "$schema.json".into(),
            is_dir: false,
        },
    ];
    let mut vol = VolumeStore::build_from_items(dir.path(), b'C', [4u8; 16], 1, 10, root, &items)
        .unwrap();

    // New child created under `$Extend` via USN is also dropped
    vol.apply_usn(
        UsnAction::Create,
        (1u64 << 48) | 260,
        rm_meta,
        "new_txf_file".into(),
        false,
        20,
    );

    let mut store = MultiVolumeStore::default();
    store.upsert_volume(vol);
    let gen = AtomicU64::new(1);

    let (usn_total, _) = store
        .query("$UsnJrnl", FilterKind::All, SortColumn::None, SortOrder::Asc, &[], 0, 10, 1, &gen)
        .unwrap();
    assert_eq!(usn_total, 0);
    let (txf_total, _) = store
        .query("$TxfLog", FilterKind::All, SortColumn::None, SortOrder::Asc, &[], 0, 10, 1, &gen)
        .unwrap();
    assert_eq!(txf_total, 0);
    let (new_txf_total, _) = store
        .query("new_txf_file", FilterKind::All, SortColumn::None, SortOrder::Asc, &[], 0, 10, 1, &gen)
        .unwrap();
    assert_eq!(new_txf_total, 0);

    let (recycle_total, _) = store
        .query("$Recycle.Bin", FilterKind::All, SortColumn::None, SortOrder::Asc, &[], 0, 10, 1, &gen)
        .unwrap();
    assert_eq!(recycle_total, 1);
    let (schema_total, _) = store
        .query("$schema.json", FilterKind::All, SortColumn::None, SortOrder::Asc, &[], 0, 10, 1, &gen)
        .unwrap();
    assert_eq!(schema_total, 1);
}

#[test]
fn scan_guard_refcounts_concurrent_scans_and_rescan_epoch_wakes_all_workers() {
    let store = MultiVolumeStore::default();
    assert!(!store.is_scanning());
    {
        let g1 = store.begin_scan();
        assert!(store.is_scanning());
        {
            let _g2 = store.begin_scan();
            assert!(store.is_scanning());
        }
        // g2 dropped, g1 still active
        assert!(store.is_scanning());
        drop(g1);
    }
    assert!(!store.is_scanning());

    // Epoch pattern ensures both simulated workers observe a single rescan bump
    let epoch = Arc::new(AtomicU64::new(0));
    let seen_c = Arc::new(AtomicU64::new(0));
    let seen_d = Arc::new(AtomicU64::new(0));
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let spawn_worker = |ep: Arc<AtomicU64>, seen: Arc<AtomicU64>, b: Arc<std::sync::Barrier>| {
        std::thread::spawn(move || {
            let local = ep.load(std::sync::atomic::Ordering::Acquire);
            b.wait();
            for _ in 0..50 {
                let cur = ep.load(std::sync::atomic::Ordering::Acquire);
                if cur != local {
                    seen.store(cur, std::sync::atomic::Ordering::Release);
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        })
    };
    let wc = spawn_worker(Arc::clone(&epoch), Arc::clone(&seen_c), Arc::clone(&barrier));
    let wd = spawn_worker(Arc::clone(&epoch), Arc::clone(&seen_d), Arc::clone(&barrier));
    barrier.wait();
    epoch.fetch_add(1, std::sync::atomic::Ordering::Release);
    wc.join().unwrap();
    wd.join().unwrap();
    assert_eq!(seen_c.load(std::sync::atomic::Ordering::Acquire), 1);
    assert_eq!(seen_d.load(std::sync::atomic::Ordering::Acquire), 1);
}

#[test]
fn multivolume_drive_path_queries_and_omit_bypass() {
    let dir = tempdir().unwrap();
    let root = 5u64;

    let c_items = vec![
        RawMftItem { frn: 20, parent_frn: root, name: "Windows".into(), is_dir: true },
        RawMftItem { frn: 21, parent_frn: 20, name: "System32".into(), is_dir: true },
        RawMftItem { frn: 22, parent_frn: 21, name: "notepad.exe".into(), is_dir: false },
        RawMftItem { frn: 23, parent_frn: root, name: "$Recycle.Bin".into(), is_dir: true },
        RawMftItem { frn: 24, parent_frn: 23, name: "deleted_doc.pdf".into(), is_dir: false },
        RawMftItem { frn: 25, parent_frn: root, name: "informe.pdf".into(), is_dir: false },
    ];
    let d_items = vec![
        RawMftItem { frn: 30, parent_frn: root, name: "Docs".into(), is_dir: true },
        RawMftItem { frn: 31, parent_frn: 30, name: "informe.pdf".into(), is_dir: false },
        RawMftItem { frn: 32, parent_frn: root, name: "Temp".into(), is_dir: true },
        RawMftItem { frn: 33, parent_frn: 32, name: "informe_tmp.pdf".into(), is_dir: false },
    ];
    let vol_c = VolumeStore::build_from_items(dir.path(), b'C', [1u8; 16], 1, 1, root, &c_items).unwrap();
    let vol_d = VolumeStore::build_from_items(dir.path(), b'D', [2u8; 16], 1, 1, root, &d_items).unwrap();

    let mut store = MultiVolumeStore::default();
    store.upsert_volume(vol_c);
    store.upsert_volume(vol_d);
    let gen = AtomicU64::new(1);
    let omit = vec![r"\$Recycle.Bin".to_string()];

    // C:\Windows\System32 notepad
    let (t1, r1) = store
        .query(r"C:\Windows\System32 notepad", FilterKind::All, SortColumn::None, SortOrder::Asc, &omit, 0, 10, 1, &gen)
        .unwrap();
    assert_eq!(t1, 1);
    assert_eq!(r1[0].name, "notepad.exe");
    assert_eq!(r1[0].drive, b'C');

    // D:\Docs (path-only without trailing slash)
    let (t2, r2) = store
        .query(r"D:\Docs", FilterKind::All, SortColumn::None, SortOrder::Asc, &omit, 0, 10, 1, &gen)
        .unwrap();
    assert_eq!(t2, 2);
    assert!(r2.iter().all(|r| r.drive == b'D'));

    // C: | D: informe
    let (t3, _) = store
        .query("C: | D: informe", FilterKind::All, SortColumn::Name, SortOrder::Asc, &omit, 0, 10, 1, &gen)
        .unwrap();
    assert_eq!(t3, 3);

    // !path:temp
    let (t4, _) = store
        .query("informe !path:temp", FilterKind::All, SortColumn::None, SortOrder::Asc, &omit, 0, 10, 1, &gen)
        .unwrap();
    assert_eq!(t4, 2);

    // Explicit path C:\$Recycle.Bin bypasses matching omit pattern
    let (t5, r5) = store
        .query(r"C:\$Recycle.Bin", FilterKind::All, SortColumn::None, SortOrder::Asc, &omit, 0, 10, 1, &gen)
        .unwrap();
    assert_eq!(t5, 2);
    assert!(r5.iter().any(|r| r.name == "deleted_doc.pdf"));

    // Without explicit path, $Recycle.Bin remains omitted
    let (t6, _) = store
        .query("deleted_doc", FilterKind::All, SortColumn::None, SortOrder::Asc, &omit, 0, 10, 1, &gen)
        .unwrap();
    assert_eq!(t6, 0);
}

#[test]
fn global_sort_merges_all_volumes_and_orders_unicode_naturally() {
    let dir = tempdir().unwrap();
    let root = 5u64;

    // D: inserted first intentionally to mimic real startup order where D: finishes before C:
    let d_items = vec![
        RawMftItem { frn: 100, parent_frn: root, name: "beta.txt".into(), is_dir: false },
        RawMftItem { frn: 101, parent_frn: root, name: "file10.txt".into(), is_dir: false },
        RawMftItem { frn: 102, parent_frn: root, name: "ZZZ_on_D.txt".into(), is_dir: false },
    ];
    let c_items = vec![
        RawMftItem { frn: 200, parent_frn: root, name: "alpha.txt".into(), is_dir: false },
        RawMftItem { frn: 201, parent_frn: root, name: "Álbum de cámara".into(), is_dir: true },
        RawMftItem { frn: 202, parent_frn: root, name: "file2.txt".into(), is_dir: false },
        RawMftItem { frn: 203, parent_frn: root, name: "zzz_on_C.txt".into(), is_dir: false },
    ];
    let vol_d = VolumeStore::build_from_items(dir.path(), b'D', [11u8; 16], 1, 1, root, &d_items).unwrap();
    let vol_c = VolumeStore::build_from_items(dir.path(), b'C', [12u8; 16], 1, 1, root, &c_items).unwrap();

    let mut store = MultiVolumeStore::default();
    store.upsert_volume(vol_d);
    store.upsert_volume(vol_c);
    let gen = AtomicU64::new(1);

    let (total_asc, rows_asc) = store
        .query("", FilterKind::All, SortColumn::Name, SortOrder::Asc, &[], 0, 20, 1, &gen)
        .unwrap();
    assert_eq!(total_asc, 7);
    let names_asc: Vec<&str> = rows_asc.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names_asc,
        vec![
            "Álbum de cámara",
            "alpha.txt",
            "beta.txt",
            "file2.txt",
            "file10.txt",
            "zzz_on_C.txt",
            "ZZZ_on_D.txt",
        ]
    );

    let (_, rows_desc) = store
        .query("", FilterKind::All, SortColumn::Name, SortOrder::Desc, &[], 0, 20, 1, &gen)
        .unwrap();
    assert_eq!(rows_desc[0].name, "ZZZ_on_D.txt");
    assert_eq!(rows_desc[1].name, "zzz_on_C.txt");

    // SortColumn::Type orders alphabetically across volumes (DIR before txt in Asc, reversed in Desc)
    let (_, type_asc) = store
        .query("", FilterKind::All, SortColumn::Type, SortOrder::Asc, &[], 0, 20, 1, &gen)
        .unwrap();
    assert_eq!(type_asc[0].name, "Álbum de cámara");
    assert!(type_asc[0].is_dir);
    assert_eq!(type_asc[1].name, "alpha.txt");

    let (_, type_desc) = store
        .query("", FilterKind::All, SortColumn::Type, SortOrder::Desc, &[], 0, 20, 1, &gen)
        .unwrap();
    assert_eq!(type_desc.last().unwrap().name, "Álbum de cámara");
}

#[test]
fn folder_child_count_handles_base_deletes_deltas_renames_and_stale_gen() {
    let dir = tempdir().unwrap();
    let guid = [21u8; 16];
    let root = (1u64 << 48) | 5;
    let folder_frn = (1u64 << 48) | 110;
    let sub_frn = (1u64 << 48) | 111;
    let file_keep_frn = (1u64 << 48) | 112;
    let file_del_frn = (1u64 << 48) | 113;
    let new_folder_frn = (1u64 << 48) | 150;

    let items = vec![
        RawMftItem { frn: folder_frn, parent_frn: root, name: "Proyectos".into(), is_dir: true },
        RawMftItem { frn: sub_frn, parent_frn: folder_frn, name: "Sub".into(), is_dir: true },
        RawMftItem { frn: file_keep_frn, parent_frn: folder_frn, name: "keep.rs".into(), is_dir: false },
        RawMftItem { frn: file_del_frn, parent_frn: folder_frn, name: "del.rs".into(), is_dir: false },
    ];
    let mut vol =
        VolumeStore::build_from_items(dir.path(), b'C', guid, 1, 10, root, &items).unwrap();
    let base_folder_idx = vol.mft_map.lookup(folder_frn).unwrap();
    assert_eq!(vol.count_direct_children(base_folder_idx), (2, 1));

    // Delete one base file and add one delta file + one new delta folder
    vol.apply_usn(UsnAction::Delete, file_del_frn, folder_frn, "del.rs".into(), false, 11);
    vol.apply_usn(UsnAction::Create, (1u64 << 48) | 114, folder_frn, "added.md".into(), false, 12);
    vol.apply_usn(UsnAction::Create, new_folder_frn, root, "Nueva".into(), true, 13);
    vol.apply_usn(UsnAction::Create, (1u64 << 48) | 151, new_folder_frn, "x.txt".into(), false, 14);
    assert_eq!(vol.count_direct_children(base_folder_idx), (2, 1));

    // Rename base folder into deltas -> renamed folder MUST still count its old base children + deltas!
    vol.apply_usn(UsnAction::Rename, folder_frn, root, "Proyectos_Renamed".into(), true, 15);
    let mut store = MultiVolumeStore::default();
    store.upsert_volume(vol);
    let gen = store.index_gen;
    let active_gen = AtomicU64::new(1);
    let (_, rows) = store
        .query("Proyectos_Renamed", FilterKind::All, SortColumn::None, SortOrder::Asc, &[], 0, 10, 1, &active_gen)
        .unwrap();
    let renamed_idx = rows[0].entry_idx;
    assert_eq!(store.count_folder_children(b'C', renamed_idx, gen), Some((2, 1)));

    // Stale index_gen rejected
    assert_eq!(store.count_folder_children(b'C', renamed_idx, gen + 99), None);

    // New delta folder count
    let (_, nrows) = store
        .query("Nueva", FilterKind::All, SortColumn::None, SortOrder::Asc, &[], 0, 10, 1, &active_gen)
        .unwrap();
    assert_eq!(store.count_folder_children(b'C', nrows[0].entry_idx, gen), Some((1, 0)));
}

#[test]
fn export_query_streams_without_cancelling_ui_queries() {
    let dir = tempdir().unwrap();
    let root = (1u64 << 48) | 5;
    let items: Vec<RawMftItem> = (0..1_200u64)
        .map(|i| RawMftItem {
            frn: 100 + i,
            parent_frn: root,
            name: format!("doc_{i:04}.txt"),
            is_dir: false,
        })
        .collect();
    let vol = VolumeStore::build_from_items(dir.path(), b'D', [31u8; 16], 1, 1, root, &items).unwrap();
    let mut multi = MultiVolumeStore::default();
    multi.upsert_volume(vol);

    let store = Arc::new(RwLock::new(multi));
    let stop = Arc::new(AtomicBool::new(false));
    let ctx = ServerContext::new(store, Arc::clone(&stop), Duration::from_secs(60), Arc::new(|| {}));

    let pipe_name = format!(r"\\.\pipe\ntfs_export_test_{}", std::process::id());
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let srv_pipe = pipe_name.clone();
    let srv_ctx = Arc::clone(&ctx);
    let srv_handle = std::thread::spawn(move || {
        let _ = run_pipe_server(srv_pipe, None, srv_ctx, Some(ready_tx));
    });
    ready_rx.recv_timeout(Duration::from_secs(3)).unwrap();

    // Open UI connection and Export connection concurrently (retry briefly while server creates 2nd instance)
    let mut ui_client = OpenOptions::new().read(true).write(true).open(&pipe_name).unwrap();
    let mut ex_client = loop {
        match OpenOptions::new().read(true).write(true).open(&pipe_name) {
            Ok(f) => break f,
            Err(e) if e.raw_os_error() == Some(231) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => panic!("failed to open export pipe: {e}"),
        }
    };

    write_frame(
        &mut ex_client,
        &ClientRequest::ExportQuery {
            text: ".txt".into(),
            filter: FilterKind::All,
            omit_patterns: vec![],
            max_rows: 100_000,
        },
    )
    .unwrap();
    write_frame(
        &mut ui_client,
        &ClientRequest::Query {
            gen_id: 77,
            text: "doc_0005".into(),
            offset: 0,
            limit: 10,
            filter: FilterKind::All,
            sort_col: SortColumn::None,
            sort_order: SortOrder::Asc,
            omit_patterns: vec![],
        },
    )
    .unwrap();

    let mut exported = 0usize;
    loop {
        match read_frame::<_, ServiceEvent>(&mut ex_client).unwrap() {
            ServiceEvent::ExportChunk { rows, done } => {
                exported += rows.len();
                if done {
                    break;
                }
            }
            other => panic!("unexpected export frame: {other:?}"),
        }
    }
    assert_eq!(exported, 1_200);

    match read_frame::<_, ServiceEvent>(&mut ui_client).unwrap() {
        ServiceEvent::QueryResult { gen_id: 77, total_matches: 1, rows } => {
            assert_eq!(rows[0].name, "doc_0005.txt");
        }
        other => panic!("unexpected ui frame: {other:?}"),
    }

    drop(ui_client);
    drop(ex_client);
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = srv_handle.join();
}
