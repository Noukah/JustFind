use file_index_core::format::{
    read_mft_map, write_index, write_mft_map, Entry, FormatError, IndexBuildInput, MftMap,
    MftMapData, MmapIndex, SparseMftEntry, DENSE_EMPTY_SENTINEL, ENTRY_FLAG_DIR, MAX_PATH_DEPTH,
    ROOT_PARENT_IDX,
};
use file_index_core::ipc::{
    read_frame, write_frame, ClientRequest, FilterKind, IpcError, ResultRow, ServiceEvent,
    SortColumn, SortOrder, MAX_FRAME_BYTES,
};
use file_index_core::query::{scan_mmap_index, Query};
use std::io::Cursor;
use std::sync::atomic::AtomicU64;
use tempfile::tempdir;

fn make_sample_index() -> (Vec<Entry>, Vec<u8>) {
    let mut entries = Vec::new();
    let mut names = Vec::new();

    let mut push = |parent_idx: u32, name: &str, is_dir: bool| -> u32 {
        let off = names.len() as u32;
        names.extend_from_slice(name.as_bytes());
        names.push(0);
        let idx = entries.len() as u32;
        entries.push(Entry {
            parent_idx,
            name_offset: off,
            name_len: name.len() as u16,
            flags: if is_dir { ENTRY_FLAG_DIR } else { 0 },
        });
        idx
    };

    let root = push(ROOT_PARENT_IDX, "", true);
    let users = push(root, "Users", true);
    let docs = push(users, "Documentos", true);
    push(docs, "informe_anual.pdf", false);
    push(docs, "Nota_Español_ñ.txt", false);
    push(docs, "main.rs", false);
    push(docs, "Cargo.toml", false);
    push(users, "Proyectos", true);

    (entries, names)
}

#[test]
fn index_roundtrip_and_path_reconstruction() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("index_c.bin");
    let (entries, names) = make_sample_index();
    write_index(
        &path,
        &IndexBuildInput {
            volume_guid: [7u8; 16],
            usn_journal_id: 42,
            last_usn: 999,
            root_entry_idx: 0,
            drive_letter: b'C',
            entries: &entries,
            names_blob: &names,
        },
    )
    .unwrap();

    let mmap = MmapIndex::open(&path).unwrap();
    assert_eq!(mmap.header().entry_count, entries.len() as u32);
    assert_eq!(mmap.header().usn_journal_id, 42);
    assert_eq!(mmap.header().last_usn, 999);
    assert_eq!(mmap.entry_name(3), Some("informe_anual.pdf"));

    let mut parent = String::new();
    mmap.reconstruct_parent_path(3, &mut parent);
    assert_eq!(parent, r"C:\Users\Documentos");

    mmap.reconstruct_parent_path(1, &mut parent);
    assert_eq!(parent, r"C:\");

    let off = mmap.entries()[5].name_offset;
    assert_eq!(mmap.offset_to_entry_idx(off), Some(5));
}

#[test]
fn index_corruption_detection() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("corrupt.bin");
    let (entries, names) = make_sample_index();
    write_index(
        &path,
        &IndexBuildInput {
            volume_guid: [1u8; 16],
            usn_journal_id: 1,
            last_usn: 10,
            root_entry_idx: 0,
            drive_letter: b'C',
            entries: &entries,
            names_blob: &names,
        },
    )
    .unwrap();

    let mut bytes = std::fs::read(&path).unwrap();
    // Flip a byte in names_blob -> checksum mismatch
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    std::fs::write(&path, &bytes).unwrap();
    assert!(matches!(
        MmapIndex::open(&path),
        Err(FormatError::ChecksumMismatch { .. })
    ));

    // Truncated file
    std::fs::write(&path, &bytes[..20]).unwrap();
    assert!(matches!(MmapIndex::open(&path), Err(FormatError::Truncated)));

    // Bad magic
    bytes[0] = b'X';
    std::fs::write(&path, &bytes).unwrap();
    assert!(matches!(
        MmapIndex::open(&path),
        Err(FormatError::InvalidMagic)
    ));
}

