//! A NUL and a big-endian pane id separate the preview stream from
//! ordinary text reports. The server checks the same foreground identity
//! as for status reads, then hands off the stream before reading the body.
use super::*;
use crate::events::{EventProxy, PaneEvent, Reply};
use std::{
    io::Write,
    os::unix::net::UnixStream,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

const READY: u8 = 1;
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
pub(super) struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(super) fn send(
    socket: &Path,
    pane: &str,
    header: &Header,
    data: &[u8],
    second: &[u8],
) -> io::Result<()> {
    let id = pane.parse::<u64>().map_err(io::Error::other)?;
    let mut stream = crate::hook_server::connect(socket)?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(&[0])?;
    stream.write_all(&id.to_be_bytes())?;
    let mut response = [0];
    if stream.read_exact(&mut response).is_err() || response != [READY] {
        return Err(io::Error::other(
            "preview unavailable. Use the foreground of the original Ridge tab and a matching Ridge build",
        ));
    }
    let meta = serde_json::to_vec(header)?;
    stream.write_all(&(meta.len() as u32).to_be_bytes())?;
    stream.write_all(&meta)?;
    stream.write_all(data)?;
    stream.write_all(second)?;
    crate::hook_server::finish_request(&stream, Duration::from_secs(15))?;
    read_reply(stream)
}

fn read_reply(stream: impl Read) -> io::Result<()> {
    let mut reply = String::new();
    stream.take(512).read_to_string(&mut reply)?;
    if reply == "ok\n" {
        Ok(())
    } else {
        Err(io::Error::other(if reply.is_empty() {
            "preview was not delivered".into()
        } else {
            reply
        }))
    }
}

pub(crate) fn receive(mut stream: UnixStream, proxy: EventProxy) {
    let pending = IN_FLIGHT.fetch_add(1, Ordering::Relaxed);
    let slot = Slot;
    if pending >= 2 {
        let _ = stream.write_all(&[0]);
        return;
    }
    let _ = std::thread::Builder::new()
        .name("ridge-output".into())
        .spawn(move || {
            if stream.write_all(&[READY]).is_err() {
                return;
            }
            match read_preview(&mut stream) {
                Ok((doc, open)) => proxy.send(PaneEvent::Output(Box::new(Delivery {
                    doc,
                    open,
                    reply: Reply::new(stream),
                    _slot: slot,
                }))),
                Err(why) => {
                    let _ = stream.write_all(why.as_bytes());
                }
            }
        });
}

fn read_preview(stream: &mut impl Read) -> Result<(Option<Arc<Document>>, bool), &'static str> {
    let mut len = [0; 4];
    let invalid = "invalid preview header";
    stream.read_exact(&mut len).map_err(|_| invalid)?;
    let n = u32::from_be_bytes(len) as usize;
    if n > 2048 {
        return Err(invalid);
    }
    let mut meta = vec![0; n];
    stream.read_exact(&mut meta).map_err(|_| invalid)?;
    let h: Header = serde_json::from_slice(&meta).map_err(|_| invalid)?;
    if h.kind == Kind::Commands {
        // A bodyless request still ends with EOF, just like a document.
        return if h.bytes == 0 && h.second == 0 && stream.read(&mut [0]).ok() == Some(0) {
            Ok((None, h.open))
        } else {
            Err(invalid)
        };
    }
    let image = h.kind == Kind::Image;
    if h.bytes == 0
        || h.bytes > if image { images::MAX_FILE } else { TEXT_LIMIT }
        || h.second > images::MAX_FILE
        || (!image && h.second > 0)
    {
        return Err("preview exceeds size limit");
    }
    let mut data = vec![0; h.bytes + h.second];
    stream
        .read_exact(&mut data)
        .map_err(|_| "incomplete preview")?;
    if stream.read(&mut [0]).ok() != Some(0) {
        return Err("trailing preview data");
    }
    let title = clean(&h.title).replace(['\t', '\n'], " ");
    let doc = if image {
        let mut pictures = Vec::new();
        for part in [&data[..h.bytes], &data[h.bytes..]] {
            if !part.is_empty() {
                pictures.push(images::full_preview(part).ok_or("invalid or oversized image")?);
            }
        }
        Document::image(title, pictures)
    } else {
        let text =
            std::str::from_utf8(&data).map_err(|_| "expected UTF-8 text or a supported image")?;
        if text.contains('\0') {
            return Err("binary text is not supported");
        }
        let source = commands::plain(&data);
        let kind = if h.kind == Kind::Auto {
            parse::detect(&title, &source)
        } else {
            h.kind
        };
        Document::text(kind, title, source)?
    };
    Ok((Some(Arc::new(doc)), h.open))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_reply_survives_server_close_before_client_reads() {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        let header = Header {
            kind: Kind::Commands,
            title: String::new(),
            bytes: 0,
            second: 0,
            open: true,
        };
        let body = serde_json::to_vec(&header).unwrap();
        let mut frame = (body.len() as u32).to_be_bytes().to_vec();
        frame.extend_from_slice(&body);
        client.write_all(&frame).unwrap();
        crate::hook_server::finish_request(&client, Duration::from_secs(1)).unwrap();
        assert!(matches!(read_preview(&mut server), Ok((None, true))));
        assert!(Reply::new(server).send("ok"));
        read_reply(client).unwrap();

        frame.push(0);
        assert!(read_preview(&mut &frame[..]).is_err());
    }
}
