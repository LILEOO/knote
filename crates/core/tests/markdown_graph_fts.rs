use std::fs;
use std::sync::Arc;
use std::time::Instant;

use knote_core::{CoreError, MarkdownGraphEngine, PathGuard, VaultService};
use tempfile::TempDir;

fn make_graph_fixture_vault() -> TempDir {
    let dir = TempDir::new().expect("create temp vault");
    let root = dir.path();

    fs::create_dir_all(root.join("2026平台迁移")).unwrap();
    fs::write(
        root.join("2026平台迁移/4. 现场对接与陈工沟通录音.md"),
        "---\ntitle: 现场对接与陈工沟通录音\ntags:\n  - 迁移\n  - 录音\n---\n# 4. 现场对接与陈工沟通录音\n\n**我** `00:17`\n他这个网站，是不是有个后台呀？\n\n**陈工** `00:24`\n对，后台域名切换完成后我们统一对接星辰接口。\n",
    )
    .unwrap();

    fs::create_dir_all(root.join("wiki")).unwrap();
    fs::write(
        root.join("wiki/index.md"),
        "# Wiki Index\n\n参考 [[4. 现场对接与陈工沟通录音|现场录音]] 以及 [[2026平台迁移/4. 现场对接与陈工沟通录音]]。\n\n还有不存在的 [[待补充概念]]。\n\n代码块里忽略：`[[忽略我]]`\n\n```\n[[代码块内忽略]]\n```\n",
    )
    .unwrap();

    fs::create_dir_all(root.join("notes")).unwrap();
    fs::write(
        root.join("notes/个人回忆.md"),
        "# 个人回忆\n\n只读保护区反向引用 [[4. 现场对接与陈工沟通录音]]。\n",
    )
    .unwrap();

    // Invalid UTF-8 markdown file: must be skipped gracefully without panicking.
    fs::write(root.join("bad.md"), [0xff, 0xfe, 0x80, 0x81]).unwrap();

    // Hard-deny secret directory: must NEVER be indexed or searchable.
    fs::create_dir_all(root.join("秘钥存储")).unwrap();
    fs::write(
        root.join("秘钥存储/api-token.md"),
        "# api-token\n\nSECRET_API_TOKEN=should-never-be-indexed api-token\n",
    )
    .unwrap();

    // Malformed YAML frontmatter: must not fail indexing.
    fs::write(
        root.join("broken-yaml.md"),
        "---\ntitle: [unclosed\nfoo: : bar\n---\n# 损坏头部依然可搜\n\n正文关键词：鲁棒性校验。\n",
    )
    .unwrap();

    dir
}

