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

#[test]
fn drive_and_path_queries_parse_and_match_accurately() {
    // Exact drive tokens and lowercase normalization
    let q_c = Query::parse("C:", FilterKind::All);
    assert!(!q_c.is_empty());
    assert_eq!(q_c.required_drive(), Some(b'C'));
    assert!(!q_c.has_path_clauses() || !q_c.has_positive_path_clause());
    assert!(!q_c.has_name_terms());
    assert!(q_c.matches_entry(b'C', r"C:\Windows", "notepad.exe", false));
    assert!(!q_c.matches_entry(b'D', r"D:\Windows", "notepad.exe", false));

    let q_c_lower = Query::parse("c:", FilterKind::All);
    assert_eq!(q_c_lower.required_drive(), Some(b'C'));

    let q_c_slash = Query::parse(r"C:\", FilterKind::All);
    assert_eq!(q_c_slash.required_drive(), Some(b'C'));
    assert!(!q_c_slash.has_positive_path_clause());

    // Directory path without trailing slash + filename token (CUJ 1)
    let q_notepad = Query::parse(r"C:\Windows\System32 notepad", FilterKind::All);
    assert_eq!(q_notepad.required_drive(), Some(b'C'));
    assert!(q_notepad.has_positive_path_clause());
    assert!(q_notepad.has_name_terms());
    assert!(q_notepad.matches_name_prefilter("notepad.exe", false));
    assert!(q_notepad.matches_entry(b'C', r"C:\Windows\System32", "notepad.exe", false));
    assert!(!q_notepad.matches_entry(b'C', r"C:\Users\Blue", "notepad.exe", false));
    assert!(!q_notepad.matches_entry(b'D', r"D:\Windows\System32", "notepad.exe", false));

    // Trailing slash vs no trailing slash
    let q_no_slash = Query::parse(r"D:\Proyectos", FilterKind::All);
    assert_eq!(q_no_slash.required_drive(), Some(b'D'));
    assert!(q_no_slash.matches_entry(b'D', r"D:\", "Proyectos", true));
    assert!(q_no_slash.matches_entry(b'D', r"D:\Proyectos", "main.rs", false));
    assert!(!q_no_slash.matches_entry(b'C', r"C:\Proyectos", "main.rs", false));

    let q_with_slash = Query::parse(r"D:\Proyectos\", FilterKind::All);
    assert!(!q_with_slash.matches_entry(b'D', r"D:\", "Proyectos", true));
    assert!(q_with_slash.matches_entry(b'D', r"D:\Proyectos", "main.rs", false));
    assert!(!q_with_slash.matches_entry(b'D', r"D:\Proyectos2", "main.rs", false));

    // Relative path with forward slash
    let q_rel = Query::parse("docs/contrato", FilterKind::All);
    assert_eq!(q_rel.required_drive(), None);
    assert!(q_rel.has_positive_path_clause());
    assert!(!q_rel.has_name_terms());
    assert!(q_rel.matches_entry(b'C', r"C:\Users\Blue\docs", "contrato.pdf", false));
    assert!(q_rel.matches_entry(b'D', r"D:\docs\contrato", "v1.pdf", false));
    assert!(!q_rel.matches_entry(b'C', r"C:\Users\Blue\other", "contrato.pdf", false));

    // Quoted path with spaces
    let q_quoted = Query::parse(r#""C:\Program Files\App""#, FilterKind::All);
    assert_eq!(q_quoted.required_drive(), Some(b'C'));
    assert!(q_quoted.matches_entry(b'C', r"C:\Program Files\App", "app.exe", false));
    assert!(!q_quoted.matches_entry(b'C', r"C:\Program Files (x86)\App", "app.exe", false));

    // Explicit path: and negation !path:
    let q_path = Query::parse("path:users !path:temp", FilterKind::All);
    assert!(q_path.has_positive_path_clause());
    assert_eq!(q_path.explicit_path_patterns(), vec!["users"]);
    assert!(q_path.matches_entry(b'C', r"C:\Users\Blue\Docs", "a.txt", false));
    assert!(!q_path.matches_entry(b'C', r"C:\Users\Blue\AppData\Local\Temp", "a.txt", false));

    // Disjunction across drives: C: | D: informe
    let q_or = Query::parse("C: | D: informe", FilterKind::All);
    assert_eq!(q_or.required_drive(), None);
    assert!(q_or.has_name_terms());
    assert!(q_or.matches_entry(b'C', r"C:\Docs", "informe.pdf", false));
    assert!(q_or.matches_entry(b'D', r"D:\Docs", "informe.pdf", false));
    assert!(!q_or.matches_entry(b'E', r"E:\Docs", "informe.pdf", false));
    assert!(!q_or.matches_entry(b'C', r"C:\Docs", "otro.pdf", false));

    // Disjunction of absolute paths on different drives
    let q_or_abs = Query::parse(r"C:\Windows\System32 | D:\Tools", FilterKind::All);
    assert_eq!(q_or_abs.required_drive(), None);
    assert!(q_or_abs.matches_entry(b'C', r"C:\Windows\System32", "cmd.exe", false));
    assert!(q_or_abs.matches_entry(b'D', r"D:\Tools", "rg.exe", false));
    assert!(!q_or_abs.matches_entry(b'C', r"C:\Tools", "rg.exe", false));

    // Negated drive
    let q_neg_drive = Query::parse("!C: informe", FilterKind::All);
    assert_eq!(q_neg_drive.required_drive(), None);
    assert!(!q_neg_drive.matches_entry(b'C', r"C:\Docs", "informe.pdf", false));
    assert!(q_neg_drive.matches_entry(b'D', r"D:\Docs", "informe.pdf", false));
}

#[test]
fn relevance_scoped_skips_noisy_penalty_and_ignores_path_tokens() {
    use file_index_core::relevance::{
        classify_match_relevance_scoped, score_name_only, score_path_for_query, score_path_only,
    };

    assert_eq!(score_path_only(r"C:\Windows\System32"), (-55, 2));
    assert_eq!(score_path_for_query(r"C:\Windows\System32", true), (0, 1));
    assert_eq!(
        score_path_for_query(r"C:\Users\Blue\AppData\Documents", true),
        (40, 0)
    );

    let scoped = classify_match_relevance_scoped(
        "notepad.exe",
        r"C:\Windows\System32",
        false,
        r"C:\Windows\System32 notepad",
        true,
    );
    assert_eq!(scoped.path_penalty, 1);
    assert!(!scoped.is_weak());

    // Slash-separated path token and negated token must not be chosen as `first_token`
    let (_, tier_slash, _) = score_name_only("enero.pdf", false, "D: facturas/2026 .pdf");
    let (_, tier_plain, _) = score_name_only("enero.pdf", false, ".pdf");
    assert_eq!(tier_slash, tier_plain);

    let (_, tier_neg, _) = score_name_only("informe.pdf", false, "!temp informe");
    assert_eq!(tier_neg, 0);
}

#[test]
fn diacritic_folding_wildcard_fast_path_and_multi_token_relevance() {
    use file_index_core::relevance::{classify_match_relevance, QueryScorer};
    use file_index_core::text::{cmp_natural_folded, first_sort_key};
    use std::cmp::Ordering;

    // Diacritic-insensitive matching (Spanish accents & ñ)
    assert!(Query::parse("album", FilterKind::All).matches("Álbum de cámara", true));
    assert!(Query::parse("imagenes", FilterKind::All).matches("Imágenes", true));
    assert!(Query::parse("nino", FilterKind::All).matches("niño_feliz.png", false));
    assert!(Query::parse("espanol", FilterKind::All).matches("Nota_Español_ñ.txt", false));
    assert!(Query::parse("album", FilterKind::All).matches_entry(
        b'D',
        r"D:\OneDrive\Imágenes",
        "Álbum",
        true
    ));
    assert!(Query::parse("path:imagenes", FilterKind::All).matches_entry(
        b'D',
        r"D:\OneDrive\Imágenes",
        "foto.png",
        false
    ));

    // Precompiled wildcard matching (ASCII fast path + Unicode)
    assert!(Query::parse("*.png", FilterKind::All).matches("ChatGPT_2026.PNG", false));
    assert!(Query::parse("foto_?.jpg", FilterKind::All).matches("foto_1.jpg", false));
    assert!(!Query::parse("foto_?.jpg", FilterKind::All).matches("foto_12.jpg", false));
    assert!(Query::parse("*nino*.png", FilterKind::All).matches("mi_niño_feliz.png", false));

    // Repo/SDK internal markdown docs must lose to personal OneDrive/Pictures ChatGPT images
    let chat_img = classify_match_relevance(
        "ChatGPT Image 14 may 2026.png",
        r"D:\OneDrive\Imágenes\Fondos de pantalla",
        false,
        "chat",
    );
    let flutter_md = classify_match_relevance(
        "Chat.md",
        r"D:\src\flutter\docs\contributing",
        false,
        "chat",
    );
    assert!(
        chat_img.score > flutter_md.score,
        "expected ChatGPT Image ({}) > flutter Chat.md ({})",
        chat_img.score,
        flutter_md.score
    );

    // Multi-token scoring rewards files matching extra tokens at word boundaries
    let scorer = QueryScorer::new("chat image");
    let mut scratch = String::new();
    let (s_both, _, _) = scorer.score_name("ChatGPT Image.png", false, &mut scratch);
    let (s_mid, _, _) = scorer.score_name("ChatGPT myimage.png", false, &mut scratch);
    assert!(s_both > s_mid);

    // Zero-alloc natural comparison & monotonic first_sort_key buckets
    assert_eq!(cmp_natural_folded("file2.txt", "file10.txt"), Ordering::Less);
    assert_eq!(cmp_natural_folded("file02.txt", "file2.txt"), Ordering::Less);
    assert_eq!(cmp_natural_folded("Álbum", "alpha"), Ordering::Less);
    assert_eq!(first_sort_key("Álbum"), first_sort_key("alpha"));
    assert_eq!(first_sort_key("2.txt"), first_sort_key("10.txt"));
    assert!(first_sort_key("alpha") < first_sort_key("beta"));
}

#[test]
fn ipc_v13_v14_roundtrip_folder_count_and_export() {
    let req_fc = ClientRequest::FolderChildCount {
        req_id: 42,
        drive: b'C',
        entry_idx: 123,
        index_gen: 7,
    };
    let mut buf = Vec::new();
    write_frame(&mut buf, &req_fc).unwrap();
    let decoded_req: ClientRequest = read_frame(&mut Cursor::new(&buf)).unwrap();
    assert_eq!(decoded_req, req_fc);

    let ev_fc = ServiceEvent::FolderChildCountReply {
        req_id: 42,
        drive: b'C',
        entry_idx: 123,
        index_gen: 7,
        files: 19,
        dirs: 4,
    };
    buf.clear();
    write_frame(&mut buf, &ev_fc).unwrap();
    let decoded_ev: ServiceEvent = read_frame(&mut Cursor::new(&buf)).unwrap();
    assert_eq!(decoded_ev, ev_fc);

    let req_ex = ClientRequest::ExportQuery {
        text: "docs/contrato .pdf".into(),
        filter: FilterKind::Documents,
        omit_patterns: vec!["$Recycle.Bin".into()],
        max_rows: 100_000,
    };
    buf.clear();
    write_frame(&mut buf, &req_ex).unwrap();
    let decoded_ex: ClientRequest = read_frame(&mut Cursor::new(&buf)).unwrap();
    assert_eq!(decoded_ex, req_ex);

    let ev_ex = ServiceEvent::ExportChunk {
        rows: vec![ResultRow {
            drive: b'D',
            entry_idx: 5,
            name: "contrato.pdf".into(),
            parent_path: r"D:\Docs".into(),
            is_dir: false,
        }],
        done: false,
    };
    buf.clear();
    write_frame(&mut buf, &ev_ex).unwrap();
    let decoded_chunk: ServiceEvent = read_frame(&mut Cursor::new(&buf)).unwrap();
    assert_eq!(decoded_chunk, ev_ex);
}
