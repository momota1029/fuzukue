//! Large PDF transfers use the usual small JSON frame as a length header.
//! The next bytes belong to that document alone. A partial payload is a
//! connection failure, never an invitation to retry a save.
use super::{Pipe, Reply, Request};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

const SIGNATURE: &[u8] = b"%PDF-";

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub struct Pdf {
    count: usize,
    #[serde(skip)]
    data: Vec<u8>,
}

impl std::fmt::Debug for Pdf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Pdf").field(&self.count).finish()
    }
}

impl Pdf {
    pub fn new(data: Vec<u8>) -> Result<Self> {
        ensure!(
            data.len() <= crate::PDF_BYTES && data.starts_with(SIGNATURE),
            "Invalid PDF"
        );
        Ok(Self {
            count: data.len(),
            data,
        })
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.data
    }

    fn send(&self, io: &mut impl Write) -> Result<()> {
        ensure!(
            self.data.len() == self.count && self.data.starts_with(SIGNATURE),
            "Missing PDF payload"
        );
        io.write_all(&self.data)?;
        io.flush()?;
        Ok(())
    }

    fn receive(&mut self, io: &mut impl Read) -> Result<()> {
        ensure!(
            (SIGNATURE.len()..=crate::PDF_BYTES).contains(&self.count),
            "Invalid PDF length"
        );
        let mut data = Vec::new();
        io.take(self.count as u64).read_to_end(&mut data)?;
        ensure!(
            data.len() == self.count && data.starts_with(SIGNATURE),
            "Truncated or invalid PDF"
        );
        self.data = data;
        Ok(())
    }
}

pub(super) fn request_body(io: &mut Pipe, mut request: Request) -> Result<Request> {
    if let Request::WritePdf { path, bytes, .. } = &mut request {
        ensure!(
            path.to_ascii_lowercase().ends_with(".pdf"),
            "Invalid PDF name"
        );
        bytes.receive(io)?;
    }
    Ok(request)
}

pub fn read_request(io: &mut Pipe) -> Result<Request> {
    let header = super::read(io)?;
    request_body(io, header)
}

pub fn write_reply(io: &mut Pipe, reply: &Reply) -> Result<()> {
    super::write(io, reply)?;
    if let Reply::ExportPdf { bytes } = reply {
        bytes.send(io)?;
    }
    Ok(())
}

pub(super) fn exchange(io: &mut Pipe, request: &Request) -> Result<Reply> {
    super::write(io, request)?;
    if let Request::WritePdf { bytes, .. } = request {
        bytes.send(io)?;
    }
    let mut reply: Reply = super::read(io)?;
    if let Reply::ExportPdf { bytes } = &mut reply {
        ensure!(
            matches!(request, Request::Export { format, .. } if format == "pdf"),
            "Unexpected PDF"
        );
        bytes.receive(io)?;
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn header_contains_only_a_byte_count_and_payload_stops_before_next_frame() -> Result<()> {
        let data = b"%PDF-\n\0\xff{\"result\":\"error\"}";
        let pdf = Pdf::new(data.to_vec())?;
        let header = serde_json::to_vec(&pdf)?;
        assert_eq!(header, data.len().to_string().as_bytes());
        let mut raw = Vec::new();
        pdf.send(&mut raw)?;
        raw.extend_from_slice(b"next");
        let mut reader = raw.as_slice();
        let mut received: Pdf = serde_json::from_slice(&header)?;
        received.receive(&mut reader)?;
        assert_eq!(received.into_bytes(), data);
        assert_eq!(reader, b"next");
        Ok(())
    }

    #[test]
    fn invalid_lengths_fail_before_reading_and_partial_files_never_escape() {
        for count in [0, 4, crate::PDF_BYTES + 1, usize::MAX] {
            let mut reader = Cursor::new(b"%PDF-");
            let mut pdf = Pdf {
                count,
                data: vec![],
            };
            assert!(pdf.receive(&mut reader).is_err());
            assert_eq!(reader.position(), 0);
        }
        for mut data in [b"%PDF-".as_slice(), b"not-pdf"] {
            let mut pdf = Pdf {
                count: 7,
                data: vec![],
            };
            assert!(pdf.receive(&mut data).is_err());
            assert!(pdf.into_bytes().is_empty());
        }
    }

    #[test]
    fn the_same_connection_handles_both_directions_and_the_next_message() -> Result<()> {
        use crate::wire::{next_request, Endpoint};
        let socket = std::net::TcpListener::bind("127.0.0.1:0")?;
        let mut client = Endpoint::new(socket.local_addr()?, None)?.book_connection();
        let data = b"%PDF-1.7\n\0\r\n\xff\n%%EOF\n";
        let server = std::thread::spawn(move || -> Result<()> {
            let (stream, _) = socket.accept()?;
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
            let mut io: Pipe = Box::new(stream);
            let Request::WritePdf { bytes, .. } = read_request(&mut io)? else {
                panic!("expected binary upload");
            };
            assert_eq!(bytes.into_bytes(), data);
            write_reply(&mut io, &Reply::Accepted)?;
            assert!(matches!(next_request(&mut io)?, Request::Export { .. }));
            write_reply(
                &mut io,
                &Reply::ExportPdf {
                    bytes: Pdf::new(data.to_vec())?,
                },
            )?;
            let Request::WritePdf { bytes, .. } = next_request(&mut io)? else {
                panic!("expected subsequent upload");
            };
            assert_eq!(bytes.into_bytes(), data);
            write_reply(&mut io, &Reply::Conflict)
        });
        let upload = || Request::WritePdf {
            path: "paper/a.pdf".into(),
            base: None,
            bytes: Pdf::new(data.to_vec()).unwrap(),
        };
        assert!(matches!(client.call(upload())?, Reply::Accepted));
        let request = Request::Export {
            file: "a.yu".into(),
            base: "a".into(),
            inputs: "b".into(),
            format: "pdf".into(),
        };
        let Reply::ExportPdf { bytes } = client.call(request)? else {
            panic!("expected binary download");
        };
        assert_eq!(bytes.into_bytes(), data);
        assert!(matches!(client.call(upload())?, Reply::Conflict));
        server.join().unwrap()
    }
}