#[test]
fn reconstruct_path_guards_against_cycles() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("cycle.bin");
    let mut names = Vec::new();
    let off0 = 0u32;
    names.extend_from_slice(b"loopA\0");
    let off1 = names.len() as u32;
    names.extend_from_slice(b"loopB\0");
    let entries = vec![
        Entry {
            parent_idx: 1,
            name_offset: off0,
            name_len: 5,
            flags: ENTRY_FLAG_DIR,
        },
        Entry {
            parent_idx: 0,
            name_offset: off1,
            name_len: 5,
            flags: ENTRY_FLAG_DIR,
        },
    ];
    write_index(
        &path,
        &IndexBuildInput {
            volume_guid: [0; 16],
            usn_journal_id: 1,
            last_usn: 1,
            root_entry_idx: 0,
            drive_letter: b'D',
            entries: &entries,
            names_blob: &names,
        },
    )
    .unwrap();

    let mmap = MmapIndex::open(&path).unwrap();
    let mut out = String::new();
    mmap.reconstruct_parent_path(0, &mut out);
    assert!(out.starts_with(r"D:\"));
    assert_eq!(out.matches('\\').count(), MAX_PATH_DEPTH);
}

#[test]
fn mft_map_dense_and_sparse_roundtrip() {
    let dir = tempdir().unwrap();
    let dense_path = dir.path().join("mft_dense.bin");
    let dense = MftMap {
        usn_journal_id: 77,
        last_usn: 1234,
        data: MftMapData::Dense {
            indices: vec![DENSE_EMPTY_SENTINEL, 10, DENSE_EMPTY_SENTINEL, 25],
            seqs: vec![0, 3, 0, 5],
        },
    };
    write_mft_map(&dense_path, &dense).unwrap();
    let loaded = read_mft_map(&dense_path).unwrap();
    assert_eq!(loaded, dense);
    assert_eq!(loaded.lookup((3u64 << 48) | 1), Some(10));
    assert_eq!(loaded.lookup((4u64 << 48) | 1), None); // wrong seq
    assert_eq!(loaded.lookup(2), None);

    let sparse_path = dir.path().join("mft_sparse.bin");
    let sparse = MftMap {
        usn_journal_id: 88,
        last_usn: 5678,
        data: MftMapData::Sparse {
            entries: vec![
                SparseMftEntry {
                    frn: (1u64 << 48) | 100,
                    entry_idx: 7,
                    _pad: 0,
                },
                SparseMftEntry {
                    frn: (2u64 << 48) | 999999,
                    entry_idx: 42,
                    _pad: 0,
                },
            ],
        },
    };
    write_mft_map(&sparse_path, &sparse).unwrap();
    let loaded_s = read_mft_map(&sparse_path).unwrap();
    assert_eq!(loaded_s, sparse);
    assert_eq!(loaded_s.lookup((2u64 << 48) | 999999), Some(42));
}

#[test]
fn query_syntax_precedence_unicode_and_cancellation() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("q.bin");
    let (entries, names) = make_sample_index();
    write_index(
        &path,
        &IndexBuildInput {
            volume_guid: [2u8; 16],
            usn_journal_id: 1,
            last_usn: 1,
            root_entry_idx: 0,
            drive_letter: b'C',
            entries: &entries,
            names_blob: &names,
        },
    )
    .unwrap();
    let mmap = MmapIndex::open(&path).unwrap();
    let gen = AtomicU64::new(1);

    // ext:rs;toml
    let q = Query::parse("ext:rs;toml", FilterKind::All);
    let r = scan_mmap_index(&mmap, &q, 1, &gen);
    assert!(!r.cancelled);
    assert_eq!(r.matches, vec![5, 6]);

    // OR binds tighter than AND: "informe|nota .pdf" -> matches informe_anual.pdf only
    let q = Query::parse("informe|nota .pdf", FilterKind::All);
    let r = scan_mmap_index(&mmap, &q, 1, &gen);
    assert_eq!(r.matches, vec![3]);

    // Unicode case-insensitive
    let q = Query::parse("ESPAÑOL", FilterKind::All);
    let r = scan_mmap_index(&mmap, &q, 1, &gen);
    assert_eq!(r.matches, vec![4]);

    // case: sensitive
    let q = Query::parse("case:Cargo", FilterKind::All);
    assert_eq!(scan_mmap_index(&mmap, &q, 1, &gen).matches, vec![6]);
    let q = Query::parse("case:cargo", FilterKind::All);
    assert!(scan_mmap_index(&mmap, &q, 1, &gen).matches.is_empty());

    // Wildcard + negation
    let q = Query::parse("*.txt !informe", FilterKind::All);
    assert_eq!(scan_mmap_index(&mmap, &q, 1, &gen).matches, vec![4]);

    // folder: filter
    let q = Query::parse("folder: proy", FilterKind::All);
    assert_eq!(scan_mmap_index(&mmap, &q, 1, &gen).matches, vec![7]);

    // Unclosed quote treated as literal
    let q = Query::parse("\"informe_anual", FilterKind::All);
    assert_eq!(scan_mmap_index(&mmap, &q, 1, &gen).matches, vec![3]);

    // Empty query check
    assert!(Query::parse("   ", FilterKind::All).is_empty());

    // Cooperative cancellation
    gen.store(2, std::sync::atomic::Ordering::Relaxed);
    let r = scan_mmap_index(&mmap, &q, 1, &gen);
    assert!(r.cancelled);
}

