use super::*;
use crate::{
    agent::osc::{NotifyScanner, Signal},
    render::{cells::Frame, glyphs::GlyphCache},
};
use std::time::Duration;
use winit::dpi::LogicalSize;

fn doc(k: Kind, text: &str) -> Arc<Document> {
    Arc::new(Document::text(k, "Report".into(), text.into()).unwrap())
}
#[test]
fn detect_and_parse_without_executing_content() {
    let md = "# Tasks\n\n- [x] Ship\n- [ ] Verify\n\n| Name | Result |\n| --- | --- |\n| Run | OK |\n\n~~~sh\nprintf test\n~~~\n\n![img](https://localhost/test)\n<script>nothing()</script>";
    let d = doc(Kind::Markdown, md);
    assert_eq!(d.rows[0].style, Style::Heading);
    assert!(d.rows.iter().any(|r| r.text.contains('✓')));
    assert!(
        d.rows
            .iter()
            .any(|r| r.style == Style::Table && r.text.contains("OK"))
    );
    assert!(
        d.rows
            .iter()
            .any(|r| r.style == Style::Code && r.text.contains("printf"))
    );
    assert!(d.images.is_empty());
    assert_eq!(d.source, md);
    for (s, k) in [
        (md, Kind::Markdown),
        ("{}", Kind::Json),
        ("--- a\n+++ b", Kind::Diff),
        ("test abc ... ok", Kind::Tests),
        ("graph LR\nA --> B", Kind::Mermaid),
    ] {
        assert_eq!(parse::detect("", s), k);
    }
    assert_eq!(
        commands::plain(b"\x1b[31mtext\x1b[0m\x1b]52;c;abc\x07\nok"),
        "text\nok"
    );
}
#[test]
fn file_counts_and_foldable_test_failures() {
    let d = doc(
        Kind::Diff,
        "diff --git a/test b/test\n--- a/test\n+++ b/test\n@@ -1 +1 @@\n-red\n+green",
    );
    assert_eq!(d.summary, "1 file    +1    −1");
    assert!(d.rows[0].group);
    assert_eq!(d.rows[5].style, Style::Add);
    let t = doc(
        Kind::Tests,
        "test verify ... ok\ntest other ... ignored\ntest charge ... FAILED\n at src/pay.rs:12:8\nexpected true",
    );
    assert_eq!(t.summary, "1 passed    1 failed    1 skipped");
    assert!(t.rows[2].group);
    assert_eq!(t.rows[3].depth, 1);
    assert_eq!(location(&t.rows[3].text), Some(("src/pay.rs", 12)));
}
#[test]
fn chart_handles_signed_values_and_rejects_non_finite_numbers() {
    let d = doc(Kind::Chart, "Case,ms\nA,2\nB,-4\nC,0");
    assert_eq!(
        d.rows.iter().map(|r| r.bar).collect::<Vec<_>>(),
        [0.5, -1., 0.]
    );
    assert_eq!(doc(Kind::Chart, r#"{"a":0}"#).rows[0].bar, 0.);
    for invalid in ["a,NaN", "a,inf", "not a chart", "{}"] {
        assert!(Document::text(Kind::Chart, "".into(), invalid.into()).is_err());
    }
}
#[test]
fn diagram_branches_have_separate_lanes_and_cycles_keep_source() {
    let d = doc(
        Kind::Mermaid,
        "flowchart LR; A[Login] --> B{OK?}; B -->|Yes| C[Home]; B -->|No| D[Error]",
    );
    let f = d.rows[0].flow.as_ref().unwrap();
    assert!(f.horizontal && f.nodes[1].decision);
    assert_eq!(f.widths, [1, 1, 2]);
    assert_ne!(f.nodes[2].lane, f.nodes[3].lane);
    let cycle = doc(Kind::Mermaid, "graph LR; A --> B --> A");
    assert!(cycle.rows[0].flow.is_none());
    assert!(cycle.rows[1].text.contains("A --> B --> A"));
    let md = doc(Kind::Markdown, "~~~mermaid\nflowchart TD\nA --> B\n~~~");
    assert!(md.rows[0].flow.is_some());
}
#[test]
fn capture_splits_at_protocol_boundaries_even_one_byte_at_a_time() {
    let mut scan = NotifyScanner::default();
    let mut out = vec![];
    let msg=b"outside\x1b]133;A\x07$ \x1b]133;B\x07make\r\n\x1b]133;C\x1b\\\x1b[34mall\x1b[0m\r\n\x1b]52;c;secret\x07\x1b]133;D;1\x07";
    for byte in msg {
        scan.feed(&[*byte], &mut out);
    }
    assert!(
        matches!(&out[..],[Signal::Block(Block{title,output,code:Some(1)}),Signal::Progress(None)] if title=="make"&&output=="all")
    );
    assert_eq!(Progress::parse("4;3"), Some(Some(Progress::Busy)));
    for bad in ["4;1;101", "4;1", "4;1;0;1", "4;5"] {
        assert_eq!(Progress::parse(bad), None);
    }
}
#[test]
fn previews_have_bounded_history_and_no_read_through_symlinks() {
    let mut history = History::default();
    for i in 0..10 {
        history.push(doc(Kind::Text, &i.to_string()));
    }
    assert_eq!(history.pages().len(), 8);
    assert_eq!(history.pages()[0].source, "9");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("src");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("lib.rs"), "line\nissue\n").unwrap();
    std::fs::write(dir.path().join("hidden.txt"), "hidden").unwrap();
    assert_eq!(
        source_page(&root, "lib.rs:2").unwrap().rows[1].style,
        Style::Hunk
    );
    assert!(source_page(&root, "../hidden.txt:1").is_none());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.path().join("hidden.txt"), root.join("link.txt")).unwrap();
        assert!(source_page(&root, "link.txt:1").is_none());
    }
    assert!(Document::text(Kind::Text, String::new(), "x".repeat(TEXT_LIMIT + 1)).is_err());
    assert!(Document::text(Kind::Json, String::new(), "{bad json}".into()).is_err());
}
#[test]
fn viewer_folds_and_keeps_copy_stable_across_pages() {
    let json = r#"{"test":[1,2,3],"status":"ok"}"#;
    let mut view = Viewer::new(vec![doc(Kind::Json, json), doc(Kind::Chart, "a,1")]);
    let mut cache = GlyphCache::new(13., 1.);
    let mut paint = |v: &mut Viewer, w| {
        let mut body = Frame::default();
        v.draw(
            LogicalSize::new(w, 420.),
            1.,
            &mut cache,
            &mut Frame::default(),
            &mut body,
        );
        body.glyphs.len()
    };
    let full = paint(&mut view, 600.);
    view.act(view.toggle());
    assert!(paint(&mut view, 600.) < full);
    assert_eq!(view.copy(), json);
    view.act(Action::Source);
    assert!(paint(&mut view, 420.) > 0);
    view.act(Action::Page(1));
    view.act(Action::Next(1));
    assert_eq!(view.copy(), "a,1");
    assert!(paint(&mut view, 320.) > 0);
}
#[cfg(unix)]
#[test]
fn binary_delivery_round_trip_validates_pane_and_acknowledgement() {
    use crate::{
        events::{EventProxy, PaneEvent, UserEvent},
        hook_server::HookServer,
        pane::PaneId,
    };
    let (proxy, rx) = EventProxy::channel();
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let server = HookServer::start_headless(HookServer::path_in(dir.path()), proxy).unwrap();
    let path = server.path().to_owned();
    let client = std::thread::spawn(move || {
        let data = br#"{"status":"ok"}"#;
        let h = Header {
            kind: Kind::Auto,
            title: "out.json".into(),
            open: false,
            bytes: data.len(),
            second: 0,
        };
        wire::send(&path, "23", &h, data, &[])
    });
    let UserEvent::Pane {
        id,
        event: PaneEvent::Output(d),
    } = rx.recv_timeout(Duration::from_secs(5)).unwrap()
    else {
        panic!("wrong event")
    };
    assert_eq!(id, PaneId(23));
    assert!(!d.open);
    assert_eq!(d.doc.unwrap().kind, Kind::Json);
    assert!(d.reply.send("ok"));
    client.join().unwrap().unwrap();
}

