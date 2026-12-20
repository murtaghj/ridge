use super::*;
use crate::{
    pane::{GridSize, PaneId},
    render::{
        cells::{Frame, build_frame_with_images},
        glyphs::GlyphCache,
    },
    theme::Theme,
};
use alacritty_terminal::{
    Term,
    event::{VoidListener, WindowSize},
    grid::Scroll,
    term::Config,
    vte::ansi::Processor,
};
use std::time::Duration;

fn grid() -> WindowSize {
    WindowSize {
        num_cols: 40,
        num_lines: 8,
        cell_width: 8,
        cell_height: 16,
    }
}

fn image_bytes(format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    let img = image::RgbImage::from_fn(64, 64, |x, y| image::Rgb([x as u8, y as u8, 215]));
    img.write_to(&mut out, format).unwrap();
    out.into_inner()
}

fn packet(format: ImageFormat, end: &str) -> Vec<u8> {
    format!(
        "\x1b]1337;File=name=YWJj;inline=1;width=8:{}{end}",
        STANDARD.encode(image_bytes(format))
    )
    .into_bytes()
}

fn send(stream: &mut Stream, bytes: &[u8], chunk: usize, proxy: &EventProxy) -> Vec<u8> {
    let mut output = Vec::new();
    let mut buf = vec![0; chunk + 8192];
    for part in bytes.chunks(chunk) {
        buf[..part.len()].copy_from_slice(part);
        let len = stream.filter(&mut buf, part.len(), proxy);
        output.extend_from_slice(&buf[..len]);
    }
    output
}

#[test]
fn fragmented_images_decode_and_do_not_mix_tabs() {
    let (proxy, rx) = EventProxy::channel();
    let proxy = proxy.for_pane(PaneId(7));
    let store = Store::default();
    let mut stream = Stream::new(grid(), store.clone());
    for (format, end) in [
        (ImageFormat::Png, "\x07"),
        (ImageFormat::Jpeg, "\x1b\\"),
        (ImageFormat::WebP, "\x07"),
        (ImageFormat::Gif, "\x1b\\"),
    ] {
        let rendered = send(&mut stream, &packet(format, end), 1, &proxy);
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let text = String::from_utf8(rendered).unwrap();
        assert_eq!(text.matches(SCHEME).count(), 4);
        let uri = text
            .split_once("8;;")
            .unwrap()
            .1
            .split_once('\x07')
            .unwrap()
            .0;
        let (preview, row) = store.lookup(uri).unwrap();
        assert_eq!(row, 0);
        assert!(Store::default().lookup(uri).is_none());
        let bitmap = preview.pixels.get().unwrap().as_ref().unwrap();
        assert_eq!(
            (bitmap.width, bitmap.height, bitmap.rgba.len()),
            (64, 64, 64 * 64 * 4)
        );
        assert!(bitmap.rgba[2] > 190);
    }
}

#[test]
fn ordinary_output_is_byte_exact_even_at_partial_prefixes() {
    let (proxy, _) = EventProxy::channel();
    let input = b"before\x1b[0m\x1b]8;;https://example.org\x07link\x1b]8;;\x07\
                  \x1b]1337;FileName=x\x07\x1b]7501;?\x1b\\\x1b]9;ok\x07after";
    for split in 1..=input.len() {
        let mut stream = Stream::new(grid(), Store::default());
        assert_eq!(send(&mut stream, input, split, &proxy), input);
    }
}