#[test]
fn ipc_frame_roundtrip_and_limit() {
    let req = ClientRequest::Query {
        gen_id: 9,
        text: "main.rs".into(),
        offset: 0,
        limit: 50,
        filter: FilterKind::FilesOnly,
        sort_col: SortColumn::Name,
        sort_order: SortOrder::Asc,
        omit_patterns: vec![r"\Temp".into(), ".tmp".into()],
    };
    let mut buf = Vec::new();
    write_frame(&mut buf, &req).unwrap();
    let mut cur = Cursor::new(buf);
    let decoded: ClientRequest = read_frame(&mut cur).unwrap();
    assert_eq!(decoded, req);

    let ev = ServiceEvent::QueryResult {
        gen_id: 9,
        total_matches: 1,
        rows: vec![ResultRow {
            drive: b'C',
            entry_idx: 5,
            name: "main.rs".into(),
            parent_path: r"C:\Users\Documentos".into(),
            is_dir: false,
        }],
    };
    let mut buf2 = Vec::new();
    write_frame(&mut buf2, &ev).unwrap();
    let decoded_ev: ServiceEvent = read_frame(&mut Cursor::new(buf2)).unwrap();
    assert_eq!(decoded_ev, ev);

    // Oversized frame rejected
    let huge_len = ((MAX_FRAME_BYTES + 1) as u32).to_le_bytes();
    let err = read_frame::<_, ClientRequest>(&mut Cursor::new(huge_len));
    assert!(matches!(err, Err(IpcError::FrameTooLarge(_))));
}

#[test]
fn relevance_ranking_orders_prefix_and_user_folders_first() {
    use file_index_core::relevance::classify_match_relevance;

    let chat_img =
        classify_match_relevance("ChatGPT Image 2026.png", r"C:\Users\Blue\Pictures", false, "chat");
    let chat_exe =
        classify_match_relevance("ChatGPT.exe", r"C:\Program Files\ChatGPT", false, "chat");
    let xbox_host = classify_match_relevance(
        "Xbox Party Chat Host.exe",
        r"C:\Program Files\Xbox",
        false,
        "chat",
    );
    let chat_js_nm = classify_match_relevance(
        "chat.js",
        r"C:\Users\Blue\project\node_modules\pkg",
        false,
        "chat",
    );
    let chat_dir =
        classify_match_relevance("ChatGPT", r"C:\Users\Blue\Documents", true, "chat");
    let chat_dll =
        classify_match_relevance("ChatGPT_core.dll", r"C:\Program Files\ChatGPT", false, "chat");

    assert!(chat_img.is_strong_top_hit());
    assert!(!chat_img.is_weak());
    assert!(!chat_dir.is_strong_top_hit());
    assert!(chat_js_nm.is_weak());
    assert!(chat_dll.is_weak());

    // Exact additive score order: personal image > exe > word-boundary > chat.js in node_modules > folder at bottom
    assert!(chat_img.score > chat_exe.score);
    assert!(chat_exe.score > xbox_host.score);
    assert!(xbox_host.score > chat_js_nm.score);
    assert!(chat_js_nm.score > chat_dir.score);
    assert!(chat_img.score > chat_dll.score);
}

#[test]
fn extended_filter_categories_match_expected_extensions() {
    assert!(Query::parse("", FilterKind::Images).matches("foto.png", false));
    assert!(!Query::parse("", FilterKind::Images).matches("foto.png", true));
    assert!(!Query::parse("", FilterKind::Images).matches("nota.pdf", false));
    assert!(Query::parse("", FilterKind::Documents).matches("nota.pdf", false));
    assert!(Query::parse("", FilterKind::Media).matches("video.mp4", false));
    assert!(Query::parse("", FilterKind::Archives).matches("backup.7z", false));
    assert!(Query::parse("", FilterKind::Code).matches("main.rs", false));
    assert!(Query::parse("", FilterKind::Executables).matches("setup.exe", false));
    assert!(Query::parse("", FilterKind::FoldersOnly).matches("Proyectos", true));
    assert!(!Query::parse("", FilterKind::FoldersOnly).matches("main.rs", false));
}
