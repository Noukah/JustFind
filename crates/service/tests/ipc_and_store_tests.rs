use everything_core::ipc::{
    read_frame, write_frame, ClientRequest, FilterKind, ServiceEvent, SortColumn, SortOrder,
    MAX_FRAME_BYTES,
};
use everything_service::ntfs_parse::{
    classify_usn_reason, encode_usn_v2_record, parse_usn_v2_buffer, ParsedUsnRecord, UsnAction,
    USN_REASON_CLOSE, USN_REASON_DATA_OVERWRITE, USN_REASON_FILE_CREATE, USN_REASON_FILE_DELETE,
    USN_REASON_RENAME_NEW_NAME, USN_REASON_RENAME_OLD_NAME,
};
use everything_service::pipe_server::{run_pipe_server, ServerContext};
use everything_service::store::{MultiVolumeStore, RawMftItem, VolumeStore};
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

    let pipe_name = format!(r"\\.\pipe\rust_everything_test_{}", std::process::id());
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