#[test]
fn transfers_are_not_downloaded_and_invalid_images_do_not_swallow_following_text() {
    let (proxy, _) = EventProxy::channel();
    let store = Store::default();
    let mut stream = Stream::new(grid(), store.clone());
    let payload = STANDARD.encode(image_bytes(ImageFormat::Png));
    let transfer = format!("\x1b]1337;File=name=YWJj;inline=0:{payload}\x07done");
    assert_eq!(
        send(&mut stream, transfer.as_bytes(), 3, &proxy),
        b"\x1b]1337;File=\x07done"
    );
    for body in [
        "inline=1:!!!!!",
        "inline=1:SGVsbG8=",
        "inline=1;width=0:AAAA",
    ] {
        let packet = format!("\x1b]1337;File={body}\x07next\x1b[0m");
        assert!(
            send(&mut stream, packet.as_bytes(), 2, &proxy)
                .ends_with(b"[image unavailable]next\x1b[0m")
        );
    }
    let mut packet = b"\x1b]1337;File=inline=1:".to_vec();
    packet.resize(12 * 1024 * 1024, b'A');
    packet.extend_from_slice(b"\x1b\\recovered");
    let result = send(&mut stream, &packet, 16 * 1024, &proxy);
    assert!(result.len() < 64 && result.ends_with(b"[image unavailable]recovered"));
    assert!(store.0.lock().unwrap().is_empty());
}

#[test]
fn eviction_never_reuses_an_old_image_anchor() {
    let (proxy, rx) = EventProxy::channel();
    let proxy = proxy.for_pane(PaneId(8));
    let store = Store::default();
    let data = image_bytes(ImageFormat::Png);
    let mut anchors = Vec::new();
    for _ in 0..=MAX_PREVIEWS {
        let p = store
            .insert([8, 8], 16, (64, 64), data.clone(), &proxy)
            .unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(p.texture, [16, 16]);
        anchors.push(format!("{SCHEME}{:x}/0", p.id));
    }
    assert!(store.lookup(&anchors[0]).is_none());
    assert!(anchors[1..].iter().all(|uri| store.lookup(uri).is_some()));
}

#[test]
fn rows_follow_scrollback_resize_and_alternate_screen_and_clear() {
    let (proxy, rx) = EventProxy::channel();
    let proxy = proxy.for_pane(PaneId(1));
    let store = Store::default();
    let mut stream = Stream::new(grid(), store.clone());
    let mut size = GridSize {
        cols: 40,
        rows: 8,
        cell_w: 8,
        cell_h: 16,
    };
    let mut term = Term::new(Config::default(), &size, VoidListener);
    let mut parser: Processor = Processor::new();
    let mut cache = GlyphCache::new(13., 1.);
    let mut frame = |term: &Term<VoidListener>, cols: usize| -> Frame {
        build_frame_with_images(
            term.renderable_content(),
            &Theme::dark(),
            &mut cache,
            [0., 0.],
            true,
            Some((&store, cols)),
        )
    };
    parser.advance(&mut term, b"above\r\n");
    parser.advance(
        &mut term,
        &send(&mut stream, &packet(ImageFormat::Png, "\x07"), 17, &proxy),
    );
    parser.advance(&mut term, b"\r\nbelow");
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let before = frame(&term, 40);
    assert_eq!(before.images.len(), 4);
    assert_eq!(before.images[0].quad.uv_pos, [0., 0.]);
    assert_eq!(before.images[3].quad.uv_pos, [0., 0.75]);
    parser.advance(&mut term, b"\x1b[?1049h");
    assert!(frame(&term, 40).images.is_empty());
    parser.advance(&mut term, b"\x1b[?1049l");
    size.cols = 30;
    term.resize(size);
    assert_eq!(frame(&term, 30).images.len(), 4);
    parser.advance(&mut term, b"\r\n1\r\n2\r\n3\r\n4\r\n5");
    let scrolled = frame(&term, 30);
    assert_eq!(scrolled.images.len(), 2);
    assert_eq!(scrolled.images[0].quad.uv_pos, [0., 0.5]);
    term.scroll_display(Scroll::Top);
    assert_eq!(frame(&term, 30).images.len(), 4);
    term.scroll_display(Scroll::Bottom);
    parser.advance(&mut term, b"\x1b[2J\x1b[3J");
    assert!(frame(&term, 30).images.is_empty());
}