#[test]
fn full_reindex_handles_cjk_bad_utf8_hard_deny_and_backlinks() {
    let vault = make_graph_fixture_vault();
    let shadow_dir = TempDir::new().unwrap();
    let shadow_db = shadow_dir.path().join("shadow.sqlite");

    let guard = Arc::new(PathGuard::new(vault.path().to_path_buf(), vec![], vec![]).unwrap());
    let engine = MarkdownGraphEngine::open(&shadow_db, Arc::clone(&guard)).expect("open engine");

    let stats = engine.full_reindex().expect("full_reindex must succeed");
    assert_eq!(stats.skipped_invalid_utf8, 1, "expected bad.md to be skipped");
    assert!(stats.indexed_files >= 4, "expected valid markdown notes indexed: {stats:?}");
    assert!(stats.skipped_denied >= 1, "expected 秘钥存储 to be skipped: {stats:?}");

    // 2-char CJK query must hit with snippet in <50ms.
    let t0 = Instant::now();
    let hits = engine
        .search_lexical("陈工", None, &[])
        .expect("search 陈工");
    let elapsed = t0.elapsed();
    assert!(
        elapsed.as_millis() < 50,
        "2-char CJK search took too long: {elapsed:?}"
    );
    assert!(
        hits.iter()
            .any(|h| h.path == "2026平台迁移/4. 现场对接与陈工沟通录音.md" && h.snippet.contains("陈工")),
        "expected hit with 陈工 snippet, got: {hits:?}"
    );

    // 3+ char CJK phrase search via FTS5 trigram.
    let phrase_hits = engine
        .search_lexical("星辰接口", None, &[])
        .expect("search 星辰接口");
    assert_eq!(phrase_hits.len(), 1);
    assert_eq!(
        phrase_hits[0].path,
        "2026平台迁移/4. 现场对接与陈工沟通录音.md"
    );

    // Malformed YAML note must still be searchable.
    let yaml_hits = engine
        .search_lexical("鲁棒性", None, &[])
        .expect("search broken-yaml");
    assert!(yaml_hits.iter().any(|h| h.path == "broken-yaml.md"));

    // Scope filter restricts hits to directory prefix.
    let scoped_empty = engine
        .search_lexical("星辰接口", Some("wiki"), &[])
        .expect("scoped search wiki");
    assert!(
        scoped_empty.is_empty(),
        "expected no 星辰接口 hits under wiki/: {scoped_empty:?}"
    );
    let scoped_handover = engine
        .search_lexical("陈工", Some("2026平台迁移"), &[])
        .expect("scoped search handover");
    assert_eq!(scoped_handover.len(), 1);
    assert_eq!(
        scoped_handover[0].path,
        "2026平台迁移/4. 现场对接与陈工沟通录音.md"
    );

    // Synonyms broaden recall.
    let syn_hits = engine
        .search_lexical("不存在的词XYZ", None, &["星辰".into()])
        .expect("synonym search");
    assert!(syn_hits
        .iter()
        .any(|h| h.path == "2026平台迁移/4. 现场对接与陈工沟通录音.md"));

    // Hard-deny content MUST return 0 hits.
    let secret_hits = engine
        .search_lexical("api-token", None, &[])
        .expect("search api-token");
    assert!(
        secret_hits.is_empty(),
        "hard-deny secret leaked into search index: {secret_hits:?}"
    );

    // Link graph: backlinks include wiki/index.md (with exact line/raw_target) & protected notes/个人回忆.md.
    let target_links = engine
        .get_links("2026平台迁移/4. 现场对接与陈工沟通录音.md")
        .expect("get target links");
    let wiki_bl = target_links
        .backlinks
        .iter()
        .find(|l| l.src_path == "wiki/index.md" && l.raw_target == "4. 现场对接与陈工沟通录音")
        .expect("expected wiki/index.md short-name backlink");
    assert_eq!(wiki_bl.line, 3);
    assert_eq!(
        wiki_bl.resolved_path.as_deref(),
        Some("2026平台迁移/4. 现场对接与陈工沟通录音.md")
    );
    assert!(!wiki_bl.readonly_protected);

    let prot_bl = target_links
        .backlinks
        .iter()
        .find(|l| l.src_path == "notes/个人回忆.md")
        .expect("expected protected-zone backlink");
    assert!(prot_bl.readonly_protected);

    // Outgoing & unresolved links from wiki/index.md; code spans & fenced blocks ignored.
    let wiki_links = engine.get_links("wiki/index.md").expect("get wiki links");
    assert_eq!(wiki_links.unresolved, vec!["待补充概念".to_string()]);
    assert!(!wiki_links
        .outgoing
        .iter()
        .any(|l| l.raw_target.contains("忽略")));

    // Hard-deny path query rejected by PathGuard.
    assert!(matches!(
        engine.get_links("秘钥存储/api-token.md"),
        Err(CoreError::AccessDenied(_))
    ));
}

#[test]
fn search_lexical_stays_under_50ms_on_500_cjk_notes() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("corpus")).unwrap();

    for i in 0..500 {
        let extra = if i == 277 {
            "本篇记录陈工与团队确认的域名切换时间节点。"
        } else {
            "日常项目研发纪要与需求拆分说明，包含后端接口与前端交互评审。"
        };
        fs::write(
            root.join(format!("corpus/note-{i:03}.md")),
            format!("# 笔记 {i}\n\n{extra}\n\n补充条目 {i}：架构演进与性能压测。\n"),
        )
        .unwrap();
    }

    let shadow_dir = TempDir::new().unwrap();
    let guard = Arc::new(PathGuard::new(root.to_path_buf(), vec![], vec![]).unwrap());
    let engine = MarkdownGraphEngine::open(&shadow_dir.path().join("shadow.sqlite"), guard).unwrap();
    let stats = engine.full_reindex().unwrap();
    assert_eq!(stats.indexed_files, 500);

    let t0 = Instant::now();
    let hits = engine.search_lexical("陈工", None, &[]).unwrap();
    let elapsed_2 = t0.elapsed();
    assert!(hits.iter().any(|h| h.path == "corpus/note-277.md"));
    assert!(
        elapsed_2.as_millis() < 50,
        "2-char CJK search on 500 notes took {elapsed_2:?}"
    );

    let t1 = Instant::now();
    let hits3 = engine.search_lexical("域名切换", None, &[]).unwrap();
    let elapsed_3 = t1.elapsed();
    assert!(hits3.iter().any(|h| h.path == "corpus/note-277.md"));
    assert!(
        elapsed_3.as_millis() < 50,
        "4-char CJK FTS5 search on 500 notes took {elapsed_3:?}"
    );
}

