//! Pasted text → bytes for the child.

use alacritty_terminal::term::TermMode;

/// Pastes are written to the child in pieces of this size, so a huge paste
/// never holds up the UI thread or the PTY queue in one go.
pub const PASTE_CHUNK: usize = 64 * 1024;

/// The bytes for a paste. Newlines become CR, as typed Enter would. Escape
/// characters are always dropped, in one pass, so pasted text can't inject
/// control sequences or end a bracketed paste early (removing whole end
/// markers instead needs repeated passes, which a crafted paste can make
/// take hours). In bracketed-paste mode Ctrl+C (0x03) is dropped too, since
/// some shells treat it as the end of a paste, and the text is wrapped in
/// the paste markers. This matches Alacritty.
pub fn encode_paste(text: &str, mode: TermMode) -> Vec<u8> {
    let normalised = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        let inner = normalised.bytes().filter(|&b| b != 0x1b && b != 0x03);
        b"\x1b[200~".iter().copied().chain(inner).chain(b"\x1b[201~".iter().copied()).collect()
    } else {
        normalised.into_bytes().into_iter().filter(|&b| b != 0x1b).collect()
    }
}

pub fn chunks(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.chunks(PASTE_CHUNK)
}

/// What a file dropped on the window types: its path, quoted for the
/// shell where it needs it, and a space.
pub fn dropped_path(path: &std::path::Path) -> String {
    let path = path.to_string_lossy();
    if path.is_empty() {
        return String::new();
    }
    format!("{} ", shell_word(&path))
}

/// `text` as one word for the shell: as it is where that is safe, in
/// single quotes otherwise.
pub fn shell_word(text: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/-_.+@,:%=~".contains(c);
    // Shells expand a leading tilde, and zsh expands =program to its path.
    let tilde = text.split_once('=').is_some_and(|(name, value)| {
        !name.contains('/') && (value.starts_with('~') || value.contains(":~"))
    });
    if !tilde && !text.is_empty() && !text.starts_with(['~', '=']) && text.chars().all(plain) {
        return text.to_string();
    }
    // Single quotes keep everything as it is; a quote itself steps outside.
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assignment_arguments_are_not_subject_to_shell_tilde_expansion() {
        assert_eq!(shell_word("name=~/notes"), "'name=~/notes'");
        assert_eq!(shell_word("name=path:~/notes"), "'name=path:~/notes'");
    }

    #[test]
    fn a_dropped_file_becomes_its_path_safe_to_run() {
        use std::path::Path;
        // Plain paths go in as they are, with a space after, ready for the next.
        assert_eq!(dropped_path(Path::new("/Users/me/notes.txt")), "/Users/me/notes.txt ");
        assert_eq!(dropped_path(Path::new("/tmp/a-b_c.d/x+y@2,z:1%=~")), "/tmp/a-b_c.d/x+y@2,z:1%=~ ");
        // Anything a shell would read as more than a name is quoted.
        assert_eq!(dropped_path(Path::new("/Users/me/My Files/a (1).png")), "'/Users/me/My Files/a (1).png' ");
        assert_eq!(dropped_path(Path::new("/tmp/it's $HOME; rm")), r"'/tmp/it'\''s $HOME; rm' ");
        assert_eq!(dropped_path(Path::new("/tmp/new\nline")), "'/tmp/new\nline' ");
        assert_eq!(dropped_path(Path::new("")), "");
    }

    #[test]
    fn nested_end_markers_take_linear_time() {
        let k = 40_000;
        let text = format!("{}\x1b[201~{}", "\x1b[20".repeat(k), "1~".repeat(k));
        let start = std::time::Instant::now();
        let out = encode_paste(&text, TermMode::BRACKETED_PASTE);
        assert!(start.elapsed() < std::time::Duration::from_millis(200), "{:?}", start.elapsed());
        let inner = &out[6..out.len() - 6];
        assert!(!inner.windows(6).any(|w| w == b"\x1b[201~"));
    }

    #[test]
    fn bracketed_paste_drops_escape_and_ctrl_c() {
        assert_eq!(encode_paste("a\x1bb\x03c", TermMode::BRACKETED_PASTE), b"\x1b[200~abc\x1b[201~");
    }

    #[test]
    fn plain_paste_normalises_newlines() {
        assert_eq!(encode_paste("a\nb\r\nc", TermMode::empty()), b"a\rb\rc");
    }

    #[test]
    fn bracketed_paste_wraps() {
        assert_eq!(encode_paste("hi", TermMode::BRACKETED_PASTE), b"\x1b[200~hi\x1b[201~");
    }

    #[test]
    fn bracketed_paste_strips_end_marker() {
        assert_eq!(encode_paste("a\x1b[201~b", TermMode::BRACKETED_PASTE), b"\x1b[200~a[201~b\x1b[201~");
    }

    #[test]
    fn bracketed_paste_keeps_newlines_as_cr() {
        assert_eq!(encode_paste("a\nb", TermMode::BRACKETED_PASTE), b"\x1b[200~a\rb\x1b[201~");
    }

    #[test]
    fn unbracketed_paste_strips_escapes() {
        assert!(!encode_paste("a\x1bb", TermMode::empty()).contains(&0x1b));
    }

    #[test]
    fn paste_is_chunked() {
        let bytes = vec![b'x'; 5 * 1024 * 1024 + 7];
        let pieces: Vec<&[u8]> = chunks(&bytes).collect();
        assert_eq!(pieces.len(), bytes.len().div_ceil(PASTE_CHUNK));
        assert!(pieces.iter().all(|p| p.len() <= PASTE_CHUNK));
        assert_eq!(pieces.iter().map(|p| p.len()).sum::<usize>(), bytes.len());
    }
}