#[test]
fn copy_keeps_the_whole_selected_command_even_when_the_preview_is_shortened() {
    let blocks = VecDeque::from([Block {
        title: "cargo test".into(),
        output: "line\n".repeat(500),
        code: Some(0),
    }]);
    let mut v = Viewer::new(vec![history(&blocks), doc(Kind::Text, "one")]);
    v.draw(
        LogicalSize::new(600., 420.),
        1.,
        &mut GlyphCache::new(13., 1.),
        &mut Frame::default(),
        &mut Frame::default(),
    );
    assert_eq!(v.copy(), blocks[0].output);
    v.act(Action::Page(1));
    v.act(Action::Next(1));
    assert_eq!(v.copy(), "one");
}

#[test]
fn markdown_emphasis_wraps_on_unicode_boundaries() {
    let md = doc(
        Kind::Markdown,
        "Try **a long phrase with café 🗻 inside** in `Ridge`.\n\n- [x] **complete**",
    );
    let row = &md.rows[0];
    assert_eq!(
        &row.text[row.emphasis[0].clone()],
        "a long phrase with café 🗻 inside"
    );
    assert_eq!(&row.text[row.emphasis[1].clone()], "Ridge");
    let mut v = Viewer::new(vec![md]);
    let mut cache = GlyphCache::new(13., 1.);
    for width in [105., 210., 315., 520.] {
        v.draw(
            LogicalSize::new(width, 640.),
            1.,
            &mut cache,
            &mut Frame::default(),
            &mut Frame::default(),
        );
    }
}