#[test]
fn save_pasted_attachment_blocks_traversal_and_deduplicates_safely() {
    let vault = make_graph_fixture_vault();
    let guard = Arc::new(PathGuard::new(vault.path().to_path_buf(), vec![], vec![]).unwrap());
    let service = VaultService::new(Arc::clone(&guard));

    let png_bytes = b"\x89PNG\r\n\x1a\nfake-png-content-1";
    let rel = service
        .save_pasted_attachment("wiki/index.md", "截图 1.png", png_bytes)
        .expect("save attachment");
    assert!(rel.starts_with("Attachments/"), "unexpected path: {rel}");
    assert!(rel.ends_with(".png"));

    let asset = service.read_asset(&rel).expect("read saved asset");
    assert_eq!(asset.mime_type, "image/png");
    assert_eq!(asset.bytes, png_bytes);

    // Same bytes reuse existing path.
    let rel_same = service
        .save_pasted_attachment("wiki/index.md", "截图 1.png", png_bytes)
        .unwrap();
    assert_eq!(rel_same, rel);

    // Different bytes with same filename get unique suffix instead of clobbering.
    let png_bytes_2 = b"\x89PNG\r\n\x1a\nfake-png-content-2";
    let rel_diff = service
        .save_pasted_attachment("wiki/index.md", "截图 1.png", png_bytes_2)
        .unwrap();
    assert_ne!(rel_diff, rel);
    assert!(rel_diff.starts_with("Attachments/"));

    // Traversal and hard-deny rejected.
    assert!(service
        .save_pasted_attachment("wiki/index.md", "../escape.png", png_bytes)
        .is_err());
    assert!(service
        .save_pasted_attachment("秘钥存储/api-token.md", "leak.png", png_bytes)
        .is_err());
    assert!(matches!(
        service.read_asset("秘钥存储/api-token.md"),
        Err(CoreError::AccessDenied(_))
    ));
}

#[test]
fn parses_valid_and_malformed_frontmatter() {
    use knote_core::parse_frontmatter;

    let valid = parse_frontmatter("---\ntitle: 测试标题\ntags:\n  - a\n  - b\n---\n# 正文\n你好\n");
    assert!(valid.valid);
    assert_eq!(valid.title.as_deref(), Some("测试标题"));
    assert_eq!(valid.body, "# 正文\n你好\n");
    assert_eq!(valid.data.unwrap()["tags"][0], "a");

    let broken = parse_frontmatter("---\ntitle: [unclosed\n---\n正文保留\n");
    assert!(!broken.valid);
    assert!(broken.raw.is_some());
    assert!(broken.error.is_some());
    assert_eq!(broken.body, "正文保留\n");
}

#[test]
fn handles_unicode_case_expansion_in_snippet_without_panicking() {
    let vault = TempDir::new().unwrap();
    // Each 'İ' expands from 1 char to 2 chars ('i' + U+0307) on to_lowercase().
    let prefix = "İ".repeat(40);
    fs::write(
        vault.path().join("unicode.md"),
        format!("# Unicode\n\n{prefix} 陈工校验 İstanbul\n"),
    )
    .unwrap();

    let shadow_dir = TempDir::new().unwrap();
    let guard = Arc::new(PathGuard::new(vault.path().to_path_buf(), vec![], vec![]).unwrap());
    let engine = MarkdownGraphEngine::open(&shadow_dir.path().join("shadow.sqlite"), guard).unwrap();
    engine.full_reindex().unwrap();

    let hits = engine.search_lexical("陈工", None, &[]).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].snippet.contains("陈工校验"));
    assert_eq!(hits[0].line, Some(3));
}

#[test]
fn indexes_crlf_note_with_frontmatter_wikilinks_and_cjk() {
    let vault = TempDir::new().unwrap();
    let root = vault.path();
    fs::create_dir_all(root.join("2026交接")).unwrap();
    fs::write(
        root.join("2026交接/纪要.md"),
        "---\r\ntitle: 现场纪要\r\ntags:\r\n  - 会议\r\n---\r\n# 现场纪要\r\n\r\n与陈工核对验收口径。\r\n",
    )
    .unwrap();
    fs::write(
        root.join("index.md"),
        "---\r\ntitle: 索引\r\n---\r\n入口：[[纪要|现场纪要]]\r\n",
    )
    .unwrap();

    let shadow_dir = TempDir::new().unwrap();
    let guard = Arc::new(PathGuard::new(root.to_path_buf(), vec![], vec![]).unwrap());
    let engine = MarkdownGraphEngine::open(&shadow_dir.path().join("shadow.sqlite"), guard).unwrap();
    let stats = engine.full_reindex().unwrap();
    assert_eq!(stats.indexed_files, 2);

    let hits = engine.search_lexical("验收口径", None, &[]).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "2026交接/纪要.md");
    assert_eq!(hits[0].title, "现场纪要");
    assert_eq!(hits[0].line, Some(8));

    let links = engine.get_links("2026交接/纪要.md").unwrap();
    assert_eq!(links.backlinks.len(), 1);
    assert_eq!(links.backlinks[0].src_path, "index.md");
    assert_eq!(links.backlinks[0].line, 4);
}

#[test]
fn watcher_tracks_file_and_dir_changes_while_ignoring_hard_deny() {
    use std::time::Duration;
    use tokio::sync::broadcast;

    let vault = TempDir::new().unwrap();
    let root = vault.path();
    fs::create_dir_all(root.join("秘钥存储")).unwrap();

    let external_dir = TempDir::new().unwrap();
    let renamed_src = external_dir.path().join("moved-in");
    fs::create_dir_all(&renamed_src).unwrap();
    fs::write(renamed_src.join("imported.md"), "# Imported\n\n迁入目录检索关键词：青云计划。\n").unwrap();

    let shadow_dir = TempDir::new().unwrap();
    let guard = Arc::new(PathGuard::new(root.to_path_buf(), vec![], vec![]).unwrap());
    let engine = Arc::new(
        MarkdownGraphEngine::open(&shadow_dir.path().join("shadow.sqlite"), guard).unwrap(),
    );
    engine.full_reindex().unwrap();

    let (tx, mut rx) = broadcast::channel(64);
    let _watcher = engine.start_watcher(tx).expect("start watcher");

    let wait_for_event = |rx: &mut broadcast::Receiver<knote_core::CoreEvent>| -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            match rx.try_recv() {
                Ok(knote_core::CoreEvent::VaultChanged) => return true,
                Ok(_) => continue,
                Err(broadcast::error::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(40));
                }
                Err(_) => return false,
            }
        }
        false
    };

    // 1. External create
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(root.join("sub/live.md"), "# Live\n\n初次内容：星河引擎。\n").unwrap();
    assert!(wait_for_event(&mut rx), "expected VaultChanged on file create");
    assert_eq!(engine.search_lexical("星河引擎", None, &[]).unwrap().len(), 1);

    // 2. External modify
    fs::write(root.join("sub/live.md"), "# Live\n\n更新内容：凌霄架构。\n").unwrap();
    assert!(wait_for_event(&mut rx), "expected VaultChanged on file modify");
    assert!(engine.search_lexical("星河引擎", None, &[]).unwrap().is_empty());
    assert_eq!(engine.search_lexical("凌霄架构", None, &[]).unwrap().len(), 1);

    // 3. Hard-deny write must emit ZERO events and index ZERO rows
    while rx.try_recv().is_ok() {}
    fs::write(root.join("秘钥存储/secret.md"), "# Secret\n\nTOP_SECRET_TOKEN_999\n").unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(rx.try_recv().is_err(), "hard-deny write must not emit VaultChanged");
    assert!(engine.search_lexical("TOP_SECRET_TOKEN_999", None, &[]).unwrap().is_empty());

    // 4. Directory delete cleans descendant index entries
    fs::remove_dir_all(root.join("sub")).unwrap();
    assert!(wait_for_event(&mut rx), "expected VaultChanged on dir delete");
    assert!(engine.search_lexical("凌霄架构", None, &[]).unwrap().is_empty());

    // 5. Directory renamed into vault indexes its children
    fs::rename(&renamed_src, root.join("moved-in")).unwrap();
    assert!(wait_for_event(&mut rx), "expected VaultChanged on dir rename-in");
    assert_eq!(engine.search_lexical("青云计划", None, &[]).unwrap().len(), 1);
}
